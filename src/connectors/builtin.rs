//! Projord's own connector, the first one: Projord's plans, the person's usage and credit packs,
//! and the settings kept in the person's Projord account for Panoram and connectors (settings.rs),
//! with the same tools-and-widgets shape as any other connector. Answers come from
//! accounts.projord.com live (projord.rs), and each shows in the list widget in the bar: a plan with its
//! orb, the usage with Pano's orb and its ring, a pack with its stack of tokens.
//!
//! Buying opens the checkout for that plan or pack in the bubble (the checkout widget, widgets/checkout.rs): Projord's page with
//! Stripe's payment form in it, the one place in the bar that can be clicked and typed in. Like every purchase, it waits for the person's
//! spoken yes first. Until a plan and how often to pay are chosen, `buy` opens nothing: it shows
//! the plans (or the chosen plan) in the list widget with both prices, a month and a year, and gives the AI
//! the same, so the choice is asked with the prices in view. Enterprise opens Projord's page that
//! works out a team's price, in the same place, once Projord's plan list gives that page.

use super::mcp::Tool;
use super::Out;
use crate::widgets::list::{Item, Pic};
use crate::projord::{self, Plans};
use crate::ui_state::UiHandle;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use std::time::Instant;

pub fn tools() -> Vec<Tool> {
    let t = |name: &str, description: &str, schema: Value, read_only: bool| Tool {
        name: name.into(),
        description: description.into(),
        schema,
        read_only: Some(read_only),
        destructive: Some(!read_only),
    };
    vec![
        t("plans", "Projord's plans with their prices and usage, shown to the user as cards.", json!({ "type": "object", "properties": {} }), true),
        t("usage", "What's left of the user's Projord usage today, when it resets, and credits from packs, shown as a card. Needs a Projord sign-in.", json!({ "type": "object", "properties": {} }), true),
        t("credit_packs", "Projord's credit packs with their prices and credits, shown as cards.", json!({ "type": "object", "properties": {} }), true),
        t(
            "buy",
            "Open Stripe's checkout for a Projord plan or credit pack in the bubble, for the user to pay there. Needs a Projord sign-in. Panoram asks the user out loud first.",
            json!({ "type": "object", "properties": {
                "plan": { "type": "string", "enum": ["plus", "pro", "max", "enterprise"] },
                "period": { "type": "string", "enum": ["month", "year"] },
                "pack_dollars": { "type": "integer", "description": "For a credit pack instead: its price in dollars" }
            }}),
            false,
        ),
        t(
            "settings",
            "The settings kept in the user's Projord account for Panoram or a connector, with their values. Without a connector, which ones have settings. Secret settings show only whether they're set. Needs a Projord sign-in.",
            json!({ "type": "object", "properties": {
                "connector": { "type": "string", "description": "The id of Panoram (panoram) or a connector" }
            }}),
            true,
        ),
        t(
            "change_setting",
            "Change one of those settings in the user's Projord account, when the user asks; every computer signed in to it follows. Secret settings, such as API keys, can't be changed here: only the user sets them on accounts.projord.com. Needs a Projord sign-in.",
            json!({ "type": "object", "required": ["connector", "key", "value"], "properties": {
                "connector": { "type": "string" },
                "key": { "type": "string" },
                "value": { "description": "true or false, one of the choices, or text, as the settings tool lists it" }
            }}),
            false,
        ),
    ]
}

// ───────────────────────────── The list widget's items ─────────────────────────────

