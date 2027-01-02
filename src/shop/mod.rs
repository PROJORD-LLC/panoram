//! Shopping, one of Projord's own connectors, part of Panoram and always on (connectors
//! `ALWAYS_ON`): finds products, checks a part fits a vehicle in the person's garage, finds what's
//! in stock nearby today and who delivers food, checks out and buys, each on its own spoken yes
//! (pay.rs).
//!
//! **Where products come from.** Projord's shop service (projord-accounts `worker/shop.js`,
//! `POST /api/shop/search`) asks each store's own API with Projord's keys, each source on only
//! once its key or approval exists (Shopify Catalog, Best Buy, eBay once eBay approves). With no
//! source on, or none that has it, the tools say so and the main model can work a store's site in
//! the browser, as for any task. Food: Instacart's cart link where its key exists; Uber Eats and
//! DoorDash once their programmes admit Projord.
//!
//! **What's sent.** To Projord: what's asked for (the product, a price limit, a date), the
//! vehicle's year, make, model and engine for a fit, and a postal code and country for stock and
//! delivery. Nothing else about the person; Projord passes the same on to the stores' APIs.
//!
//! **Ranking** is for the person (offers.rs): fit, delivery, total price. Projord takes no
//! referral fees.
//!
//! Tool descriptions are the open model's to write ([`UNWRITTEN`] until then).

pub mod kept;
pub mod offers;
pub mod pay;

use crate::connectors::mcp::Tool;
use crate::connectors::Out;
use anyhow::{anyhow, bail, Result};
use offers::{Offer, Wish};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

pub const ID: &str = "shopping";
pub const NAME: &str = "Shopping";

pub const SEARCH: &str = "shop_search";
pub const FITS: &str = "shop_fits";
pub const STOCK: &str = "shop_stock";
pub const FOOD: &str = "shop_food";
pub const CHECKOUT: &str = "shop_checkout";
pub const BUY: &str = "shop_buy";
pub const FILL: &str = "fill_payment";
pub const PLACED: &str = "shop_order_placed";
pub const ORDERS: &str = "shop_orders";
pub const TOOLS: &[&str] = &[SEARCH, FITS, STOCK, FOOD, CHECKOUT, BUY, FILL, PLACED, ORDERS];

/// Until the open model's description is in use, a tool goes with this mark: descriptions steer
/// the model, so they aren't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The last offers found in this conversation, best first, for `shop_buy` to pick from by id.
static FOUND: Mutex<Vec<Offer>> = Mutex::new(Vec::new());

fn schema(name: &str) -> Value {
    let s = |v: &[&str]| v.iter().map(|k| (k.to_string(), json!({ "type": "string" }))).collect::<serde_json::Map<String, Value>>();
    let obj = |props: serde_json::Map<String, Value>, required: &[&str]| json!({ "type": "object", "properties": props, "required": required });
    match name {
        SEARCH => {
            let mut p = s(&["query", "delivered_by"]);
            p.insert("max_price".into(), json!({ "type": "number" }));
            obj(p, &["query"])
        }
        FITS => obj(s(&["part", "vehicle"]), &["part"]),
        STOCK => obj(s(&["query"]), &["query"]),
        FOOD => {
            let mut p = s(&["what", "when"]);
            p.insert("items".into(), json!({ "type": "array", "items": { "type": "string" } }));
            obj(p, &["what"])
        }
        CHECKOUT => obj(s(&["id"]), &["id"]),
        BUY => obj(s(&["id", "final_total"]), &["id"]),
        FILL => obj(s(&["password_manager"]), &[]),
        PLACED => obj(s(&["order_number", "delivery_by", "tracking_url"]), &[]),
        _ => obj(serde_json::Map::new(), &[]),
    }
}

/// Shopping's tools for the model (always on).
pub fn tools() -> Vec<Tool> {
    TOOLS
        .iter()
        .map(|name| {
            let reads = !matches!(*name, CHECKOUT | BUY | FILL | PLACED);
            Tool { name: name.to_string(), description: crate::descriptions::get(name).unwrap_or_else(|| UNWRITTEN.into()), schema: schema(name), read_only: Some(reads), destructive: Some(*name == BUY) }
        })
        .collect()
}

