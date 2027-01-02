//! What the Shopping connector found, as Panoram holds it: each store's offer in one shape, put in
//! order for the person (fit, delivery, total price; never a commission: Projord takes none), the
//! list widget's rows, and the data the main model reads.
//!
//! The offers come from Projord's shop service (projord-accounts `worker/shop.js`), which asks each
//! store's own API with Projord's keys; this side keeps no store's data beyond the conversation.

use crate::widgets::list::{Item, Pic};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One product or part a store offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    /// The source's own id for it ("bestbuy:6505727").
    pub id: String,
    /// Where it came from: "shopify", "bestbuy", "ebay".
    pub source: String,
    /// The store that sells it, as it names itself.
    pub store: String,
    pub title: String,
    /// The store's page for it (https).
    pub url: String,
    #[serde(default)]
    pub image: Option<String>,
    /// In the currency's smallest unit.
    pub price_cents: u64,
    /// Shipping and fees, when the store says; None when unknown.
    #[serde(default)]
    pub shipping_cents: Option<u64>,
    pub currency: String,
    /// The latest delivery date the store gives ("2027-01-07"), when it does.
    #[serde(default)]
    pub delivery_by: Option<String>,
    /// Fits the vehicle asked about: true, false, or None when not checked.
    #[serde(default)]
    pub fits: Option<bool>,
    /// Stores near the person with it in stock today, nearest first, when asked.
    #[serde(default)]
    pub stock_near: Option<Vec<Nearby>>,
    /// The store's category for it, when it gives one.
    #[serde(default)]
    pub category: Option<String>,
    /// How it can be bought: "browser" (Pano checks out on the store's site), "token" (the store
    /// takes a payment token for that one sale), or "link" (Pano gives the link only).
    #[serde(default = "browser")]
    pub buy: String,
}

fn browser() -> String {
    "browser".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nearby {
    pub store: String,
    #[serde(default)]
    pub miles: Option<f32>,
}

impl Offer {
    /// The price with shipping and fees, as far as known.
    pub fn total_cents(&self) -> u64 {
        self.price_cents + self.shipping_cents.unwrap_or(0)
    }

    /// The store's site ("partsgeek.com"), from its page's address.
    pub fn site(&self) -> Option<String> {
        let host = crate::stop_signs::domain::host_of(&self.url)?;
        crate::stop_signs::domain::registrable(&host)
    }
}

/// Money as people say it: "$48.20", "48.20 EUR".
pub fn money(cents: u64, currency: &str) -> String {
    let whole = format!("{}.{:02}", cents / 100, cents % 100);
    match currency.to_uppercase().as_str() {
        "USD" | "CAD" | "AUD" => format!("${whole}"),
        "GBP" => format!("\u{a3}{whole}"),
        "EUR" => format!("\u{20ac}{whole}"),
        c => format!("{whole} {c}"),
    }
}

/// The offers in an answer from Projord's shop service; ones that don't read are left out.
pub fn parse(v: &Value) -> Vec<Offer> {
    v["offers"].as_array().map(|a| a.iter().filter_map(|o| serde_json::from_value::<Offer>(o.clone()).ok()).filter(|o| o.url.starts_with("https://")).collect()).unwrap_or_default()
}

/// What the person asked the offers to meet.
#[derive(Debug, Clone, Default)]
pub struct Wish {
    pub max_cents: Option<u64>,
    /// Delivered by this day ("2027-01-08").
    pub by: Option<String>,
    /// Stores never to use (the account's list), lower case.
    pub never: Vec<String>,
}

/// Whether a store is on the person's never list: its name or site contains one of the entries.
pub fn never_store(o: &Offer, never: &[String]) -> bool {
    let name = o.store.to_lowercase();
    let site = o.site().unwrap_or_default();
    never.iter().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).any(|n| name.contains(&n) || site.contains(&n))
}