/// One card per plan: its orb, its name, its price, and its usage behind the clock, in the Plans
/// page's words and symbols ("3.5× Free's monthly usage"; Pano's spoken line says "times").
pub fn plan_items(p: &Plans) -> Vec<Item> {
    let tr = |s: String| crate::lang::tr(&s).into_owned();
    p.plans
        .iter()
        .map(|x| {
            let price = match (x.month, x.year) {
                (Some(0), _) => "Costs nothing".to_string(),
                (Some(m), Some(y)) if y > 0 => format!("{} a month, or {} a year", projord::dollars(m), projord::dollars(y)),
                (Some(m), _) => format!("{} a month", projord::dollars(m)),
                (None, _) => match x.from {
                    Some((_, m, y)) => format!("From {}", projord::price(m, y)),
                    None => "Priced for your team".to_string(),
                },
            };
            let mut lines = vec![x.name.clone(), tr(price)];
            let usage = match (x.month, x.multiple) {
                (Some(0), _) => Some("Monthly usage for everyday questions".to_string()),
                (_, Some(m)) => Some(format!("{}\u{d7} Free's monthly usage", projord::number(m))),
                (None, _) if x.from.is_some() => Some("Usage your whole organization shares".to_string()),
                _ => None,
            };
            if let Some(u) = usage {
                lines.push(format!("{} {}", crate::bar_style::glyph_word("clock"), tr(u)));
            }
            Item { pic: Pic::Orb(x.id.clone()), lines }
        })
        .collect()
}

pub fn pack_items(p: &Plans) -> Vec<Item> {
    p.packs
        .iter()
        .enumerate()
        .map(|(i, k)| {
            let mut lines = vec![format!("{} pack", projord::dollars(k.cents))];
            if let Some(c) = k.credits {
                lines.push(projord::credits(c));
            }
            Item { pic: Pic::Tokens((i + 1).min(3) as u8), lines }
        })
        .collect()
}

/// What's left, a row each: the day's (or month's) usage with when it's back, and the credits from
/// packs when there are any. One line a side, so the rows stay even.
pub fn usage_items(u: &projord::Usage) -> Vec<Item> {
    let tr = |s: String| crate::lang::tr(&s).into_owned();
    let left = projord::percent(u.left);
    let at = u.resets_at.map(|at| at.with_timezone(&chrono::Local));
    let (name, line, ring) = if u.free_paused {
        ("Free usage", format!("Paused until {}", projord::pause_until(u.resets_at)), 0.0)
    } else if u.month {
        let line = at.map_or(format!("{left} left"), |at| format!("{left} left, back on {}", projord::spoken_date(at)));
        ("This month's usage", line, u.left)
    } else {
        let line = at.map_or(format!("{left} left"), |at| {
            let time = projord::spoken_time(at, chrono::Local::now());
            // "tomorrow at 4 pm" already has its "at".
            let on = if time.contains(" at ") { "" } else { "at " };
            format!("{left} left, resets {on}{time}")
        });
        ("Today's usage", line, u.left)
    };
    let mut rows = vec![Item { pic: Pic::Usage(ring), lines: vec![tr(name.into()), tr(line)] }];
    if u.pack_credits > 0 {
        let n = projord::credits(u.pack_credits);
        let n = n.split(' ').next().unwrap_or(&n).to_string();
        rows.push(Item { pic: Pic::Tokens(3), lines: vec![tr("Credits".into()), n] });
    }
    rows
}

/// "What plans are there?" by voice: what Pano says, the shorter line the bar shows above the
/// list widget, and its items.
pub fn plans_by_voice(asked: &projord::Ask) -> (String, Option<String>, Vec<Item>) {
    use projord::Ask;
    match asked {
        Ask::UsageLeft => match projord::fetch_usage() {
            Ok(u) => (projord::usage_line(&u), Some("Your usage".into()), usage_items(&u)),
            Err(_) => (projord::usage_answer(), None, vec![]),
        },
        Ask::Plans | Ask::Packs | Ask::Price(_) => match projord::fetch_plans() {
            Ok(p) => match asked {
                Ask::Packs => (projord::packs_line(&p), Some("Credit packs".into()), pack_items(&p)),
                Ask::Price(name) => {
                    let cards: Vec<Item> = plan_items(&p).into_iter().filter(|c| c.lines[0].eq_ignore_ascii_case(name) || matches!(&c.pic, Pic::Orb(id) if id.eq_ignore_ascii_case(name))).collect();
                    (projord::plan_price_line(&p, name), None, cards)
                }
                _ => (projord::plans_line(&p), Some("Projord's plans".into()), plan_items(&p)),
            },
            Err(_) => (projord::answer(asked), None, vec![]),
        },
        Ask::ShowPlans => (projord::answer(asked), None, vec![]),
    }
}

