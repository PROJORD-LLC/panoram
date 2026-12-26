//! Projord's AI: the AI Panoram uses, counted against the person's Projord usage. It picks a
//! model for each request by how hard it is ([`Level`], [`ROUTES`], [`route`]), and says which
//! only when asked.
//!
//! - **The relay.** Requests go to accounts.projord.com/api/ai/<service>/... instead of the AI
//!   company, with the Projord sign-in in place of a key. The body and the answer are the
//!   service's own; only the address and the sign-in header change ([`relay`]). Gemini, Anthropic
//!   and OpenAI are carried, and Projord's own model ([`OWN_MODEL`], off until it's hosted and
//!   measured). Each answer carries what's left of the person's usage (the day's or the month's,
//!   whichever runs out first), which the bar's ring shows (overlay.rs).
//! - **Usage.** "How much usage do I have left?" asks accounts.projord.com/api/usage. Shown as a
//!   share of the day's or the month's limit, never in dollars (projord-accounts docs/USAGE.md);
//!   credit packs in credits.
//! - **Running out.** A task already started finishes its steps (each of its calls carries an
//!   `x-projord-task` id, [`task_scope`]). The next request gets one line saying when usage
//!   resets, offering the plans.
//! - **Plans.** "What plans are there?" and "how much is Pro?" are answered from Projord's own plan
//!   list, fetched live each time, so nothing about plans or prices is built into the app.

use crate::account::ACCOUNTS_URL; // gate: an import
use crate::config::{Provider, RunSettings};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, TimeZone, Timelike, Utc};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;


