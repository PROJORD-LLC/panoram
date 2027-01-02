//! Projord Wallet in Panoram: the account's payment cards, read from Projord (projord-accounts
//! worker/wallet.js, `GET /api/wallet`). Projord is the source of truth: Panoram keeps nothing of
//! it and never sees a card number (cards stay at Stripe). The answer carries each card's display
//! data and the card look the Wallet's site draws (shared/wallet-look.js there), so the bubble's
//! card (paycard.rs) matches wallet.projord.com's.
//!
//! A card's front shows its company (the network) top left and its kind ("Credit") top right, as
//! the site does. A colour the person chose earlier is sealed on their devices (e2e.rs); Panoram
//! uses it when this computer has the account's key, otherwise the card's default colour.
//!
//! Buying (connectors/builtin.rs): when Stripe's checkout offers saved cards
//! (`checkout_shows_saved_cards`), the question before it opens shows the default card and names
//! it: "…with your Visa ending in 4242?". The spoken yes and the bank's own check (3D Secure, in
//! Stripe's form) still come first.

use anyhow::{anyhow, Result};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, Deserialize)]
pub struct CardInfo {
    pub id: String,
    pub network: String,
    pub last4: String,
    pub exp_month: Option<u32>,
    pub exp_year: Option<u32>,
    #[serde(default)]
    pub funding: String,
    #[serde(default)]
    pub is_default: bool,
    /// Its colour before the person picks one.
    pub finish: String,
    /// "Visa ending in 4242".
    pub spoken: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Finish {
    pub id: String,
    pub from: String,
    pub to: String,
    pub ink: String,
    pub sheen: f32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    #[serde(default)]
    pub size: f32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Chip {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub corner: f32,
}

/// Where everything sits on a card front, as fractions of its width or height (wallet-look.js).
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Layout {
    pub aspect: f32,
    pub corner: f32,
    pub title: Spot,
    pub chip: Chip,
    pub number: Spot,
    pub expiry: Spot,
    pub network: Spot,
    pub tilt_deg: f32,
    pub enter_seconds: f32,
    pub sheen_seconds: f32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Look {
    pub layout: Layout,
    pub finishes: Vec<Finish>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Sealed {
    pub ciphertext: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Wallet {
    #[serde(default)]
    pub cards: Vec<CardInfo>,
    pub look: Look,
    pub sealed: Option<Sealed>,
    pub key_id: Option<String>,
    #[serde(default)]
    pub checkout_shows_saved_cards: bool,
}

/// What the bubble draws: one card's front.
#[derive(Debug, Clone)]
pub struct Face {
    /// Top left: the card's company (its network, "Visa"); drawn at the layout's `title` spot.
    pub company: String,
    pub number: String,
    pub expiry: String,
    /// Top right: its kind ("Credit", "Debit"); drawn right-aligned at the layout's `network` spot.
    pub kind: String,
    pub from: [f32; 3],
    pub to: [f32; 3],
    pub ink: [f32; 3],
    pub sheen: f32,
    pub layout: Layout,
}

fn hex(c: &str) -> Option<[f32; 3]> {
    let c = c.strip_prefix('#')?;
    if c.len() != 6 {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&c[i..i + 2], 16).ok().map(f32::from);
    Some([v(0)?, v(2)?, v(4)?])
}

fn kind_name(funding: &str) -> &'static str {
    match funding {
        "credit" => "Credit",
        "debit" => "Debit",
        "prepaid" => "Prepaid",
        _ => "Card",
    }
}

impl Wallet {
    pub fn default_card(&self) -> Option<&CardInfo> {
        self.cards.iter().find(|c| c.is_default)
    }

    /// The person's own nicknames and colours, if this computer has the account's key.
    fn mine(&self, account_id: &str) -> Value {
        let (Some(sealed), Some(id)) = (&self.sealed, &self.key_id) else { return Value::Null };
        crate::e2e::device_key(account_id, id)
            .and_then(|key| crate::e2e::open_record(&key, account_id, "wallet", &sealed.ciphertext).ok())
            .unwrap_or(Value::Null)
    }

    /// A card's front, in the person's colour when it can be read here.
    pub fn face(&self, card: &CardInfo, mine: &Value) -> Option<Face> {
        let own = &mine["cards"][&card.id];
        let finish_id = own["finish"].as_str().unwrap_or(&card.finish);
        let f = self.look.finishes.iter().find(|f| f.id == finish_id).or_else(|| self.look.finishes.iter().find(|f| f.id == card.finish)).or(self.look.finishes.first())?;
        Some(Face {
            company: card.network.clone(),
            number: format!("•••• {}", card.last4),
            expiry: match (card.exp_month, card.exp_year) {
                (Some(m), Some(y)) => format!("{m:02}/{:02}", y % 100),
                _ => String::new(),
            },
            kind: kind_name(&card.funding).to_string(),
            from: hex(&f.from)?,
            to: hex(&f.to)?,
            ink: hex(&f.ink)?,
            sheen: f.sheen.clamp(0.0, 1.0),
            layout: self.look.layout,
        })
    }
}

/// The Wallet, from Projord. Quick or nothing: buying never waits long on it.
pub fn fetch() -> Result<Wallet> {
    let r = crate::account::api(crate::account::Method::Get, "/api/wallet", None)
        .timeout(Duration::from_millis(2500))
        .unreachable(|e| anyhow!("couldn't reach Projord ({e})"))
        .reply()?
        .ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
    if r.status != 200 {
        return Err(anyhow!("Projord's Wallet answered HTTP {}", r.status));
    }
    Ok(serde_json::from_str(&r.text)?)
}

/// The question before a checkout opens, with the default card shown and named when Stripe's
/// form will offer it ("…by the month, with your Visa ending in 4242?"). Unchanged otherwise.
pub fn with_default_card(question: String) -> String {
    let Some(user) = crate::account::signed_in() else { return question };
    let Ok(w) = fetch() else { return question };
    if !w.checkout_shows_saved_cards {
        return question;
    }
    let Some(card) = w.default_card() else { return question };
    if let Some(face) = w.face(card, &w.mine(&user.id)) {
        crate::widgets::wallet_card::offer(face);
    }
    ask_with(&question, &card.spoken)
}

/// The Wallet's default card for a purchase paid from it (shop/pay.rs): its card shown in the
/// bubble, and how it's said ("Visa ending in 4242"). None when there's no card or no answer.
pub fn default_card_shown() -> Option<String> {
    let user = crate::account::signed_in()?;
    let w = fetch().ok()?;
    let card = w.default_card()?;
    if let Some(face) = w.face(card, &w.mine(&user.id)) {
        crate::widgets::wallet_card::offer(face);
    }
    Some(card.spoken.clone())
}

/// The question as the AI reads it back after a no: a card's last four digits left out ("your Visa
/// ending in 4242" becomes "your Visa"). The AI only needs to know what was declined.
pub fn without_digits(question: &str) -> String {
    let mut out = String::with_capacity(question.len());
    let mut rest = question;
    while let Some(i) = rest.find(" ending in ") {
        let after = &rest[i + " ending in ".len()..];
        let digits = after.chars().take_while(char::is_ascii_digit).count();
        if digits == 4 {
            out.push_str(&rest[..i]);
            rest = &after[digits..];
        } else {
            out.push_str(&rest[..i + " ending in ".len()]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn ask_with(question: &str, spoken: &str) -> String {
    match question.strip_suffix('?') {
        Some(q) => format!("{q}, with your {spoken}?"),
        None => format!("{question} With your {spoken}."),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn the_ai_never_reads_a_cards_digits() {
        let q = ask_with("Should I subscribe to Pro by the month?", "Visa ending in 4242");
        assert_eq!(without_digits(&q), "Should I subscribe to Pro by the month, with your Visa?");
        assert_eq!(without_digits("Delete the file ending in .txt?"), "Delete the file ending in .txt?");
    }

    // GET /api/wallet as projord-accounts answers it (worker/wallet.js, shared/wallet-look.js).
    pub(crate) fn sample() -> Wallet {
        serde_json::from_value(serde_json::json!({
            "cards": [
                { "id": "pm_aaaaaaaa", "brand": "visa", "network": "Visa", "last4": "4242", "exp_month": 8, "exp_year": 2029, "funding": "credit", "country": "US", "wallet": null, "is_default": true, "added_at": null, "finish": "blue", "spoken": "Visa ending in 4242" },
                { "id": "pm_bbbbbbbb", "brand": "amex", "network": "American Express", "last4": "1005", "exp_month": 1, "exp_year": 2030, "funding": "debit", "country": "US", "wallet": "apple_pay", "is_default": false, "added_at": null, "finish": "silver", "spoken": "American Express ending in 1005" }
            ],
            "default_id": "pm_aaaaaaaa",
            "look": {
                "layout": { "aspect": 1.5858, "corner": 0.037, "title": { "x": 0.07, "y": 0.17, "size": 0.058 },
                    "chip": { "x": 0.085, "y": 0.34, "w": 0.125, "h": 0.095, "corner": 0.016 },
                    "number": { "x": 0.07, "y": 0.72, "size": 0.066 }, "expiry": { "x": 0.07, "y": 0.87, "size": 0.048 },
                    "network": { "x": 0.93, "y": 0.87, "size": 0.07 }, "tilt_deg": 7, "enter_seconds": 0.9, "sheen_seconds": 1.6 },
                "finishes": [
                    { "id": "graphite", "name": "Graphite", "from": "#454b55", "to": "#16191e", "ink": "#f4f6f8", "sheen": 0.32 },
                    { "id": "silver", "name": "Silver", "from": "#f1f3f6", "to": "#a9b1bc", "ink": "#1d2026", "sheen": 0.5 },
                    { "id": "gold", "name": "Gold", "from": "#f6e2a6", "to": "#c2943a", "ink": "#2a210f", "sheen": 0.5 },
                    { "id": "blue", "name": "Blue", "from": "#3d86ff", "to": "#0b3fae", "ink": "#ffffff", "sheen": 0.38 }
                ]
            },
            "sealed": null, "key_id": null, "checkout_shows_saved_cards": false
        }))
        .unwrap()
    }

    #[test]
    fn reads_projords_answer() {
        let w = sample();
        let card = w.default_card().unwrap();
        assert_eq!(card.spoken, "Visa ending in 4242");
        let face = w.face(card, &Value::Null).unwrap();
        assert_eq!((face.company.as_str(), face.number.as_str(), face.expiry.as_str(), face.kind.as_str()), ("Visa", "•••• 4242", "08/29", "Credit"));
        assert_eq!(face.from, [61.0, 134.0, 255.0]);
    }

    #[test]
    fn the_persons_own_colour_wins() {
        let w = sample();
        let mine = serde_json::json!({ "cards": { "pm_bbbbbbbb": { "finish": "gold" } } });
        let face = w.face(&w.cards[1], &mine).unwrap();
        assert_eq!(face.company, "American Express");
        assert_eq!(face.ink, [42.0, 33.0, 15.0]);
        // A colour this copy doesn't know falls back to the card's own.
        let odd = serde_json::json!({ "cards": { "pm_bbbbbbbb": { "finish": "neon" } } });
        assert_eq!(w.face(&w.cards[1], &odd).unwrap().from, hex("#f1f3f6").unwrap());
    }

    #[test]
    fn names_the_card_in_the_question() {
        assert_eq!(ask_with("Should I open the checkout for Pro by the month?", "Visa ending in 4242"), "Should I open the checkout for Pro by the month, with your Visa ending in 4242?");
    }
}
