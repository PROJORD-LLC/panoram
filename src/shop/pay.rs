//! Buying what the Shopping connector found: one spoken yes through the one door (door.rs), then
//! the first way the store takes.
//!
//! 1. **A token for that store only** (`buy: "token"`): Projord's account asks Stripe for a token
//!    for that one seller, capped at the total and expiring in minutes, from the Wallet's card;
//!    the store charges it through Projord's shop service. Off until Stripe admits Projord to its
//!    preview (the service answers `not_enabled`).
//! 2. **A card network's agent token** (Stripe agentic tokens): a single-use card number for that
//!    seller and amount, filled into the store's form by `fill_payment` ([`fill`]), typed by
//!    Panoram's code, never seen by the AI, never logged or kept. Off until Stripe admits Projord.
//! 3. **The person's own saved card** (works today): Pano checks out on the store's site and
//!    `fill_payment` has their password manager fill the card.
//!
//! The question names the item, the store, the total with shipping and fees, the delivery date
//! and, when the Wallet pays, the card. Over a limit the person set, nothing is asked: the AI is
//! told which limit. Regulated items and stores whose terms forbid agents only get their link.

use super::kept::{self, Order};
use super::offers::{self, money, Offer};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A purchase the person said yes to, until its order is kept or the task moves on.
struct Pending {
    offer: Offer,
    at: Instant,
    /// Way 2's single-use card values, held only until they're filled.
    token: Option<CardToken>,
}

static PENDING: Mutex<Option<Pending>> = Mutex::new(None);
/// A yes to a purchase lasts this long for filling the form and keeping the order.
const PENDING_FOR: Duration = Duration::from_secs(30 * 60);

/// A single-use card number for one seller and amount. Never printed, logged or kept: its memory
/// is overwritten when it's dropped.
pub struct CardToken {
    number: String,
    expiry: String,
    cvc: String,
}

impl std::fmt::Debug for CardToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CardToken(hidden)")
    }
}

impl Drop for CardToken {
    fn drop(&mut self) {
        for s in [&mut self.number, &mut self.expiry, &mut self.cvc] {
            let mut bytes = std::mem::take(s).into_bytes();
            bytes.fill(0);
            std::hint::black_box(&bytes);
        }
    }
}

impl CardToken {
    /// From Projord's answer (`POST /api/shop/token`, kind "network_token").
    pub fn from_answer(v: &Value) -> Option<CardToken> {
        let number: String = v["number"].as_str()?.chars().filter(char::is_ascii_digit).collect();
        let (m, y) = (v["exp_month"].as_u64()?, v["exp_year"].as_u64()?);
        let cvc: String = v["cvc"].as_str()?.chars().filter(char::is_ascii_digit).collect();
        if !(13..=19).contains(&number.len()) || !(1..=12).contains(&m) || !(3..=4).contains(&cvc.len()) {
            return None;
        }
        Some(CardToken { number, expiry: format!("{m:02}/{:02}", y % 100), cvc })
    }
}

/// The spoken question before a purchase. `card`: the Wallet's card when it pays.
pub fn question(o: &Offer, card: Option<&str>) -> String {
    let item = o.title.chars().take(60).collect::<String>();
    let store = &o.store;
    let total = money(o.total_cents(), &o.currency);
    let date = o.delivery_by.as_deref().map(offers::day);
    match (date, card) {
        (Some(date), Some(card)) => format!("{item} from {store}, {total} delivered by {date}, on your {card}. Buy it?"),
        (Some(date), None) => format!("{item} from {store}, {total} delivered by {date}. Buy it?"),
        (None, Some(card)) => format!("{item} from {store}, {total}, on your {card}. Buy it?"),
        (None, None) => format!("{item} from {store}, {total}. Buy it?"),
    }
}

/// What stops a purchase before anything is asked, as data for the AI, or None.
pub fn refused(o: &Offer, limits: &kept::Limits, spent: u64) -> Option<Value> {
    if offers::buy_way(o) == "link" {
        return Some(json!({ "bought": false, "reason": "link_only", "url": o.url }));
    }
    if offers::never_store(o, &limits.never) {
        return Some(json!({ "bought": false, "reason": "never_store", "store": o.store }));
    }
    if o.shipping_cents.is_none() {
        // The total isn't known until the store's checkout shows it: the question can't name it.
        return Some(json!({ "bought": false, "reason": "total_unknown", "url": o.url }));
    }
    if let Some(which) = kept::over_limit(limits, o.total_cents(), spent) {
        return Some(json!({ "bought": false, "reason": which, "total": money(o.total_cents(), &o.currency) }));
    }
    None
}