mod plans;
mod route;
mod usage;
mod voice;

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
        // Once Projord's list gives Enterprise's seat price and page, Pano says the price.
        let mut v = json!({ "plans": [{ "id": "enterprise", "name": "Enterprise", "seat_price_cents": { "month": 1250, "year": 12500 }, "url": "https://accounts.projord.com/enterprise" }] });
        let e = parse_plans(&v).unwrap();
        assert_eq!(e.plans[0].page.as_deref(), Some("https://accounts.projord.com/enterprise"));
        assert!(plans_line(&e).starts_with("Enterprise seats start at $12.50 a month, or $125 a year."));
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
    fn picks_a_model_by_level() {
        assert_eq!(Level::Everyday.step_up(), Some(Level::Hard));
        assert_eq!(Level::Hard.step_up(), None);
        // Each level has a model at more than one company, and the step up follows its own list.
        for (level, list) in ROUTES {
            let companies: std::collections::HashSet<_> = list.iter().map(|r| r.provider).collect();
            assert!(companies.len() >= 2, "{level:?} has a second company to fail over to");
            assert_eq!(&chain(level)[..list.len()].iter().map(|s| s.agent_model.as_str()).collect::<Vec<_>>(), &list.iter().map(|r| r.model).collect::<Vec<_>>());
        }
        let everyday = chain(Level::Everyday);
        assert!(everyday.iter().all(|s| s.projord && s.fast_model.as_deref() == Some(s.agent_model.as_str())));
        assert!(chain(Level::Everyday).iter().any(|s| s.agent_model == "claude-haiku-5-5"), "steps up to the hard models");
        assert_eq!(route(Level::Hard).model, LUNA);
        assert!(ROUTES.iter().all(|(_, l)| l.last().unwrap().provider == Provider::Gemini), "Gemini last until its grid is read");
        let models: Vec<&str> = everyday.iter().map(|s| s.agent_model.as_str()).collect();
        assert_eq!(models.len(), models.iter().collect::<std::collections::HashSet<_>>().len(), "each model once");
    }

    #[test]
    fn own_model_goes_where_projord_measured_it() {
        let v = serde_json::json!({ "levels": { "simple": { "before": SONNET }, "everyday": { "before": null } }, "refresh_s": 60 });
        let (places, refresh) = parse_places(&v).unwrap();
        assert_eq!(places, [Some(SONNET.to_string()), None, None], "a level it doesn't name stays last");
        assert_eq!(refresh, 300, "asked again no sooner than every 5 minutes");
        let base = ROUTES[0].1;
        assert_eq!(place_before(places[0].as_deref(), base), 1, "just before the model it beat");
        assert_eq!(place_before(None, base), usize::MAX);
        assert_eq!(place_before(Some("a-model-panoram-no-longer-lists"), base), usize::MAX, "unknown: last");
        for bad in [serde_json::json!({}), serde_json::json!({ "levels": { "hard": { "before": 3 } } })] {
            assert!(parse_places(&bad).is_none(), "{bad}");
        }
        assert_eq!(parse_places(&serde_json::json!({ "levels": {} })).unwrap().1, 3600, "an hour unless the server says");
    }

    #[test]
    fn explores_a_share_of_members_tasks_only() {
        let v = serde_json::json!({ "levels": { "everyday": { "before": null, "explore": 0.1 }, "hard": { "before": null, "explore": 7 },
            "simple": { "before": null, "explore": "lots" } }, "refresh_s": 60 });
        assert_eq!(parse_explore(&v), [0.0, 0.1, MOST_EXPLORE], "capped; anything but a number is none");
        assert!(explores_with(0.1, true, true, 0.05));
        assert!(!explores_with(0.1, true, true, 0.5), "over the share: the usual order");
        assert!(!explores_with(0.1, true, false, 0.0), "not a Training Program member");
        assert!(!explores_with(0.1, false, true, 0.0), "Projord's own model off");
        assert!(!explores_with(0.0, true, true, 0.0));
    }

    #[test]
    fn dump_routes_lists_every_level_without_projords_own() {
        let v = dump_routes();
        for (level, list) in ROUTES {
            let got = v["levels"][level_name(level)].as_array().unwrap();
            assert_eq!(got.len(), list.len());
            for (g, r) in got.iter().zip(list) {
                assert_eq!(g["model"], r.model);
                assert_ne!(g["service"], "projord");
            }
        }
    }

    #[test]
    fn projords_own_model_only_when_switched_on() {
        // Off: the measured lists, unchanged.
        for (level, list) in ROUTES {
            assert_eq!(routes_with(level, false), list.to_vec(), "{level:?}");
            assert!(chain_with(level, false).iter().all(|s| s.provider != Provider::Projord));
        }
        assert!(OWN_MODEL_ON.load(Ordering::Relaxed), "on from launch unless config.json turns it off");
        // On: in its measured place for simple and everyday requests; until it's compared, after
        // the measured models.
        for level in [Level::Simple, Level::Everyday] {
            let list = routes_with(level, true);
            let n = list.len() - 1;
            assert_eq!(list[n], Route { provider: Provider::Projord, model: OWN_MODEL });
            assert_eq!(&list[..n], routes_with(level, false).as_slice(), "the measured models come first");
            let chain = chain_with(level, true);
            let own = chain.iter().position(|s| s.provider == Provider::Projord).unwrap();
            assert_eq!(chain[own].agent_model, OWN_MODEL);
            assert!(chain[own].projord, "through the relay, with the sign-in");
        }
        // Hard tasks get it last too, but a web question never does (no web search of its own).
        let hard = routes_with(Level::Hard, true);
        assert_eq!(hard.last(), Some(&Route { provider: Provider::Projord, model: OWN_MODEL }));
        assert!(question_chain_with(true, true).iter().all(|s| s.provider != Provider::Projord));
        assert!(question_chain_with(false, true).iter().any(|s| s.provider == Provider::Projord));
        // Each model once, however many levels a request steps up through.
        let models: Vec<String> = chain_with(Level::Simple, true).into_iter().map(|s| s.agent_model).collect();
        assert_eq!(models.len(), models.iter().collect::<std::collections::HashSet<_>>().len());
        // Its failures move on like any other company's.
        let chain = chain_with(Level::Everyday, true);
        let own = chain.iter().position(|s| s.provider == Provider::Projord).unwrap();
        let (i, _) = failover(&chain[own..], |s| if s.provider == Provider::Projord { Err(anyhow!("HTTP 503: down")) } else { Ok(()) }).unwrap();
        assert_eq!(i, 1, "its failures move on like any other company's");
    }

    #[test]
    fn fails_over_to_the_next_company() {
        let chain = chain(Level::Everyday);
        let mut tried = vec![];
        let (i, v) = failover(&chain, |s| {
            tried.push(s.provider);
            if tried.len() < 2 { Err(anyhow!("HTTP 503: down")) } else { Ok(s.agent_model.clone()) }
        })
        .unwrap();
        assert_eq!((i, v.as_str()), (1, chain[1].agent_model.as_str()));
        assert_ne!(tried[0], tried[1], "the next one is at another company");
        let out = failover(&chain, |_| -> Result<()> { Err(OutOfUsage { resets_at: None }.into()) });
        assert!(is_out(&out.unwrap_err()), "out of usage isn't moved on");
        let mut n = 0;
        let signed_out = failover(&chain, |_| -> Result<()> {
            n += 1;
            Err(anyhow!("{NOT_SIGNED_IN} Sign in again."))
        });
        assert!(signed_out.is_err() && n == 1, "signed out isn't moved on");
    }

    #[test]
    fn races_a_slow_model() {
        let chain = chain(Level::Everyday);
        let slow = chain[0].agent_model.clone();
        let f = std::sync::Arc::new(move |s: &RunSettings| -> Result<String> {
            if s.agent_model == slow {
                std::thread::sleep(Duration::from_secs(3));
            }
            Ok(s.agent_model.clone())
        });
        let t = std::time::Instant::now();
        let (i, got) = race(&chain, Duration::from_millis(100), f).unwrap();
        assert_eq!((i, got), (1, chain[1].agent_model.clone()));
        assert!(t.elapsed() < Duration::from_secs(2));
        // A model that fails moves on at once, without waiting.
        let failing = chain[0].agent_model.clone();
        let f = std::sync::Arc::new(move |s: &RunSettings| -> Result<String> {
            if s.agent_model == failing {
                anyhow::bail!("HTTP 503: down");
            }
            Ok(s.agent_model.clone())
        });
        assert_eq!(race(&chain, Duration::from_secs(30), f).unwrap().0, 1);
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
            set_step_deadline(Some(Level::Everyday));
            assert_eq!(hint(), Hint { complex: false, stuck: 0, step: 1 });
            set_task_progress(4, 2);
            // Stepping up to the hard level keeps the count.
            set_step_deadline(Some(Level::Hard));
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
        let url = relay_url(Provider::Gemini, "gemini-3.8-flash");
        assert_eq!(url, "https://accounts.projord.com/api/ai/gemini/gemini-3.8-flash:generateContent");
        assert!(is_relay(&url));
        for (_, list) in ROUTES {
            for r in list {
                assert!(relay_url(r.provider, r.model).starts_with("https://accounts.projord.com/api/ai/"), "{r:?}");
            }
        }
        assert_eq!(relay_url(Provider::Projord, OWN_MODEL), "https://accounts.projord.com/api/ai/projord/v1/chat/completions");
        for level in [Level::Simple, Level::Everyday, Level::Hard] {
            for r in routes_with(level, true) {
                assert!(is_relay(&relay_url(r.provider, r.model)), "{r:?}");
            }
        }
        assert!(!is_relay("https://accounts.projord.com/api/usage"));
        assert!(!is_relay("https://generativelanguage.googleapis.com/v1beta/models/gemini-3.8-flash:generateContent"));
    }
}
