//! What shopping keeps in the person's Projord account, changeable on accounts.projord.com:
//!
//! - **Sealed on their devices** (e2e records, opened only with the account's key on this
//!   computer, never readable by Projord): the garage ([`GARAGE`]: each vehicle's year, make,
//!   model and engine), delivery addresses ([`ADDRESSES`]) and past orders ([`ORDERS`]).
//! - **Settings** (projord-accounts `shared/connector-settings.js`, entry `shopping`): a limit per
//!   purchase and a limit a month for buying by voice (none unless the person sets one), and stores
//!   never to use.
//!
//! Nothing here is kept on this computer.

use crate::account::{api, ApiError, Method};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const GARAGE: &str = "shopping.garage";
pub const ADDRESSES: &str = "shopping.addresses";
pub const ORDERS: &str = "shopping.orders";
/// Past orders kept in the account: the oldest go past this many.
pub const MAX_ORDERS: usize = 200;

/// One vehicle in the garage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vehicle {
    /// What the person calls it ("the Civic"), when they named it.
    #[serde(default)]
    pub name: String,
    pub year: u16,
    pub make: String,
    pub model: String,
    #[serde(default)]
    pub trim: String,
    #[serde(default)]
    pub engine: String,
}

impl Vehicle {
    /// "2019 Honda Civic".
    pub fn said(&self) -> String {
        format!("{} {} {}", self.year, self.make, self.model)
    }

    pub fn data(&self) -> Value {
        json!({ "year": self.year, "make": self.make, "model": self.model, "trim": self.trim, "engine": self.engine })
    }
}

/// The vehicle the words name ("my Civic", "the truck", "2019 Honda"), or the only one.
pub fn pick_vehicle<'a>(garage: &'a [Vehicle], said: &str) -> Option<&'a Vehicle> {
    let s = said.to_lowercase();
    let words: Vec<&str> = s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() > 1 && !["my", "the", "our", "for"].contains(w)).collect();
    if words.is_empty() {
        return (garage.len() == 1).then(|| &garage[0]);
    }
    let score = |v: &Vehicle| {
        let own = format!("{} {} {} {} {} {}", v.name, v.year, v.make, v.model, v.trim, v.engine).to_lowercase();
        words.iter().filter(|w| own.split(|c: char| !c.is_alphanumeric()).any(|o| o == **w)).count()
    };
    let best = garage.iter().map(|v| (score(v), v)).max_by_key(|(n, _)| *n)?;
    if best.0 == 0 {
        return None;
    }
    // Two vehicles that match as well: it isn't clear which.
    (garage.iter().filter(|v| score(v) == best.0).count() == 1).then_some(best.1)
}

/// One delivery address. Handed to a store only in the purchase it's for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Address {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub postal_code: String,
    #[serde(default)]
    pub country: String,
    #[serde(default)]
    pub default: bool,
}

/// One order Pano placed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Order {
    pub store: String,
    pub title: String,
    pub total_cents: u64,
    pub currency: String,
    /// When it was placed (RFC 3339).
    pub placed_at: String,
    #[serde(default)]
    pub order_number: String,
    #[serde(default)]
    pub delivery_by: Option<String>,
    /// The store's page for the item, and for the order or its tracking when known.
    pub url: String,
    #[serde(default)]
    pub tracking_url: Option<String>,
}

/// The person's limits for buying by voice, in cents; none unless they set one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Limits {
    pub per_purchase: Option<u64>,
    pub monthly: Option<u64>,
    pub never: Vec<String>,
}

/// A limit as typed in the account ("100", "$100", "100.50"): None when empty or not a number.
pub fn limit_cents(text: &str) -> Option<u64> {
    let t = text.trim().trim_start_matches('$').replace(',', "");
    if t.is_empty() {
        return None;
    }
    let (whole, frac) = t.split_once('.').unwrap_or((&t, ""));
    let whole: u64 = whole.parse().ok()?;
    let frac: u64 = match frac.len() {
        0 => 0,
        1 => frac.parse::<u64>().ok()? * 10,
        2 => frac.parse().ok()?,
        _ => return None,
    };
    Some(whole * 100 + frac)
}