/// `shop_buy`: the offer with this id from the last results, bought on the person's spoken yes.
pub fn buy(o: Offer) -> Result<Value> {
    let limits = kept::limits()?;
    let spent = if limits.monthly.is_some() { kept::spent_this_month(&kept::orders()?, &o.currency, chrono::Utc::now()) } else { 0 };
    if let Some(r) = refused(&o, &limits, spent) {
        return Ok(r);
    }
    let site = o.site().ok_or_else(|| anyhow!("the store's page has no website address"))?;
    let wallet_pays = o.buy == "token";
    let card = if wallet_pays { crate::wallet::default_card_shown() } else { None };
    if wallet_pays && card.is_none() {
        return Ok(json!({ "bought": false, "reason": "no_wallet_card" }));
    }
    let q = question(&o, card.as_deref());
    crate::door::ask_for_call(&q, "pay")?;
    crate::door::allow_store_checkout(&site, &q);
    let token = if wallet_pays { ask_token(&o)? } else { Way::Browser };
    let (way, token) = match token {
        Way::Placed(order) => {
            let order = placed(&o, &order);
            kept::keep_order(&order)?;
            return Ok(json!({ "bought": true, "order_number": order.order_number, "delivery_by": order.delivery_by }));
        }
        Way::Card(t) => ("network_token", Some(t)),
        Way::Browser => ("browser", None),
    };
    if let Ok(mut p) = PENDING.lock() {
        *p = Some(Pending { offer: o.clone(), at: Instant::now(), token });
    }
    crate::connect::open_page(&o.url); // gate: the store's page the person said yes to buying from
    Ok(json!({ "bought": false, "checkout": way, "site": site, "opened": o.url, "total": money(o.total_cents(), &o.currency) }))
}

enum Way {
    /// The store charged a token for that seller (way 1): its order.
    Placed(Value),
    /// A single-use card number to fill (way 2).
    Card(CardToken),
    /// The store's own checkout with the person's saved card (way 3).
    Browser,
}

/// Asks Projord's account for a token for this purchase (ways 1 and 2). Until Stripe admits
/// Projord, the service answers `not_enabled` and the store's own checkout is used.
fn ask_token(o: &Offer) -> Result<Way> {
    let body = json!({ "offer": o.id, "source": o.source, "store": o.store, "site": o.site(), "amount_cents": o.total_cents(), "currency": o.currency });
    let r = crate::account::api(crate::account::Method::Post, "/api/shop/token", Some(&body))
        .timeout(Duration::from_secs(20))
        .unreachable(|e| anyhow!("couldn't reach Projord ({e})"))
        .json();
    match r {
        Ok(Some(v)) => Ok(match v["kind"].as_str() {
            Some("order_placed") => Way::Placed(v["order"].clone()),
            Some("network_token") => CardToken::from_answer(&v).map(Way::Card).unwrap_or(Way::Browser),
            _ => Way::Browser,
        }),
        Ok(None) => bail!("not signed in to a Projord account"),
        Err(e) if e.downcast_ref::<crate::account::ApiError>().is_some_and(|a| a.code == "not_enabled") => Ok(Way::Browser),
        Err(e) => Err(e),
    }
}