/// Runs one of Shopping's tools. Answers are data for the main model.
pub fn call(tool: &str, args: &Value, _: &crate::ui_state::UiHandle, _: &crate::voice::Speak) -> Result<Out> {
    let v = match tool {
        SEARCH => {
            let query = text(args, "query")?;
            let wish = Wish { max_cents: args["max_price"].as_f64().filter(|p| *p > 0.0).map(|p| (p * 100.0).round() as u64), by: opt(args, "delivered_by"), never: never() };
            let mut body = json!({ "kind": "product", "query": query, "max_price_cents": wish.max_cents, "delivered_by": wish.by });
            place_into(&mut body);
            found(search(&body)?, &wish)
        }
        FITS => {
            let part = text(args, "part")?;
            let garage = kept::garage()?;
            let said = opt(args, "vehicle").unwrap_or_default();
            let Some(v) = kept::pick_vehicle(&garage, &said) else {
                return data(json!({ "found": false, "reason": if garage.is_empty() { "garage_empty" } else { "which_vehicle" }, "garage": garage.iter().map(kept::Vehicle::said).collect::<Vec<_>>(), "garage_page": GARAGE_PAGE })); // gate: links the user opens
            };
            let mut body = json!({ "kind": "fits", "query": part, "vehicle": v.data() });
            place_into(&mut body);
            let mut out = found(search(&body)?, &Wish { never: never(), ..Default::default() });
            out["vehicle"] = v.said().into();
            out
        }
        STOCK => {
            let mut body = json!({ "kind": "stock", "query": text(args, "query")? });
            if !place_into(&mut body) {
                return data(json!({ "found": false, "reason": "no_address", "addresses_page": ADDRESSES_PAGE })); // gate: a link the user opens
            }
            found(search(&body)?, &Wish { never: never(), ..Default::default() })
        }
        FOOD => {
            let items: Vec<&str> = args["items"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            let mut body = json!({ "what": text(args, "what")?, "when": opt(args, "when"), "items": items });
            place_into(&mut body);
            let v = post("/api/shop/food", &body)?;
            if let Some(url) = v["cart_url"].as_str().filter(|u| u.starts_with("https://")) {
                crate::connect::open_page(url); // gate: the person's cart link at the delivery service
            }
            v
        }
        CHECKOUT => pay::checkout(offer(args)?)?,
        BUY => pay::buy(offer(args)?, opt(args, "final_total").as_deref())?,
        FILL => pay::fill(&opt(args, "password_manager").unwrap_or_default())?,
        PLACED => pay::order_placed(args)?,
        ORDERS => {
            let orders = kept::orders()?;
            json!({ "orders": orders.iter().take(10).collect::<Vec<_>>(), "orders_page": ORDERS_PAGE }) // gate: a link the user opens
        }
        _ => bail!("Shopping has no tool called {tool}"),
    };
    data(v)
}

/// The account's pages where the garage, addresses and past orders are changed.
pub const GARAGE_PAGE: &str = "https://accounts.projord.com/account/shopping#garage"; // gate: a link the user opens
pub const ADDRESSES_PAGE: &str = "https://accounts.projord.com/account/shopping#addresses"; // gate: a link the user opens
pub const ORDERS_PAGE: &str = "https://accounts.projord.com/account/shopping#orders"; // gate: a link the user opens

/// The offer with the `id` asked for, from the last results.
fn offer(args: &Value) -> Result<Offer> {
    let id = text(args, "id")?;
    FOUND.lock().ok().and_then(|f| f.iter().find(|o| o.id == id).cloned()).ok_or_else(|| anyhow!("no offer with the id {id} was found in this conversation"))
}

fn data(v: Value) -> Result<Out> {
    Ok(Out { text: v.to_string(), is_error: false })
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("{key} is missing"))
}

fn opt(args: &Value, key: &str) -> Option<String> {
    args[key].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// Stores the person never uses (their account setting); none when it can't be read.
fn never() -> Vec<String> {
    kept::limits().map(|l| l.never).unwrap_or_default()
}

/// Adds the default delivery address's postal code and country. False when there's none.
fn place_into(body: &mut Value) -> bool {
    let Some(a) = kept::addresses().ok().and_then(|all| kept::default_address(&all).cloned()) else { return false };
    if a.postal_code.is_empty() {
        return false;
    }
    body["postal_code"] = a.postal_code.into();
    body["country"] = a.country.into();
    true
}

fn post(path: &str, body: &Value) -> Result<Value> {
    crate::account::api(crate::account::Method::Post, path, Some(body))
        .timeout(Duration::from_secs(8))
        .unreachable(|e| anyhow!("couldn't reach Projord's shop service ({e})"))
        .json()?
        .ok_or_else(|| anyhow!("not signed in to a Projord account, which shopping needs"))
}

fn search(body: &Value) -> Result<Value> {
    post("/api/shop/search", body)
}

/// The offers in the service's answer, ranked and kept for `shop_buy`; shown in the list widget.
fn found(answer: Value, wish: &Wish) -> Value {
    let ranked = offers::rank(offers::parse(&answer), wish);
    if !ranked.is_empty() {
        crate::connectors::builtin::stash(offers::items(&ranked));
    }
    let out = json!({
        "found": !ranked.is_empty(),
        "offers": offers::data(&ranked),
        "sources_on": answer["sources_on"],
        "unavailable": answer["unavailable"],
    });
    if let Ok(mut f) = FOUND.lock() {
        *f = ranked;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_carry_no_written_descriptions_and_one_buys() {
        let t = tools();
        assert_eq!(t.len(), TOOLS.len());
        for tool in &t {
            assert!(tool.description == UNWRITTEN || crate::descriptions::get(&tool.name).as_deref() == Some(tool.description.as_str()), "{}", tool.name);
            // No wording a model reads in the schema either: names and types only.
            assert!(!tool.schema.to_string().contains("\"description\""), "{}", tool.name);
        }
        assert_eq!(t.iter().filter(|x| x.destructive == Some(true)).map(|x| x.name.as_str()).collect::<Vec<_>>(), [BUY]);
    }

    #[test]
    fn found_offers_are_ranked_and_kept_for_buying() {
        let answer = json!({ "sources_on": ["bestbuy"], "offers": [
            { "id": "b", "source": "bestbuy", "store": "Best Buy", "title": "Cable B", "url": "https://www.bestbuy.com/site/b.p", "price_cents": 1500, "shipping_cents": 0, "currency": "USD" },
            { "id": "a", "source": "bestbuy", "store": "Best Buy", "title": "Cable A", "url": "https://www.bestbuy.com/site/a.p", "price_cents": 900, "shipping_cents": 0, "currency": "USD" }
        ]});
        let v = found(answer, &Wish::default());
        assert_eq!(v["offers"][0]["id"], "a");
        assert_eq!(FOUND.lock().unwrap().len(), 2);
        let none = found(json!({ "sources_on": [], "offers": [], "unavailable": [{ "source": "bestbuy", "why": "no_key" }] }), &Wish::default());
        assert_eq!(none["found"], false);
        assert_eq!(none["unavailable"][0]["why"], "no_key");
    }
}