/// The limits from the account's settings answer (`GET /api/settings`).
pub fn limits_from(settings: &Value) -> Limits {
    let text = |k: &str| settings["settings"][format!("shopping__{k}")]["value"].as_str().unwrap_or("").to_string();
    Limits {
        per_purchase: limit_cents(&text("per_purchase_limit")),
        monthly: limit_cents(&text("monthly_limit")),
        never: text("never_stores").split([',', ';', '\n']).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect(),
    }
}

/// The limits set in the account. Signed out or unreachable: an error, so nothing is bought
/// without the person's own limits being known.
pub fn limits() -> Result<Limits> {
    let v = api(Method::Get, "/api/settings", None).unreachable(|e| anyhow!("couldn't reach your Projord account ({e})")).json()?.ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
    Ok(limits_from(&v))
}

/// Spent this calendar month on orders Pano placed, in cents of `currency`.
pub fn spent_this_month(orders: &[Order], currency: &str, now: chrono::DateTime<chrono::Utc>) -> u64 {
    let month = now.format("%Y-%m").to_string();
    orders.iter().filter(|o| o.currency.eq_ignore_ascii_case(currency) && o.placed_at.starts_with(&month)).map(|o| o.total_cents).sum()
}

/// Why a purchase of `total` can't be offered under the person's limits, or None.
pub fn over_limit(l: &Limits, total: u64, spent: u64) -> Option<&'static str> {
    if l.per_purchase.is_some_and(|m| total > m) {
        return Some("per_purchase_limit");
    }
    if l.monthly.is_some_and(|m| spent + total > m) {
        return Some("monthly_limit");
    }
    None
}

// ───────────────────────────── Sealed records ─────────────────────────────

/// The account's key here and the account id. Without the key on this computer, a handoff from
/// another device is asked for (e2e.rs) and this fails until it arrives.
fn key() -> Result<([u8; 32], String)> {
    let user = crate::account::signed_in().ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
    match crate::e2e::account_key(&user.id)? {
        crate::e2e::AccountKey::Here(k) => Ok((k, user.id)),
        crate::e2e::AccountKey::Elsewhere => bail!("the Projord account's key isn't on this computer yet"),
        crate::e2e::AccountKey::None => Ok((crate::e2e::ensure_key(&user.id)?.ok_or_else(|| anyhow!("the Projord account's key isn't on this computer yet"))?, user.id)),
    }
}

/// A sealed record opened, with its version (0 when there's none yet).
fn read(kind: &str) -> Result<(Value, u64)> {
    let (key, id) = key()?;
    let v = api(Method::Get, &format!("/api/e2e/records?kind={kind}"), None).unreachable(|e| anyhow!("couldn't reach your Projord account ({e})")).json()?.ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
    let rec = &v["record"];
    let Some(c) = rec["ciphertext"].as_str() else { return Ok((Value::Null, 0)) };
    Ok((crate::e2e::open_record(&key, &id, kind, c)?, rec["version"].as_u64().unwrap_or(0)))
}

/// Seals `value` as `kind` and replaces version `version` of it (once more on a change made
/// elsewhere in between, read again and changed by `change`).
fn write(kind: &str, change: &dyn Fn(Value) -> Value) -> Result<()> {
    for _ in 0..2 {
        let (now, version) = read(kind)?;
        let (key, id) = key()?;
        let body = json!({ "kind": kind, "ciphertext": crate::e2e::seal_record(&key, &id, kind, &change(now))?, "key_id": crate::e2e::key_id(&key), "version": version });
        match api(Method::Post, "/api/e2e/records/put", Some(&body)).json() {
            Ok(_) => return Ok(()),
            Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.code == "changed") => continue,
            Err(e) => return Err(e),
        }
    }
    bail!("the account's {kind} changed on another device at the same time")
}

fn list<T: for<'de> Deserialize<'de>>(v: &Value, field: &str) -> Vec<T> {
    v[field].as_array().map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect()).unwrap_or_default()
}

pub fn garage() -> Result<Vec<Vehicle>> {
    Ok(list(&read(GARAGE)?.0, "vehicles"))
}

pub fn addresses() -> Result<Vec<Address>> {
    Ok(list(&read(ADDRESSES)?.0, "addresses"))
}