fn placed(o: &Offer, v: &Value) -> Order {
    Order {
        store: o.store.clone(),
        title: o.title.clone(),
        total_cents: v["total_cents"].as_u64().unwrap_or(o.total_cents()),
        currency: o.currency.clone(),
        placed_at: chrono::Utc::now().to_rfc3339(),
        order_number: v["order_number"].as_str().unwrap_or("").to_string(),
        delivery_by: v["delivery_by"].as_str().map(str::to_string).or_else(|| o.delivery_by.clone()),
        url: o.url.clone(),
        tracking_url: v["tracking_url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string),
    }
}

/// The purchase said yes to, while it lasts.
fn pending_offer() -> Option<Offer> {
    let p = PENDING.lock().ok()?;
    p.as_ref().filter(|p| p.at.elapsed() < PENDING_FOR).map(|p| p.offer.clone())
}

/// `fill_payment`: fills the store's payment form for the purchase said yes to. With a single-use
/// card token (way 2), Panoram types it in; otherwise the person's password manager (`manager`)
/// fills their saved card. Only on that store's site, under that yes.
pub fn fill(manager: &str) -> Result<Value> {
    if pending_offer().is_none() {
        return Ok(json!({ "filled": false, "reason": "no_purchase_said_yes_to" }));
    }
    let token = PENDING.lock().ok().and_then(|mut p| p.as_mut().and_then(|p| p.token.take()));
    if let Some(t) = token {
        crate::door::fill_card_token(&[&t.number, &t.expiry, &t.cvc])?;
        return Ok(json!({ "filled": true, "by": "single_use_token" }));
    }
    if manager.trim().is_empty() {
        return Ok(json!({ "filled": false, "reason": "name_the_password_manager", "managers": ["1Password", "Bitwarden"] }));
    }
    crate::door::fill_saved_card(manager)?;
    Ok(json!({ "filled": true, "by": manager }))
}

/// `shop_order_placed`: the store's checkout placed the order; it's kept in the account's past
/// orders with what the store gave.
pub fn order_placed(args: &Value) -> Result<Value> {
    let Some(o) = pending_offer() else { return Ok(json!({ "kept": false, "reason": "no_purchase_said_yes_to" })) };
    let order = placed(&o, args);
    kept::keep_order(&order)?;
    if let Ok(mut p) = PENDING.lock() {
        *p = None;
    }
    Ok(json!({ "kept": true, "order_number": order.order_number, "delivery_by": order.delivery_by }))
}

#[cfg(test)]
pub(crate) fn set_pending(o: Offer, token: Option<CardToken>) {
    *PENDING.lock().unwrap() = Some(Pending { offer: o, at: Instant::now(), token });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shop::offers::offer;

    #[test]
    fn the_question_names_item_store_total_date_and_card() {
        let o = offer("a", "PartsGeek", 4000, Some(820), Some("2027-01-07"), Some(true));
        assert_eq!(question(&o, Some("Visa ending in 4242")), "Item a from PartsGeek, $48.20 delivered by Thursday, January 7, on your Visa ending in 4242. Buy it?");
        assert_eq!(question(&o, None), "Item a from PartsGeek, $48.20 delivered by Thursday, January 7. Buy it?");
        let mut n = o.clone();
        n.delivery_by = None;
        assert_eq!(question(&n, None), "Item a from PartsGeek, $48.20. Buy it?");
        assert!(!question(&o, None).contains('\u{2014}'));
    }

    #[test]
    fn nothing_is_asked_past_a_limit_or_for_a_link() {
        let none = kept::Limits::default();
        let o = offer("a", "PartsGeek", 4000, Some(820), None, None);
        assert_eq!(refused(&o, &none, 0), None);
        let l = kept::Limits { per_purchase: Some(4000), ..Default::default() };
        assert_eq!(refused(&o, &l, 0).unwrap()["reason"], "per_purchase_limit");
        let l = kept::Limits { monthly: Some(10000), ..Default::default() };
        assert_eq!(refused(&o, &l, 6000).unwrap()["reason"], "monthly_limit");
        let l = kept::Limits { never: vec!["partsgeek".into()], ..Default::default() };
        assert_eq!(refused(&o, &l, 0).unwrap()["reason"], "never_store");
        let mut wine = o.clone();
        wine.title = "Cabernet wine".into();
        assert_eq!(refused(&wine, &none, 0).unwrap()["reason"], "link_only");
        let mut unknown = o;
        unknown.shipping_cents = None;
        assert_eq!(refused(&unknown, &none, 0).unwrap()["reason"], "total_unknown");
    }

    #[test]
    fn a_card_token_is_never_shown() {
        let t = CardToken::from_answer(&json!({ "number": "4242 4242 4242 4242", "exp_month": 3, "exp_year": 2029, "cvc": "123" })).unwrap();
        assert_eq!(t.expiry, "03/29");
        assert_eq!(format!("{t:?}"), "CardToken(hidden)");
        assert!(CardToken::from_answer(&json!({ "number": "42", "exp_month": 3, "exp_year": 2029, "cvc": "123" })).is_none());
        // A token's fields are ones every capture blanks (redact.rs).
        for f in ["Card number", "Expiration date (MM/YY)", "CVC", "Security code"] {
            assert!(crate::redact::secret_field(f, false), "{f}");
        }
    }

    #[test]
    fn fill_needs_a_purchase_said_yes_to() {
        *PENDING.lock().unwrap() = None;
        assert_eq!(fill("Bitwarden").unwrap()["reason"], "no_purchase_said_yes_to");
        assert_eq!(order_placed(&json!({})).unwrap()["reason"], "no_purchase_said_yes_to");
    }
}
