//! Running token totals for the current session (since Enable was pressed), read from the usage
//! block every provider returns with each response.

use serde_json::Value;
use std::sync::atomic::{AtomicU64, Ordering};

static INPUT: AtomicU64 = AtomicU64::new(0);
static CACHED: AtomicU64 = AtomicU64::new(0);
static OUTPUT: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Totals {
    /// All prompt tokens, cached ones included.
    pub input: u64,
    /// The part of `input` that was read from the provider's prompt cache (billed at a discount).
    pub cached: u64,
    /// Generated tokens, reasoning included.
    pub output: u64,
    pub requests: u64,
}

pub fn reset() {
    for c in [&INPUT, &CACHED, &OUTPUT, &REQUESTS] {
        c.store(0, Ordering::Relaxed);
    }
}

pub fn totals() -> Totals {
    Totals {
        input: INPUT.load(Ordering::Relaxed),
        cached: CACHED.load(Ordering::Relaxed),
        output: OUTPUT.load(Ordering::Relaxed),
        requests: REQUESTS.load(Ordering::Relaxed),
    }
}

/// Adds one successful response's usage to the totals.
pub fn record(response: &Value) {
    let t = parse(response);
    INPUT.fetch_add(t.input, Ordering::Relaxed);
    CACHED.fetch_add(t.cached, Ordering::Relaxed);
    OUTPUT.fetch_add(t.output, Ordering::Relaxed);
    REQUESTS.fetch_add(1, Ordering::Relaxed);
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
        };
    }
    let Some(u) = v.get("usage") else { return Totals::default() };
    if u.get("cache_read_input_tokens").is_some() || u.get("cache_creation_input_tokens").is_some() {
        // Anthropic: input_tokens excludes the tokens read from or written to the cache.
        let read = n(u, &["cache_read_input_tokens"]);
        return Totals {
            input: n(u, &["input_tokens"]) + read + n(u, &["cache_creation_input_tokens"]),
            cached: read,
            output: n(u, &["output_tokens"]),
            requests: 1,
        };
    }
    // OpenAI Responses (input includes cached tokens), or Anthropic without cache fields.
    Totals {
        input: n(u, &["input_tokens"]),
        cached: n(u, &["input_tokens_details", "cached_tokens"]),
        output: n(u, &["output_tokens"]),
        requests: 1,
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
        assert_eq!(group(1234567), "1,234,567");
        assert_eq!(group(12), "12");
    }
}