/// The address deliveries go to: the default, or the only one.
pub fn default_address(all: &[Address]) -> Option<&Address> {
    all.iter().find(|a| a.default).or_else(|| (all.len() == 1).then(|| &all[0]))
}

pub fn orders() -> Result<Vec<Order>> {
    Ok(list(&read(ORDERS)?.0, "orders"))
}

/// Orders with `o` added, newest first, at most [`MAX_ORDERS`].
pub fn with_order(now: &Value, o: &Order) -> Value {
    let mut all: Vec<Value> = now["orders"].as_array().cloned().unwrap_or_default();
    all.insert(0, serde_json::to_value(o).unwrap_or_default());
    all.truncate(MAX_ORDERS);
    json!({ "orders": all })
}

/// Keeps an order in the account's past orders.
pub fn keep_order(o: &Order) -> Result<()> {
    write(ORDERS, &|now| with_order(&now, o))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn civic() -> Vehicle {
        Vehicle { name: String::new(), year: 2019, make: "Honda".into(), model: "Civic".into(), trim: "LX".into(), engine: "2.0L".into() }
    }

    #[test]
    fn picks_the_vehicle_named() {
        let truck = Vehicle { name: "the truck".into(), year: 2015, make: "Ford".into(), model: "F-150".into(), trim: String::new(), engine: String::new() };
        let g = vec![civic(), truck];
        assert_eq!(pick_vehicle(&g, "my Civic").map(|v| v.model.as_str()), Some("Civic"));
        assert_eq!(pick_vehicle(&g, "the truck").map(|v| v.make.as_str()), Some("Ford"));
        assert_eq!(pick_vehicle(&g, "2015").map(|v| v.make.as_str()), Some("Ford"));
        assert_eq!(pick_vehicle(&g, ""), None, "two vehicles: which isn't clear");
        assert_eq!(pick_vehicle(&g, "my boat"), None);
        assert_eq!(pick_vehicle(&g[..1], "").map(|v| v.said()), Some("2019 Honda Civic".into()));
    }

    #[test]
    fn limits_are_the_persons_own() {
        assert_eq!(limit_cents("100"), Some(10000));
        assert_eq!(limit_cents("$1,250.5"), Some(125050));
        assert_eq!(limit_cents(""), None);
        assert_eq!(limit_cents("lots"), None);
        let none = limits_from(&json!({ "settings": {} }));
        assert_eq!(none, Limits::default(), "no limit unless the person sets one");
        let l = limits_from(&json!({ "settings": {
            "shopping__per_purchase_limit": { "value": "100" },
            "shopping__monthly_limit": { "value": "500" },
            "shopping__never_stores": { "value": "Wish, Temu" }
        }}));
        assert_eq!(l.never, ["wish", "temu"]);
        assert_eq!(over_limit(&l, 9000, 0), None);
        assert_eq!(over_limit(&l, 10001, 0), Some("per_purchase_limit"));
        assert_eq!(over_limit(&l, 9000, 45000), Some("monthly_limit"));
        assert_eq!(over_limit(&Limits::default(), 10_000_000, 10_000_000), None);
    }

    #[test]
    fn month_spent_counts_this_month_only() {
        let o = |at: &str, c: u64| Order { store: "S".into(), title: "T".into(), total_cents: c, currency: "USD".into(), placed_at: at.into(), order_number: String::new(), delivery_by: None, url: "https://s.example/".into(), tracking_url: None };
        let now = chrono::DateTime::parse_from_rfc3339("2027-01-20T10:00:00Z").unwrap().with_timezone(&chrono::Utc);
        let all = [o("2027-01-02T09:00:00Z", 4820), o("2026-12-30T09:00:00Z", 9999), o("2027-01-15T09:00:00Z", 1000)];
        assert_eq!(spent_this_month(&all, "usd", now), 5820);
        let kept = (0..MAX_ORDERS + 3).fold(json!({}), |v, i| with_order(&v, &o("2027-01-02T09:00:00Z", i as u64)));
        let list = kept["orders"].as_array().unwrap();
        assert_eq!(list.len(), MAX_ORDERS);
        assert_eq!(list[0]["total_cents"], (MAX_ORDERS + 2) as u64, "newest first");
    }
}
