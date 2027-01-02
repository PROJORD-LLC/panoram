//! Many calls of one connected service's tool at once (plan V, item 9): records to import into a
//! CRM, events to add, mails to send. A dry run lists how many calls and the first few, and sends
//! nothing; the real run asks one question naming the count (door.rs `ask_batch`), and that yes
//! covers exactly those calls, each once. The rest of a batch after a stop isn't sent.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

pub const TOOL: &str = "connector_batch";

/// Until the open model writes this tool's description (descriptions.rs), it goes with this mark:
/// descriptions steer the model, so it isn't written here.
pub const UNWRITTEN: &str = "(description not written yet)";

/// Most calls in one batch.
pub const MOST: usize = 500;

pub fn schema() -> Value {
    json!({ "type": "object", "properties": {
        "service": { "type": "string" },
        "tool": { "type": "string" },
        "calls": { "type": "array", "items": { "type": "object" }, "maxItems": MOST },
        "dry_run": { "type": "boolean" }
    }, "required": ["service", "tool", "calls"] })
}

pub fn run(input: &Value, ui: &crate::ui_state::UiHandle, speak: &crate::voice::Speak) -> Result<String> {
    let service = input["service"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("give service")?;
    let tool = input["tool"].as_str().map(str::trim).filter(|s| !s.is_empty()).context("give tool")?;
    let calls: Vec<Value> = input["calls"].as_array().cloned().unwrap_or_default();
    if calls.is_empty() {
        bail!("there are no calls");
    }
    if calls.len() > MOST {
        bail!("at most {MOST} calls in one batch; this has {}", calls.len());
    }
    let n = calls.len();
    if input["dry_run"].as_bool().unwrap_or(false) {
        let first: Vec<String> = calls.iter().take(3).map(|c| c.to_string().chars().take(300).collect()).collect();
        return Ok(format!("Dry run, nothing sent: {n} calls of {tool} in {service}. First ones:\n{}", first.join("\n")));
    }
    let what = tool.replace(['_', '-'], " ");
    crate::door::ask_batch(&format!("Should I {what} {n} times in {service}?"), &format!("{what} {n} times in {service}"), service, tool, &calls)?;
    let (mut ok, mut failed) = (0, Vec::new());
    for (i, args) in calls.iter().enumerate() {
        if crate::lanes::stopped_here() {
            break;
        }
        ui.status(format!("{service}: {} of {n}", i + 1));
        match crate::connectors::run_tool("connector_call", &json!({ "service": service, "tool": tool, "arguments": args }), ui, speak) {
            Ok(o) if !o.is_error => ok += 1,
            Ok(o) => failed.push(format!("call {}: {}", i + 1, o.text.chars().take(200).collect::<String>())),
            Err(e) => failed.push(format!("call {}: {e:#}", i + 1)),
        }
    }
    crate::door::end_batch(service, tool, &calls);
    let mut t = format!("{ok} of {n} calls of {tool} in {service} succeeded.");
    if ok + failed.len() < n {
        t.push_str(&format!(" Stopped before the last {}.", n - ok - failed.len()));
    }
    if !failed.is_empty() {
        t.push_str(&format!(" {} failed: {}.", failed.len(), failed.iter().take(5).cloned().collect::<Vec<_>>().join("; ")));
    }
    Ok(t)
}
