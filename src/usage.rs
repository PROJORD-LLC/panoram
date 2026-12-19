//! Running token totals for the current session (since Enable was pressed), read from the usage
//! block every provider returns with each response.

use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static INPUT: AtomicU64 = AtomicU64::new(0);
static CACHED: AtomicU64 = AtomicU64::new(0);
static OUTPUT: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);
/// Estimated spend, in billionths of a dollar.
static NANO_USD: AtomicU64 = AtomicU64::new(0);
/// Set when a response came from a model with no known price, so the total is incomplete.
static UNPRICED: AtomicBool = AtomicBool::new(false);
/// Set while the model runs on this computer: every response costs nothing.
static FREE: AtomicBool = AtomicBool::new(false);

/// Whether responses cost nothing (a model on this computer).
pub fn set_free(on: bool) {
    FREE.store(on, Ordering::Relaxed);
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Totals {
    /// All prompt tokens, cached ones included.
    pub input: u64,
    /// The part of `input` that was read from the provider's prompt cache (billed at a discount).
    pub cached: u64,
    /// Generated tokens, reasoning included.
    pub output: u64,
    pub requests: u64,
    /// Estimated cost in US dollars, or `None` if some calls used a model without a known price.
    pub usd: Option<f64>,
}

pub fn reset() {
    for c in [&INPUT, &CACHED, &OUTPUT, &REQUESTS, &NANO_USD] {
        c.store(0, Ordering::Relaxed);
    }
    UNPRICED.store(false, Ordering::Relaxed);
}

pub fn totals() -> Totals {
    Totals {
        input: INPUT.load(Ordering::Relaxed),
        cached: CACHED.load(Ordering::Relaxed),
        output: OUTPUT.load(Ordering::Relaxed),
        requests: REQUESTS.load(Ordering::Relaxed),
        usd: (!UNPRICED.load(Ordering::Relaxed)).then(|| NANO_USD.load(Ordering::Relaxed) as f64 / 1e9),
    }
}

/// Adds one successful response's usage to the totals.
pub fn record(response: &Value) {
    let t = parse(response);
    INPUT.fetch_add(t.input, Ordering::Relaxed);
    CACHED.fetch_add(t.cached, Ordering::Relaxed);
    OUTPUT.fetch_add(t.output, Ordering::Relaxed);
    REQUESTS.fetch_add(1, Ordering::Relaxed);
    if FREE.load(Ordering::Relaxed) {
        return;
    }
    match cost_usd(response) {
        Some(usd) => {
            NANO_USD.fetch_add((usd * 1e9).round() as u64, Ordering::Relaxed);
        }
        None => UNPRICED.store(true, Ordering::Relaxed),
    }
}

/// Standard API prices in US dollars per million tokens: (input, output, cache read). Cache
/// writes cost 1.25x input for the 5-minute cache and 2x for the 1-hour cache. Claude models only:
/// prices for other providers' models aren't built in, so their cost shows as unavailable.
fn price(model: &str) -> Option<(f64, f64, f64)> {
    const PRICES: &[(&str, (f64, f64, f64))] = &[
        ("claude-fable-5-2", (8.0, 40.0, 0.20)),
        ("claude-mythos-5-2", (8.0, 40.0, 0.20)),
        ("claude-fable-5-1", (10.0, 50.0, 0.25)),
        ("claude-mythos-5-1", (10.0, 50.0, 0.25)),
        ("claude-fable-5", (10.0, 50.0, 1.00)),
        ("claude-opus-5-5", (4.0, 20.0, 0.20)),
        ("claude-opus-5", (5.0, 25.0, 0.50)),
        ("claude-opus-4-8", (5.0, 25.0, 0.50)),
        ("claude-opus-4-7", (5.0, 25.0, 0.50)),
        ("claude-opus-4-6", (5.0, 25.0, 0.50)),
        ("claude-sonnet-5-5", (2.0, 10.0, 0.10)),
        ("claude-sonnet-5", (2.0, 10.0, 0.20)),
        ("claude-sonnet-4-6", (3.0, 15.0, 0.30)),
        ("claude-haiku-5-5", (0.10, 0.50, 0.01)),
        ("claude-haiku-4-5", (1.0, 5.0, 0.10)),
    ];
    // Longest matching name first, so "claude-opus-5-5" isn't priced as "claude-opus-5".
    PRICES
        .iter()
        .filter(|(name, _)| model == *name || model.starts_with(&format!("{name}-")))
        .max_by_key(|(name, _)| name.len())
        .map(|(_, p)| *p)
}

/// The cost of one response: what OpenRouter says it charged, or for Claude, from its model and
/// usage block.
fn cost_usd(v: &Value) -> Option<f64> {
    if let Some(c) = v.get("usage").and_then(|u| u.get("cost")).and_then(Value::as_f64) {
        return Some(c);
    }
    let model = v.get("model")?.as_str()?;
    let (inp, out, read) = price(model)?;
    let u = v.get("usage")?;
    let w1h = n(u, &["cache_creation", "ephemeral_1h_input_tokens"]);
    let w_all = n(u, &["cache_creation_input_tokens"]);
    let w5m = w_all.saturating_sub(w1h);
    let per = |tokens: u64, usd_per_m: f64| tokens as f64 * usd_per_m / 1e6;
    Some(
        per(n(u, &["input_tokens"]), inp)
            + per(n(u, &["cache_read_input_tokens"]), read)
            + per(w5m, inp * 1.25)
            + per(w1h, inp * 2.0)
            + per(n(u, &["output_tokens"]), out),
    )
}

/// "$0.087", "$1.24": three decimals under ten cents so small sessions still show movement.
pub fn dollars(usd: f64) -> String {
    if usd < 0.10 {
        format!("${usd:.3}")
    } else {
        format!("${usd:.2}")
    }
}

fn n(v: &Value, path: &[&str]) -> u64 {
    path.iter().try_fold(v, |v, k| v.get(*k)).and_then(Value::as_u64).unwrap_or(0)
}

/// Reads the usage of one response from any of the three providers.
fn parse(v: &Value) -> Totals {
    if let Some(m) = v.get("usageMetadata") {
        // Gemini: the prompt count already includes cached tokens; thinking is counted apart.
        return Totals {
            input: n(m, &["promptTokenCount"]),
            cached: n(m, &["cachedContentTokenCount"]),
            output: n(m, &["candidatesTokenCount"]) + n(m, &["thoughtsTokenCount"]),
            requests: 1,
            usd: None,
        };
    }
    let Some(u) = v.get("usage") else { return Totals::default() };
    if u.get("prompt_tokens").is_some() {
        // Chat Completions (OpenRouter, local servers): the prompt count includes cached tokens.
        return Totals {
            input: n(u, &["prompt_tokens"]),
            cached: n(u, &["prompt_tokens_details", "cached_tokens"]),
            output: n(u, &["completion_tokens"]),
            requests: 1,
            usd: None,
        };
    }
    if u.get("cache_read_input_tokens").is_some() || u.get("cache_creation_input_tokens").is_some() {
        // Anthropic: input_tokens excludes the tokens read from or written to the cache.
        let read = n(u, &["cache_read_input_tokens"]);
        return Totals {
            input: n(u, &["input_tokens"]) + read + n(u, &["cache_creation_input_tokens"]),
            cached: read,
            output: n(u, &["output_tokens"]),
            requests: 1,
            usd: None,
        };
    }
    // OpenAI Responses (input includes cached tokens), or Anthropic without cache fields.
    Totals {
        input: n(u, &["input_tokens"]),
        cached: n(u, &["input_tokens_details", "cached_tokens"]),
        output: n(u, &["output_tokens"]),
        requests: 1,
        usd: None,
    }
}

/// 1234567 -> "1,234,567".
pub fn group(x: u64) -> String {
    let s = x.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_each_provider() {
        let a = parse(&json!({"usage": {"input_tokens": 10, "cache_read_input_tokens": 900,
            "cache_creation_input_tokens": 90, "output_tokens": 50}}));
        assert_eq!((a.input, a.cached, a.output), (1000, 900, 50));
        let o = parse(&json!({"usage": {"input_tokens": 1000, "output_tokens": 70,
            "input_tokens_details": {"cached_tokens": 600}}}));
        assert_eq!((o.input, o.cached, o.output), (1000, 600, 70));
        let g = parse(&json!({"usageMetadata": {"promptTokenCount": 800, "candidatesTokenCount": 20,
            "thoughtsTokenCount": 30, "cachedContentTokenCount": 400}}));
        assert_eq!((g.input, g.cached, g.output), (800, 400, 50));
        let r = json!({"model": "anthropic/claude-sonnet-5.5", "usage": {"prompt_tokens": 1200,
            "completion_tokens": 40, "prompt_tokens_details": {"cached_tokens": 1000}, "cost": 0.0031}});
        let t = parse(&r);
        assert_eq!((t.input, t.cached, t.output), (1200, 1000, 40));
        assert_eq!(cost_usd(&r), Some(0.0031));
        assert_eq!(group(1234567), "1,234,567");
        // Claude Opus 5.5: 1,000 new + 10,000 cached + 2,000 written (1h) input, 500 output.
        let c = cost_usd(&json!({"model": "claude-opus-5-5", "usage": {"input_tokens": 1000,
            "cache_read_input_tokens": 10000, "cache_creation_input_tokens": 2000,
            "cache_creation": {"ephemeral_1h_input_tokens": 2000}, "output_tokens": 500}})).unwrap();
        assert!((c - (0.004 + 0.002 + 0.016 + 0.010)).abs() < 1e-9, "{c}");
        assert_eq!(price("claude-opus-5-5").unwrap().0, 4.0);
        assert_eq!(price("claude-opus-5").unwrap().0, 5.0);
        assert!(price("gpt-6.3-astra").is_none());
        assert_eq!(dollars(0.0873), "$0.087");
        assert_eq!(dollars(1.236), "$1.24");
        assert_eq!(group(12), "12");
    }
}
