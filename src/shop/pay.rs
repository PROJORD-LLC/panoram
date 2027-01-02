//! Checking out and buying what the Shopping connector found, each on its own spoken yes through
//! the one door (door.rs). The words match the action (owner, Jan 1, 2027): "check out" opens and
//! fills a store's checkout and buys nothing; "Buy it" is asked only for the step that places the
//! order, with the final total (item, delivery, fees, tax). Where the final total can't be read,
//! nothing is offered for buying. Paid the first way the store takes:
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
//! Through the store's checkout (ways 2 and 3): `shop_checkout` asks to check out and opens the
//! store's page; at the order step, `shop_buy` takes the final total the checkout shows, checks the
//! page shows it, and asks to buy for it. Way 1, where the store's API gives the whole total up
//! front, asks to buy at once. The buy question names the item, the store, the final total, the
//! delivery date and, when the Wallet pays, the card. Over a limit the person set, nothing is
//! asked: the AI is told which limit. Regulated items and stores whose terms forbid agents only get
//! their link.

use super::kept::{self, Order};
use super::offers::{self, money, Offer};
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A checkout the person said yes to, until its order is kept or the task moves on.
struct Pending {
    offer: Offer,
    at: Instant,
    /// The final total said yes to buying for, in cents, once asked.
    bought_for: Option<u64>,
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

/// The spoken question before checking out: nothing is bought by it.
pub fn checkout_question(o: &Offer) -> String {
    let store = &o.store;
    format!("Should I check out at {store}?")
}

/// The spoken question before buying, for the final total. `card`: the Wallet's card when it pays.
pub fn buy_question(o: &Offer, total_cents: u64, card: Option<&str>) -> String {
    let item = o.title.chars().take(60).collect::<String>();
    let store = &o.store;
    let total = money(total_cents, &o.currency);
    let date = o.delivery_by.as_deref().map(offers::day);
    match (date, card) {
        (Some(date), Some(card)) => format!("Buy {item} from {store} for {total}, delivered by {date}, on your {card}?"),
        (Some(date), None) => format!("Buy {item} from {store} for {total}, delivered by {date}?"),
        (None, Some(card)) => format!("Buy {item} from {store} for {total}, on your {card}?"),
        (None, None) => format!("Buy {item} from {store} for {total}?"),
    }
}

/// What stops checking out or buying at all, as data for the AI, or None.
pub fn refused(o: &Offer, limits: &kept::Limits) -> Option<Value> {
    if offers::buy_way(o) == "link" {
        return Some(json!({ "bought": false, "reason": "link_only", "url": o.url }));
    }
    if offers::never_store(o, &limits.never) {
        return Some(json!({ "bought": false, "reason": "never_store", "store": o.store }));
    }
    None
}

/// Whether a final total is over a limit the person set, as data for the AI, or None.
fn over(o: &Offer, limits: &kept::Limits, total: u64) -> Result<Option<Value>> {
    let spent = if limits.monthly.is_some() { kept::spent_this_month(&kept::orders()?, &o.currency, chrono::Utc::now()) } else { 0 };
    Ok(kept::over_limit(limits, total, spent).map(|which| json!({ "bought": false, "reason": which, "total": money(total, &o.currency) })))
}

/// A total as a checkout writes it ("$52.31", "1,204.00 USD"), in cents.
pub fn total_cents(text: &str) -> Option<u64> {
    let t: String = text.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    kept::limit_cents(&t)
}

/// How a checkout may write this total: "52.31", and "1,204.00" or "1204.00" past a thousand.
pub fn written(cents: u64) -> Vec<String> {
    let (whole, frac) = (cents / 100, cents % 100);
    let plain = format!("{whole}.{frac:02}");
    let digits = whole.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let grouped = format!("{grouped}.{frac:02}");
    if grouped == plain { vec![plain] } else { vec![grouped, plain] }
}

/// `shop_checkout`: the offer's store checkout, on the person's yes to checking out. Nothing is
/// bought: placing the order waits for `shop_buy`'s own yes.
pub fn checkout(o: Offer) -> Result<Value> {
    if let Some(r) = refused(&o, &kept::limits()?) {
        return Ok(r);
    }
    let site = o.site().ok_or_else(|| anyhow!("the store's page has no website address"))?;
    let q = checkout_question(&o);
    crate::door::ask_for_call(&q, "check out")?;
    crate::door::allow_store_checkout(&site, &q);
    if let Ok(mut p) = PENDING.lock() {
        *p = Some(Pending { offer: o.clone(), at: Instant::now(), bought_for: None, token: None });
    }
    crate::connect::open_page(&o.url); // gate: the store's page the person said yes to checking out at
    Ok(json!({ "bought": false, "checking_out": true, "site": site, "opened": o.url }))
}

/// `shop_buy`: buys the offer for its final total on the person's spoken yes. Through a checkout
/// (`total` as the checkout shows it, and the page must show it); or at once where the store's API
/// gives the whole total (way 1).
pub fn buy(o: Offer, total: Option<&str>) -> Result<Value> {
    let limits = kept::limits()?;
    if let Some(r) = refused(&o, &limits) {
        return Ok(r);
    }
    let site = o.site().ok_or_else(|| anyhow!("the store's page has no website address"))?;
    let checking_out = pending_offer().is_some_and(|p| p.id == o.id);
    let wallet_pays = o.buy == "token";
    if !checking_out {
        // Way 1: the store's API gives the whole total up front.
        if !wallet_pays || o.shipping_cents.is_none() {
            return Ok(json!({ "bought": false, "reason": "check_out_first" }));
        }
        let final_total = o.total_cents();
        if let Some(r) = over(&o, &limits, final_total)? {
            return Ok(r);
        }
        let Some(card) = crate::wallet::default_card_shown() else { return Ok(json!({ "bought": false, "reason": "no_wallet_card" })) };
        let q = buy_question(&o, final_total, Some(&card));
        crate::door::ask_for_call(&q, "buy")?;
        return match ask_token(&o, final_total)? {
            Way::Placed(order) => {
                let order = placed(&o, &order, final_total);
                kept::keep_order(&order)?;
                Ok(json!({ "bought": true, "order_number": order.order_number, "delivery_by": order.delivery_by }))
            }
            _ => Ok(json!({ "bought": false, "reason": "store_refused" })),
        };
    }
    // Through the checkout: the final total it shows, or nothing is offered.
    let Some(final_total) = total.and_then(total_cents) else { return Ok(json!({ "bought": false, "reason": "final_total_unknown" })) };
    if crate::door::page_shows(&written(final_total)) != Some(true) {
        return Ok(json!({ "bought": false, "reason": "final_total_not_on_page", "total": money(final_total, &o.currency) }));
    }
    if let Some(r) = over(&o, &limits, final_total)? {
        return Ok(r);
    }
    let card = if wallet_pays { crate::wallet::default_card_shown() } else { None };
    let q = buy_question(&o, final_total, card.as_deref());
    crate::door::ask_for_call(&q, "buy")?;
    let token = if card.is_some() {
        match ask_token(&o, final_total)? {
            Way::Card(t) => Some(t),
            _ => None,
        }
    } else {
        None
    };
    crate::door::allow_store_order(&site, &q);
    if let Ok(mut p) = PENDING.lock() {
        if let Some(p) = p.as_mut() {
            p.bought_for = Some(final_total);
            if token.is_some() {
                p.token = token;
            }
        }
    }
    Ok(json!({ "bought": false, "order_step_allowed": true, "total": money(final_total, &o.currency) }))
}

enum Way {
    /// The store charged a token for that seller (way 1): its order.
    Placed(Value),
    /// A single-use card number to fill (way 2).
    Card(CardToken),
    /// The store's own checkout with the person's saved card (way 3).
    Browser,
}

/// Asks Projord's account for a token for this purchase (ways 1 and 2), after the yes to buying.
/// Until Stripe admits Projord, the service answers `not_enabled`.
fn ask_token(o: &Offer, amount_cents: u64) -> Result<Way> {
    let body = json!({ "offer": o.id, "source": o.source, "store": o.store, "site": o.site(), "amount_cents": amount_cents, "currency": o.currency });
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

fn placed(o: &Offer, v: &Value, total: u64) -> Order {
    Order {
        store: o.store.clone(),
        title: o.title.clone(),
        total_cents: v["total_cents"].as_u64().unwrap_or(total),
        currency: o.currency.clone(),
        placed_at: chrono::Utc::now().to_rfc3339(),
        order_number: v["order_number"].as_str().unwrap_or("").to_string(),
        delivery_by: v["delivery_by"].as_str().map(str::to_string).or_else(|| o.delivery_by.clone()),
        url: o.url.clone(),
        tracking_url: v["tracking_url"].as_str().filter(|u| u.starts_with("https://")).map(str::to_string),
    }
}

/// The checkout said yes to, while it lasts.
fn pending_offer() -> Option<Offer> {
    let p = PENDING.lock().ok()?;
    p.as_ref().filter(|p| p.at.elapsed() < PENDING_FOR).map(|p| p.offer.clone())
}

/// `fill_payment`: fills the store's payment form in the checkout said yes to. With a single-use
/// card token (way 2, after the yes to buying), Panoram types it in; otherwise the person's
/// password manager (`manager`) fills their saved card. Only on that store's site, under that yes.
pub fn fill(manager: &str) -> Result<Value> {
    if pending_offer().is_none() {
        return Ok(json!({ "filled": false, "reason": "no_checkout_said_yes_to" }));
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

/// `shop_order_placed`: the store's checkout placed the order the person said yes to buying; it's
/// kept in the account's past orders with the final total and what the store gave.
pub fn order_placed(args: &Value) -> Result<Value> {
    let Some((o, total)) = PENDING.lock().ok().and_then(|p| p.as_ref().filter(|p| p.at.elapsed() < PENDING_FOR).and_then(|p| Some((p.offer.clone(), p.bought_for?)))) else {
        return Ok(json!({ "kept": false, "reason": "nothing_bought" }));
    };
    let order = placed(&o, args, total);
    kept::keep_order(&order)?;
    if let Ok(mut p) = PENDING.lock() {
        *p = None;
    }
    Ok(json!({ "kept": true, "order_number": order.order_number, "delivery_by": order.delivery_by }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shop::offers::offer;

    #[test]
    fn words_match_the_action() {
        let o = offer("a", "PartsGeek", 4000, None, Some("2027-01-07"), Some(true));
        assert_eq!(checkout_question(&o), "Should I check out at PartsGeek?");
        assert!(!checkout_question(&o).to_lowercase().contains("buy"));
        assert_eq!(buy_question(&o, 5231, Some("Visa ending in 4242")), "Buy Item a from PartsGeek for $52.31, delivered by Thursday, January 7, on your Visa ending in 4242?");
        assert_eq!(buy_question(&o, 5231, None), "Buy Item a from PartsGeek for $52.31, delivered by Thursday, January 7?");
        let mut n = o.clone();
        n.delivery_by = None;
        assert_eq!(buy_question(&n, 5231, None), "Buy Item a from PartsGeek for $52.31?");
        assert!(!buy_question(&o, 5231, None).contains('\u{2014}'));
    }

    #[test]
    fn final_totals_read_as_checkouts_write_them() {
        assert_eq!(total_cents("$52.31"), Some(5231));
        assert_eq!(total_cents("1,204.00 USD"), Some(120400));
        assert_eq!(total_cents("about fifty"), None);
        assert_eq!(written(5231), ["52.31"]);
        assert_eq!(written(120400), ["1,204.00", "1204.00"]);
    }

    #[test]
    fn nothing_is_asked_for_a_link_or_a_never_store() {
        let none = kept::Limits::default();
        let o = offer("a", "PartsGeek", 4000, None, None, None);
        assert_eq!(refused(&o, &none), None, "an unknown delivery price doesn't stop checking out");
        let l = kept::Limits { never: vec!["partsgeek".into()], ..Default::default() };
        assert_eq!(refused(&o, &l).unwrap()["reason"], "never_store");
        let mut wine = o;
        wine.title = "Cabernet wine".into();
        assert_eq!(refused(&wine, &none).unwrap()["reason"], "link_only");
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
    fn fill_needs_a_checkout_said_yes_to() {
        *PENDING.lock().unwrap() = None;
        assert_eq!(fill("Bitwarden").unwrap()["reason"], "no_checkout_said_yes_to");
        assert_eq!(order_placed(&json!({})).unwrap()["reason"], "nothing_bought");
    }
}