/// The offers in the person's order: stores they never use and ones over the price left out; then
/// those that fit before unchecked ones before ones that don't, those delivered in time before the
/// rest, and the lowest total first. Nothing else orders them.
pub fn rank(mut offers: Vec<Offer>, w: &Wish) -> Vec<Offer> {
    offers.retain(|o| !never_store(o, &w.never) && w.max_cents.is_none_or(|m| o.total_cents() <= m));
    let late = |o: &Offer| match (&w.by, &o.delivery_by) {
        (Some(by), Some(d)) => d > by,
        (Some(_), None) => true,
        _ => false,
    };
    let fit = |o: &Offer| match o.fits {
        Some(true) => 0,
        None => 1,
        Some(false) => 2,
    };
    offers.sort_by(|a, b| fit(a).cmp(&fit(b)).then(late(a).cmp(&late(b))).then(a.total_cents().cmp(&b.total_cents())).then(a.title.cmp(&b.title)));
    offers
}

/// Things Pano never buys, whatever the store: alcohol, tobacco and nicotine, weapons and
/// ammunition, medicine on prescription. It gives the link instead.
pub fn regulated(o: &Offer) -> bool {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(alcohol|wine|beer|liquor|spirits|vodka|whiske?y|bourbon|rum|tequila|gin|champagne|sake|tobacco|cigars?|cigarettes?|cigarillos?|vapes?|e-?liquid|nicotine|snus|firearms?|guns?|handguns?|rifles?|shotguns?|pistols?|ammunition|ammo|cartridges? for|prescription|rx[- ]only)\b").unwrap()
    });
    RE.is_match(&o.title) || o.category.as_deref().is_some_and(|c| RE.is_match(c))
}

/// Stores whose terms forbid buying by an agent: Pano gives the link there.
pub const LINK_ONLY_SITES: &[&str] = &["amazon.com", "amazon.co.uk", "amazon.ca", "amazon.de", "amazon.fr", "amazon.it", "amazon.es", "amazon.co.jp", "amazon.in", "amazon.com.br", "amazon.com.mx", "amazon.com.au"];

/// How Pano may buy this offer: "link" when the store's terms or the item rule it out.
pub fn buy_way(o: &Offer) -> &str {
    if regulated(o) || o.site().is_some_and(|s| LINK_ONLY_SITES.contains(&s.as_str())) {
        "link"
    } else {
        o.buy.as_str()
    }
}

/// The list widget's rows: picture, title, price with delivery, store, and whether it fits.
pub fn items(offers: &[Offer]) -> Vec<Item> {
    let tr = |s: String| crate::lang::tr(&s).into_owned();
    offers
        .iter()
        .take(SHOWN)
        .enumerate()
        .map(|(i, o)| {
            let pic = match o.image.as_deref().filter(|_| i < crate::widgets::list::MAX_PICTURES).and_then(crate::widgets::Picture::fetch) {
                Some(p) => Pic::Image(p),
                None => Pic::Blank,
            };
            let mut lines = vec![o.title.chars().take(80).collect::<String>()];
            // The whole total only where the store gave delivery's price; otherwise the price, said
            // to be before delivery.
            let date = o.delivery_by.as_deref().map(day);
            lines.push(match (o.shipping_cents.is_some(), date) {
                (true, Some(date)) => {
                    let total = money(o.total_cents(), &o.currency);
                    tr(format!("{total}, delivered by {date}"))
                }
                (true, None) => money(o.total_cents(), &o.currency),
                (false, Some(date)) => {
                    let price = money(o.price_cents, &o.currency);
                    tr(format!("{price} plus delivery, delivered by {date}"))
                }
                (false, None) => {
                    let price = money(o.price_cents, &o.currency);
                    tr(format!("{price} plus delivery"))
                }
            });
            lines.push(o.store.clone());
            match o.fits {
                Some(true) => lines.push(tr("Fits your vehicle".into())),
                Some(false) => lines.push(tr("Doesn't fit your vehicle".into())),
                None => {}
            }
            if let Some(store) = o.stock_near.as_ref().and_then(|n| n.first()).map(|n| &n.store) {
                lines.push(tr(format!("In stock at {store}")));
            }
            Item { pic, lines }
        })
        .collect()
}

/// How many offers are shown and given to the model.
pub const SHOWN: usize = 6;

/// "2027-01-07" as "Thursday, January 7".
pub fn day(date: &str) -> String {
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").map(|d| d.format("%A, %B %-d").to_string()).unwrap_or_else(|_| date.to_string())
}

