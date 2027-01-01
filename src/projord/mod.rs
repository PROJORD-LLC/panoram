//! Projord's AI: the AI Panoram uses, Projord's own models, counted against the person's Projord
//! usage. Projord's server picks which of its models answers each request ([`OWN_MODEL`]).
//!
//! - **The relay.** Requests go to accounts.projord.com/api/ai/projord/v1/chat/completions with
//!   the Projord sign-in ([`relay`]). Each answer carries what's left of the person's usage (the
//!   day's or the month's, whichever runs out first), which the bar's ring shows (overlay.rs).
//! - **Usage.** "How much usage do I have left?" asks accounts.projord.com/api/usage. Shown as a
//!   share of the day's or the month's limit, never in dollars (projord-accounts docs/USAGE.md);
//!   credit packs in credits.
//! - **Running out.** A task already started finishes its steps (each of its calls carries an
//!   `x-projord-task` id, [`task_scope`]). The next request gets one line saying when usage
//!   resets, offering the plans.
//! - **Plans.** "What plans are there?" and "how much is Pro?" are answered from Projord's own plan
//!   list, fetched live each time, so nothing about plans or prices is built into the app.

use crate::account::ACCOUNTS_URL; // gate: an import
use crate::config::RunSettings;
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, TimeZone, Timelike, Utc};
use serde_json::Value;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;


mod local;
mod plans;
mod route;
mod usage;
mod voice;