// ───────────────────────────── As a connector ─────────────────────────────

/// Kept per task (lanes.rs), so a task's items come up with its own reply.
static STASH: crate::lanes::Scoped<Option<(Instant, Vec<Item>)>> = crate::lanes::Scoped::new();

/// The list widget's items from a tool call during a task, shown with the task's reply (agent.rs).
pub fn stash(items: Vec<Item>) {
    STASH.with(|s| *s = Some((Instant::now(), items)));
}

/// The items a task's tools gave, once, if they're from this task (the last ten minutes).
pub fn take_stash() -> Option<Vec<Item>> {
    let (at, c) = STASH.take()?;
    (at.elapsed().as_secs() < 600).then_some(c)
}

/// Items a service describes itself in its answer (docs/connectors.md, "The list widget"):
/// `structuredContent._meta["com.projord/cards"]`, a list of `{ "lines": [...], "image": "https://…" }`.
pub fn cards_from_meta(structured: &Option<Value>) -> Vec<Item> {
    let Some(list) = structured.as_ref().and_then(|s| s["_meta"]["com.projord/cards"].as_array()) else { return vec![] };
    // Every item shows (the list scales); pictures are fetched for the first MAX_PICTURES.
    list.iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let lines: Vec<String> = c["lines"].as_array()?.iter().filter_map(|l| l.as_str()).map(|l| l.chars().take(80).collect()).collect();
            let pic = if i < crate::widgets::list::MAX_PICTURES {
                Pic::Image(c["image"].as_str().and_then(crate::widgets::Picture::fetch)?)
            } else {
                Pic::Blank
            };
            Some(Item { pic, lines })
        })
        .collect()
}

pub fn call(tool: &str, args: &Value, ui: &UiHandle) -> Result<Out> {
    let ok = |t: String| Ok(Out { text: t, is_error: false });
    match tool {
        "plans" => {
            let p = projord::fetch_plans()?;
            stash(plan_items(&p));
            ok(projord::plans_line(&p))
        }
        "credit_packs" => {
            let p = projord::fetch_plans()?;
            stash(pack_items(&p));
            ok(projord::packs_line(&p))
        }
        // Settings kept in the account (settings.rs): read and changed there, never on this computer alone.
        "settings" => ok(super::settings::list(args["connector"].as_str())?),
        "change_setting" => {
            let connector = args["connector"].as_str().ok_or_else(|| anyhow!("Say which connector, by its id."))?;
            let key = args["key"].as_str().ok_or_else(|| anyhow!("Say which setting, by its key."))?;
            ok(super::settings::change(connector, key, &args["value"])?)
        }
        "usage" => {
            let u = projord::fetch_usage()?;
            stash(usage_items(&u));
            ok(projord::usage_line(&u))
        }
        "buy" => {
            let what = if let Some(d) = args["pack_dollars"].as_u64() {
                Buy::Pack(d)
            } else {
                let p = projord::fetch_plans()?;
                match choice(&p, args) {
                    Choice::Plans => {
                        stash(plan_items(&p));
                        return ok(format!("No checkout opened: no plan chosen yet. {}", projord::plans_line(&p)));
                    }
                    Choice::Period(id) => {
                        stash(plan_items(&p).into_iter().filter(|c| matches!(&c.pic, Pic::Orb(x) if *x == id)).collect());
                        return ok(format!("No checkout opened: paying monthly or yearly isn't chosen yet. {}", projord::plan_price_line(&p, &id)));
                    }
                    Choice::Team(page) => return ok(open_team_page(&p, page.as_deref(), ui)),
                    Choice::Buy(plan, period) => Buy::Plan(plan, period),
                }
            };
            let q = match &what {
                Buy::Plan(p, per) => format!("Should I open the checkout for {} by the {per}?", title(p)),
                Buy::Pack(d) => format!("Should I open the checkout for the ${d} credit pack?"),
            };
            // The Wallet's default card, shown and named with the question when Stripe's form offers it (wallet.rs).
            let q = crate::wallet::with_default_card(q);
            crate::door::ask_for_call(&q, "open a checkout")?;
            match checkout_url(&what)? {
                Checkout::Url(url) => {
                    // The user's yes above covers the checkout's own Place order or Pay press,
                    // once, on that page (screen_guard.rs): one yes for one purchase.
                    crate::door::allow_checkout(&q);
                    ui.log("Opened Stripe's checkout.");
                    crate::widgets::checkout::open(&url);
                    ok("The checkout is open in the bubble for the user to pay there. Tell them in one short sentence; it closes by itself when they're done.".into())
                }
                Checkout::Page(why) => {
                    crate::connect::open_page(&crate::account::web_page(projord::PLANS_PAGE)); // gate: a page opened in the browser
                    ok(format!("{why} Panoram opened the plans page in the browser instead; tell the user."))
                }
            }
        }
        _ => bail!("Projord has no tool called {tool}"),
    }
}