/// The offers as data for the main model, best first.
pub fn data(offers: &[Offer]) -> Value {
    Value::Array(
        offers
            .iter()
            .take(SHOWN)
            .map(|o| {
                json!({
                    "id": o.id,
                    "title": o.title,
                    "store": o.store,
                    "price": money(o.price_cents, &o.currency),
                    "total_before_tax": o.shipping_cents.map(|_| money(o.total_cents(), &o.currency)),
                    "delivery_by": o.delivery_by,
                    "fits": o.fits,
                    "in_stock_near": o.stock_near,
                    "buy": buy_way(o),
                    "url": o.url,
                })
            })
            .collect(),
    )
}

#[cfg(test)]
pub(crate) fn offer(id: &str, store: &str, price: u64, ship: Option<u64>, by: Option<&str>, fits: Option<bool>) -> Offer {
    Offer {
        id: id.into(),
        source: "bestbuy".into(),
        store: store.into(),
        title: format!("Item {id}"),
        url: format!("https://www.{}.com/p/{id}", store.to_lowercase().replace(' ', "")),
        image: None,
        price_cents: price,
        shipping_cents: ship,
        currency: "USD".into(),
        delivery_by: by.map(str::to_string),
        fits,
        stock_near: None,
        category: None,
        buy: "browser".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranked_by_fit_then_delivery_then_total() {
        let w = Wish { max_cents: Some(6000), by: Some("2027-01-08".into()), never: vec!["rockauto".into()] };
        let list = vec![
            offer("a", "PartsGeek", 4000, Some(820), Some("2027-01-07"), Some(true)),
            offer("b", "RockAuto", 2000, Some(0), Some("2027-01-05"), Some(true)),
            offer("c", "AutoZone", 3000, None, Some("2027-01-06"), None),
            offer("d", "Advance", 2500, Some(0), Some("2027-01-12"), Some(true)),
            offer("e", "Cheap", 1000, Some(0), Some("2027-01-05"), Some(false)),
            offer("f", "Dear", 7000, Some(0), Some("2027-01-05"), Some(true)),
        ];
        let ids: Vec<String> = rank(list, &w).into_iter().map(|o| o.id).collect();
        // Fits and in time (a), fits but late (d), unchecked (c), doesn't fit (e); RockAuto is on the
        // never list and f is over the price.
        assert_eq!(ids, ["a", "d", "c", "e"]);
    }

    #[test]
    fn totals_include_shipping_and_read_as_money() {
        let o = offer("a", "PartsGeek", 4000, Some(820), None, None);
        assert_eq!(o.total_cents(), 4820);
        assert_eq!(money(4820, "USD"), "$48.20");
        assert_eq!(money(905, "EUR"), "\u{20ac}9.05");
        assert_eq!(o.site().as_deref(), Some("partsgeek.com"));
    }

    #[test]
    fn regulated_items_and_agent_forbidding_stores_are_links() {
        let mut o = offer("a", "Shop", 1000, None, None, None);
        assert_eq!(buy_way(&o), "browser");
        o.title = "Red wine, 750 ml".into();
        assert_eq!(buy_way(&o), "link");
        o.title = "USB-C cable".into();
        o.category = Some("Ammunition".into());
        assert_eq!(buy_way(&o), "link");
        o.category = None;
        o.url = "https://www.amazon.com/dp/B0".into();
        assert_eq!(buy_way(&o), "link");
        // A word inside another isn't one: "Begin" isn't gin, "drum" isn't rum.
        let mut p = offer("b", "Shop", 1000, None, None, None);
        p.title = "Begin drum practice pad".into();
        assert!(!regulated(&p));
    }

    #[test]
    fn reads_the_services_answer() {
        let v = json!({ "offers": [
            { "id": "bestbuy:1", "source": "bestbuy", "store": "Best Buy", "title": "Cable", "url": "https://www.bestbuy.com/site/1.p", "price_cents": 1299, "currency": "USD" },
            { "id": "x", "source": "x", "store": "X", "title": "Bad", "url": "http://insecure.example/1", "price_cents": 1, "currency": "USD" },
            { "id": "broken" }
        ]});
        let o = parse(&v);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].buy, "browser");
        assert_eq!(data(&o)[0]["price"], "$12.99");
        assert!(data(&o)[0]["total_before_tax"].is_null(), "delivery's price unknown: no total");
    }

    #[test]
    fn dates_read_as_days() {
        assert_eq!(day("2027-01-07"), "Thursday, January 7");
        assert_eq!(day("soon"), "soon");
    }
}