pub use local::*;
pub use plans::*;
pub use route::*;
pub use usage::*;
pub use voice::*;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    #[test]
    fn hears_usage_and_plans() {
        assert_eq!(ask("How much usage do I have left?"), Some(Ask::UsageLeft));
        assert_eq!(ask("Pano, what's my usage?"), Some(Ask::UsageLeft));
        for own in ["How many credits do I have?", "Can you check how many credits I have left?", "What's my credit balance?", "How many credits are left?", "Check my credits."] {
            assert_eq!(ask(own), Some(Ask::UsageLeft), "{own}");
        }
        for other in ["How many GitHub credits do I have?", "What's half of my credits?", "Buy credits", "How many credits do I need to graduate?"] {
            assert_eq!(ask(other), None, "{other}");
        }
        assert_eq!(ask("How much are credits?"), Some(Ask::Packs));
        assert_eq!(ask("What plans are there?"), Some(Ask::Plans));
        assert_eq!(ask("How much is Pro?"), Some(Ask::Price("pro".into())));
        assert_eq!(ask("How much is the Max plan?"), Some(Ask::Price("max".into())));
        assert_eq!(ask("What does Plus cost?"), Some(Ask::Price("plus".into())));
        assert_eq!(ask("Show me the plans."), Some(Ask::ShowPlans));
        assert_eq!(ask("How much are credit packs?"), Some(Ask::Packs));
        assert_eq!(ask("How much is bitcoin?"), None);
        assert_eq!(ask("Open Chrome"), None);
        assert_eq!(ask("Show me the weather"), None);
    }

    fn list() -> Plans {
        parse_plans(&json!({
            "plans": [
                { "id": "free", "name": "Free", "price_cents": { "month": 0, "year": 0 }, "free_multiple": 1 },
                { "id": "plus", "name": "Plus", "price_cents": { "month": 1000, "year": 10000 }, "free_multiple": 4 },
                { "id": "pro", "name": "Pro", "price_cents": { "month": 2000, "year": 20000 }, "free_multiple": 7 },
                { "id": "max", "name": "Max", "price_cents": { "month": 6000, "year": 60000 }, "free_multiple": 20 },
                { "id": "enterprise", "name": "Enterprise" }
            ],
            "packs": [
                { "id": "credits-5", "price_cents": 500, "credits": 5000 },
                { "id": "credits-10", "price_cents": 1000, "credits": 10000 },
                { "id": "credits-25", "price_cents": 2500, "credits": 25000 }
            ]
        }))
        .unwrap()
    }

    #[test]
    fn answers_from_the_list() {
        let p = list();
        assert_eq!(
            plans_line(&p),
            "There's Free. Plus is $10 a month, or $100 a year, with 4 times Free's usage. Pro is $20 a month, or $200 a year, with 7 times. \
Max is $60 a month, or $600 a year, with 20 times. Enterprise is priced for your team. I can open the plans page if you'd like to see them."
        );
        assert_eq!(
            plan_price_line(&p, "pro"),
            "Pro is $20 a month, or $200 a year, with 7 times Free's usage. I can open the plans page if you'd like to see them."
        );
        assert!(plan_price_line(&p, "enterprise").starts_with("Enterprise is priced for your team."));
        // Once Projord's list gives Enterprise's smallest plan and page, Pano says the price.
        let mut v = json!({ "plans": [{ "id": "enterprise", "name": "Enterprise", "from": { "credits_per_month": 175000, "price_cents": { "month": 12500, "year": 125000 } }, "seat_price_cents": { "month": 2500, "year": 25000 }, "url": "https://accounts.projord.com/enterprise" }] });
        let e = parse_plans(&v).unwrap();
        assert_eq!(e.plans[0].page.as_deref(), Some("https://accounts.projord.com/enterprise"));
        assert!(plans_line(&e).starts_with("Enterprise starts at 175,000 credits a month, shared by everyone in the organization, for $125 a month, or $1,250 a year."));
        v["plans"][0]["url"] = json!("https://elsewhere.example/enterprise");
        assert_eq!(parse_plans(&v).unwrap().plans[0].page, None, "only Projord's own pages");
        // Buying is for Pano's main model (the checkout in the bubble), not the plans page.
        assert_eq!(ask("Buy a plan"), None);
        assert!(plan_price_line(&p, "ultra").starts_with("There's no plan called ultra. The plans are Free, Plus, Pro, Max and Enterprise."));
        assert_eq!(
            packs_line(&p),
            "The $5 pack gives 5,000 credits, the $10 pack 10,000 credits and the $25 pack 25,000 credits. Credits are used once the day's usage runs out. I can open the plans page if you'd like to see them."
        );
        let mut soon = p.clone();
        soon.on_sale = Some(false);
        assert!(plan_price_line(&soon, "Max").contains("It goes on sale soon."));
        assert!(parse_plans(&json!({ "plans": [] })).is_none());
    }

    #[test]
    fn says_times() {
        let tz = FixedOffset::west_opt(5 * 3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 12, 20, 10, 0, 0).unwrap();
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 20, 16, 0, 0).unwrap(), now), "4 pm");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 20, 16, 30, 0).unwrap(), now), "4:30 pm");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap(), now), "noon");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 21, 0, 0, 0).unwrap(), now), "midnight");
        assert_eq!(spoken_time(tz.with_ymd_and_hms(2026, 12, 21, 1, 0, 0).unwrap(), now), "tomorrow at 1 am");
    }

    #[test]
    fn reads_usage_and_running_out() {
        let u = parse_usage(&json!({ "left_fraction": 0.2, "resets_at": "2026-12-21T00:00:00Z", "packs_credits": 0 })).unwrap();
        assert!((u.left - 0.2).abs() < 1e-6);
        let line = usage_line(&u);
        assert!(line.starts_with("20% of today's usage left. It resets at "), "{line}");
        let packs = Usage { left: 0.004, resets_at: None, pack_credits: 5000, free_paused: false, month: false };
        assert_eq!(usage_line(&packs), "Less than 1% of today's usage left. You also have 5,000 credits from packs.");
        assert_eq!(credits(1), "1 credit");
        assert_eq!(credits(1234567), "1,234,567 credits");
        assert!(out_of_usage(r#"{"error":{"code":"rate_limited","message":"slow down"}}"#).is_none());
        let out = out_of_usage(r#"{"error":{"code":"out_of_usage","message":"Out","resets_at":"2099-01-01T00:00:00Z"}}"#).unwrap();
        assert!(out.to_string().starts_with("That's all of today's usage until "));
        assert!(out_now().is_some(), "new requests wait for the reset");
        assert!(is_out(&anyhow::Error::new(out).context("asking")));
        read_headers(Some("0.6"), None);
        assert!(out_now().is_none(), "an answer that went through clears it");
        assert!(out_line(None).ends_with("I can show you the plans."));

        // Projord's monthly budget is spent: Free usage pauses until the 1st, said as Projord says it.
        let paused = r#"{"error":{"code":"out_of_usage","message":"Free usage is paused until January 1. Plans and credit packs still work.","resets_at":"2099-01-01T00:00:00Z","free_paused":true}}"#;
        let out = out_of_usage(paused).unwrap();
        assert_eq!(out.to_string(), "Free usage is paused until January 1. Plans and credit packs still work.");
        assert!(is_paused());
        assert_eq!(ring_fraction_bits(), Some(0.0), "the ring shows none left");
        assert_eq!(out_now().as_deref(), Some("Free usage is paused until January 1. Plans and credit packs still work."));
        assert_eq!(out_line(None), "Free usage is paused until January 1. Plans and credit packs still work.");
        // Without a message, the same line from resets_at.
        out_of_usage(r#"{"error":{"code":"out_of_usage","resets_at":"2099-02-01T00:00:00Z","free_paused":true}}"#).unwrap();
        assert_eq!(out_line(None), "Free usage is paused until February 1. Plans and credit packs still work.");
        // An answer that went through (a credit pack, or Free back on) ends the pause.
        read_headers(Some("0.0"), None);
        assert!(!is_paused());
        assert!(out_line(None).starts_with("That's all of today's usage"));
        // A day's refusal after a pause is worded as the day's again.
        out_of_usage(paused).unwrap();
        out_of_usage(r#"{"error":{"code":"out_of_usage","message":"You're out of usage for today.","resets_at":"2099-01-01T00:00:00Z"}}"#).unwrap();
        assert!(!is_paused());
        // The month's limit used up: never called today's, and said with the day it's back.
        let month = r#"{"error":{"code":"out_of_usage","message":"You're out of usage until January 5.","resets_at":"2099-01-05T12:00:00Z","limited_by":"month"}}"#;
        let out = out_of_usage(month).unwrap();
        assert_eq!(
            out.to_string(),
            "That's all of your usage until January 5. I can show you the plans."
        );
        assert!(out_now().unwrap().starts_with("That's all of your usage until January 5."));
        // A later day's refusal (no limited_by: an older server) is worded as the day's again.
        out_of_usage(r#"{"error":{"code":"out_of_usage","resets_at":"2099-01-01T12:00:00Z"}}"#).unwrap();
        assert!(out_line(None).starts_with("That's all of today's usage"));
        read_headers(Some("0.6"), None);
    }

    #[test]
    fn words_the_months_usage() {
        let jan5 = Utc.with_ymd_and_hms(2027, 1, 5, 12, 0, 0).unwrap();
        let u = parse_usage(&json!({ "left_fraction": 0.2, "resets_at": "2027-01-05T12:00:00Z", "limited_by": "month", "month_left_fraction": 0.2, "month_resets_at": "2027-01-05T12:00:00Z" })).unwrap();
        assert!(u.month);
        assert_eq!(usage_line(&u), "20% of this month's usage left. It's back on January 5.");
        let packs = Usage { pack_credits: 300, ..u.clone() };
        assert_eq!(usage_line(&packs), "20% of this month's usage left. It's back on January 5. You also have 300 credits from packs.");
        assert!(!parse_usage(&json!({ "left_fraction": 0.2, "limited_by": "day" })).unwrap().month);
        assert!(!parse_usage(&json!({ "left_fraction": 0.2 })).unwrap().month, "older servers: the day's");
        assert_eq!(
            today_line(Some(jan5), true),
            "That's all of your usage until January 5. I can show you the plans."
        );
        assert!(today_line(None, true).starts_with("That's all of your usage. I can show you"));
        assert!(today_line(Some(jan5), false).starts_with("That's all of today's usage until "));
        let (_, said) = low_step(0.15, UNKNOWN, Some(Some(jan5)));
        assert_eq!(said.as_deref(), Some("15% of this month's usage left. It's back on January 5."));
        assert_eq!(low_step(0.15, UNKNOWN, Some(None)).1.as_deref(), Some("15% of this month's usage left."));
        assert_eq!(spoken_date(FixedOffset::west_opt(5 * 3600).unwrap().with_ymd_and_hms(2027, 1, 5, 0, 0, 0).unwrap()), "January 5");
    }

    #[test]
    fn words_a_free_pause() {
        let jan1 = Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap();
        assert_eq!(pause_line(None, Some(jan1)), "Free usage is paused until January 1. Plans and credit packs still work.");
        assert_eq!(pause_line(Some("  "), None), "Free usage is paused until the 1st. Plans and credit packs still work.");
        assert_eq!(pause_line(Some("Free usage is paused until March 1."), Some(jan1)), "Free usage is paused until March 1.");
        let long = "x".repeat(300);
        assert!(pause_line(Some(&long), Some(jan1)).starts_with("Free usage is paused until January 1."), "an odd message isn't said");
        assert!(pause_line(Some("<html>"), Some(jan1)).starts_with("Free usage is paused until January 1."));
        let u = parse_usage(&json!({ "left_fraction": 0, "resets_at": "2027-01-01T00:00:00Z", "packs_credits": 2000, "free_paused": true })).unwrap();
        assert!(u.free_paused);
        assert_eq!(usage_line(&u), "Free usage is paused until January 1. You have 2,000 credits from packs, and they still work.");
        let u = parse_usage(&json!({ "left_fraction": 0, "resets_at": "2027-01-01T00:00:00Z" })).unwrap();
        assert!(!u.free_paused);
    }

    #[test]
    fn says_low_usage_once_per_step() {
        assert_eq!(low_step(0.6, 3, None), (UNKNOWN, None));
        let (step, said) = low_step(0.24, UNKNOWN, None);
        assert_eq!(said.as_deref(), Some("24% of today's usage left."));
        assert_eq!(low_step(0.23, step, None).1, None, "same 5% step");
        assert_eq!(low_step(0.18, step, None).1.as_deref(), Some("18% of today's usage left."));
        assert_eq!(low_step(0.0, step, None), (step, None));
    }

    #[test]
    fn every_request_asks_for_projords_ai() {
        let s = settings();
        assert_eq!(s.model, OWN_MODEL);
        assert!(s.projord, "through the relay, with the sign-in");
        let out = || -> Result<()> { Err(OutOfUsage { resets_at: None }.into()) };
        assert!(!fails_over(&out().unwrap_err()), "out of usage isn't asked again");
        assert!(!fails_over(&anyhow!("{NOT_SIGNED_IN} Sign in again.")));
        assert!(fails_over(&anyhow!("HTTP 503: down")));
    }

    #[test]
    fn marks_a_task_relay_calls() {
        assert_eq!(task_id(), None);
        let first = {
            let _task = task_scope();
            let id = task_id().expect("an id while the task runs");
            assert_eq!(task_id().as_deref(), Some(id.as_str()), "the same id for each call");
            id
        };
        assert_eq!(task_id(), None, "none once the task ends");
        let _next = task_scope();
        assert_ne!(task_id(), Some(first), "a new id for each task");
    }

    #[test]
    fn tells_projords_server_about_the_request() {
        // Outside a task: quick, step 0.
        assert_eq!(hint().json(), serde_json::json!({ "effort": "quick", "stuck": 0, "step": 0 }));
        {
            let _task = task_scope();
            set_task_progress(1, 0);
            set_task(Some(false));
            assert_eq!(step_deadline(), Some(STEP_DEADLINE_QUICK));
            assert_eq!(hint(), Hint { complex: false, stuck: 0, step: 1 });
            set_task_progress(4, 2);
            // Turning complex keeps the count.
            set_task(Some(true));
            assert_eq!(hint().json(), serde_json::json!({ "effort": "complex", "stuck": 2, "step": 4 }));
            // A helper thread making the request carries the same hint.
            let c = thread_context();
            let seen = std::thread::spawn(move || {
                adopt(c);
                hint()
            })
            .join()
            .unwrap();
            assert_eq!(seen, hint());
        }
        assert_eq!(hint(), Hint::default(), "none once the task ends");
    }

    #[test]
    fn reads_which_model_answered() {
        assert_eq!(answered(&serde_json::json!({ "model": "projord-standard" })).as_deref(), Some("projord-standard"));
        assert_eq!(answered(&serde_json::json!({ "model": OWN_MODEL })), None, "only the name asked for");
        assert_eq!(answered(&serde_json::json!({ "model": "gpt-6-luna" })), None);
        assert_eq!(answered(&serde_json::json!({})), None);
    }

    #[test]
    fn knows_the_relay() {
        assert_eq!(relay_url(), "https://accounts.projord.com/api/ai/projord/v1/chat/completions");
        assert!(is_relay(&relay_url()));
        assert!(!is_relay("https://accounts.projord.com/api/usage"));
    }
}