/// What `buy` was asked for, before any checkout opens.
#[derive(Debug, PartialEq)]
enum Choice {
    /// No plan named: the plans, with their prices.
    Plans,
    /// A plan without monthly or yearly: its prices.
    Period(String),
    /// Enterprise: its page, when Projord's list has one.
    Team(Option<String>),
    Buy(String, String),
}

fn choice(p: &Plans, args: &Value) -> Choice {
    let plan = args["plan"].as_str().unwrap_or("").trim().to_lowercase();
    let Some(x) = p.plans.iter().find(|x| !plan.is_empty() && (x.id == plan || x.name.eq_ignore_ascii_case(&plan))) else { return Choice::Plans };
    if x.month.is_none() {
        return Choice::Team(x.page.clone());
    }
    if x.month == Some(0) {
        return Choice::Plans;
    }
    match args["period"].as_str().map(str::trim) {
        Some("month") => Choice::Buy(x.id.clone(), "month".into()),
        Some("year") => Choice::Buy(x.id.clone(), "year".into()),
        _ => Choice::Period(x.id.clone()),
    }
}

/// Enterprise: Projord's page that works out a team's price and sells it, in the bubble's
/// checkout place (the browser where there's none). Nothing is bought by opening it, so there's
/// no spoken yes first. Until Projord's list has the page, the plans page opens in the browser.
fn open_team_page(p: &Plans, page: Option<&str>, ui: &UiHandle) -> String {
    let card: Vec<Item> = plan_items(p).into_iter().filter(|c| matches!(&c.pic, Pic::Orb(x) if x == "enterprise")).collect();
    stash(card);
    match page {
        Some(url) => {
            ui.log("Opened Enterprise's price page.");
            crate::widgets::checkout::open(url);
            "Enterprise's price page is open in the bubble, for the user to work out their team's price and buy there.".into()
        }
        None => {
            crate::connect::open_page(&crate::account::web_page(projord::PLANS_PAGE)); // gate: a page opened in the browser
            "Enterprise can't be bought in Panoram yet. Panoram opened the plans page in the browser instead.".into()
        }
    }
}

fn title(id: &str) -> String {
    let mut c = id.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq)]
enum Buy {
    Plan(String, String),
    Pack(u64),
}

enum Checkout {
    Url(String),
    /// Can't be done in the bubble: why, and the plans page opens instead.
    Page(String),
}

