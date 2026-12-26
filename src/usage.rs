//! Running token totals, read from the usage block each Chat Completions reply carries: what the
//! task check reports for each task. What a person's use costs is Projord's meter's business
//! (projord/usage.rs reads what's left).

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
    /// The part of `input` the server read from its prompt cache.
    pub cached: u64,
    /// Generated tokens.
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

/// Adds one successful reply's usage to the totals.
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

/// One reply's usage: the prompt count includes cached tokens.
fn parse(v: &Value) -> Totals {
    let Some(u) = v.get("usage") else { return Totals::default() };
    Totals {
        input: n(u, &["prompt_tokens"]),
        cached: n(u, &["prompt_tokens_details", "cached_tokens"]),
        output: n(u, &["completion_tokens"]),
        requests: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_a_replys_usage() {
        let t = parse(&json!({"usage": {"prompt_tokens": 1200, "completion_tokens": 40, "prompt_tokens_details": {"cached_tokens": 1000}}}));
        assert_eq!((t.input, t.cached, t.output), (1200, 1000, 40));
        assert_eq!(parse(&json!({})), Totals::default());
    }
}