/// Stripe's checkout for the signed-in account, from accounts.projord.com (`POST /api/checkout`).
/// With `app`, the answer is accounts.projord.com/checkout: Projord's page holding Stripe's
/// embedded payment form, its key and secret after the `#` (never sent to a server). Someone
/// already paying by card gets Stripe's own confirm page for the switch instead.
fn checkout_url(b: &Buy) -> Result<Checkout> {
    let body = match b {
        Buy::Plan(plan, period) => json!({ "kind": "plan", "plan": plan, "period": period, "app": true }),
        Buy::Pack(d) => json!({ "kind": "pack", "pack": format!("credits-{d}"), "app": true }),
    };
    let r = crate::account::api(crate::account::Method::Post, "/api/checkout", Some(&body))
        .timeout(std::time::Duration::from_secs(15))
        .unreachable(|e| anyhow!("couldn't reach Projord ({e})"))
        .reply()?
        .ok_or_else(|| anyhow!("The user isn't signed in to a Projord account, which buying needs."))?;
    let status = r.status;
    let v: Value = serde_json::from_str(&r.text).unwrap_or_default();
    if let Some(url) = v["url"].as_str().filter(|u| u.starts_with("https://")) {
        return Ok(Checkout::Url(url.to_string()));
    }
    match v["error"]["code"].as_str() {
        // Buyers in the EU, EEA and UK tick a box about the right to cancel first, on the page.
        Some("acknowledgment_required") => Ok(Checkout::Page("This purchase needs a box ticked on the plans page first.".into())),
        Some("coming_soon") => bail!("Plans aren't on sale yet."),
        _ => bail!("Projord couldn't open the checkout (HTTP {status})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plans() -> Plans {
        projord::parse_plans(&json!({
            "plans": [
                { "id": "free", "name": "Free", "price_cents": { "month": 0, "year": 0 }, "free_multiple": 1 },
                { "id": "pro", "name": "Pro", "price_cents": { "month": 2000, "year": 20000 }, "free_multiple": 7 },
                { "id": "enterprise", "name": "Enterprise", "price_cents": {} }
            ],
            "packs": [{ "id": "credits-5", "price_cents": 500, "credits": 5000 }, { "price_cents": 1000 }]
        }))
        .unwrap()
    }

    #[test]
    fn cards_for_plans_and_packs() {
        let c = plan_items(&plans());
        assert_eq!(c.len(), 3);
        let clock = crate::bar_style::glyph_word("clock");
        assert_eq!(c[0].lines, vec!["Free".to_string(), "Costs nothing".into(), format!("{clock} Monthly usage for everyday questions")]);
        assert_eq!(c[1].lines, vec!["Pro".to_string(), "$20 a month, or $200 a year".into(), format!("{clock} 7\u{d7} Free's monthly usage")]);
        assert!(matches!(&c[1].pic, Pic::Orb(id) if id == "pro"));
        assert_eq!(c[2].lines, vec!["Enterprise", "Priced for your team"]);
        let k = pack_items(&plans());
        assert_eq!(k[0].lines, vec!["$5 pack", "5,000 credits"]);
        assert!(matches!(k[1].pic, Pic::Tokens(2)));
        let lines = |u: &projord::Usage| usage_items(u).into_iter().map(|i| i.lines.join(" | ")).collect::<Vec<_>>();
        let day = projord::Usage { left: 0.2, resets_at: None, pack_credits: 0, free_paused: false, month: false };
        assert_eq!(lines(&day), vec!["Today's usage | 20% left"]);
        // The reset time never takes the credits' place.
        let six = projord::Usage { left: 0.0, resets_at: Some(chrono::Utc::now()), pack_credits: 100_000, ..day.clone() };
        let l = lines(&six);
        assert!(l[0].starts_with("Today's usage | 0% left, resets at "), "{l:?}");
        assert_eq!(l[1], "Credits | 100,000");
        let on = |s: &str| Some(chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc));
        let paused = projord::Usage { left: 0.0, resets_at: on("2027-01-01T00:00:00Z"), pack_credits: 300, free_paused: true, month: false };
        assert_eq!(lines(&paused), vec!["Free usage | Paused until January 1", "Credits | 300"]);
        let month = projord::Usage { left: 0.2, resets_at: on("2027-01-05T12:00:00Z"), pack_credits: 300, free_paused: false, month: true };
        assert_eq!(lines(&month), vec!["This month's usage | 20% left, back on January 5", "Credits | 300"]);
        assert!(usage_items(&six).iter().all(|i| i.lines.len() == 2), "one line a side");
    }

    /// The usage card as a PNG, for a look (not a check): `cargo test --profile quick usage_card_frame
    /// -- --ignored`; PANORAM_CARD_FRAMES sets the folder.
    #[test]
    #[ignore]
    fn usage_card_frame() {
        use crate::widgets::{At, Widget};
        let dir = std::env::var("PANORAM_CARD_FRAMES").unwrap_or_else(|_| std::env::temp_dir().join("panoram-card").display().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let u = projord::Usage { left: 0.2, resets_at: Some(chrono::Utc::now()), pack_credits: 100_000, free_paused: false, month: false };
        let list = crate::widgets::list::List::new(usage_items(&u), 2.0, 1120.0, f32::INFINITY).unwrap();
        let (w, h) = list.size();
        let at = At { t: 0.0, room: w, reduce: false };
        let img = image::RgbaImage::from_fn(w as u32, h as u32, |x, y| {
            let (mut c, mut a) = ([28.0, 30.0, 36.0], 1.0);
            list.paint(x as f32 + 0.5, y as f32 + 0.5, &at, &mut c, &mut a, 1.0);
            image::Rgba([c[0] as u8, c[1] as u8, c[2] as u8, 255])
        });
        img.save(format!("{dir}/usage.png")).unwrap();
    }

    /// Asked to buy before choosing: nothing opens, and the choice comes with both prices.
    #[test]
    fn buying_waits_for_a_plan_and_how_often() {
        let p = plans();
        let c = |a: Value| choice(&p, &a);
        assert_eq!(c(json!({})), Choice::Plans);
        assert_eq!(c(json!({ "plan": "free" })), Choice::Plans);
        assert_eq!(c(json!({ "plan": "ultra" })), Choice::Plans);
        assert_eq!(c(json!({ "plan": "Pro" })), Choice::Period("pro".into()));
        assert_eq!(c(json!({ "plan": "pro", "period": "week" })), Choice::Period("pro".into()));
        assert_eq!(c(json!({ "plan": "pro", "period": "year" })), Choice::Buy("pro".into(), "year".into()));
        assert_eq!(c(json!({ "plan": "enterprise", "period": "month" })), Choice::Team(None));
        let mut t = p.clone();
        t.plans[2].page = Some("https://accounts.projord.com/enterprise".into());
        assert_eq!(choice(&t, &json!({ "plan": "enterprise" })), Choice::Team(Some("https://accounts.projord.com/enterprise".into())));
        // The items a choice shows carry both prices.
        assert!(plan_items(&p)[1].lines[1].contains("a month") && plan_items(&p)[1].lines[1].contains("a year"));
    }

    #[test]
    fn its_tools_say_what_they_do() {
        let t = tools();
        assert!(t.iter().all(|t| !t.description.is_empty()));
        assert_eq!(t.iter().find(|t| t.name == "buy").and_then(|t| t.read_only), Some(false));
        // Buying is spending: the general check asks too.
        assert!(crate::door::command_needs_yes("mcp__projord__buy").is_some());
    }

    #[test]
    fn reads_cards_a_service_describes() {
        assert!(cards_from_meta(&None).is_empty());
        // No picture it can show: no card.
        assert!(cards_from_meta(&Some(json!({ "_meta": { "com.projord/cards": [{ "lines": ["A"], "image": "http://x" }] } }))).is_empty());
    }
}
