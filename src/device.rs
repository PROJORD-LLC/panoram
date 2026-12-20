//! Device details for a sent log (plan part C). Collected only when a log is sent.
//! SPINE STUB: part C fills this in.

/// The block put at the top of a sent log. Empty until part C is built.
pub fn report() -> String {
    String::new()
}

/// The same details as JSON, for the log row's `device` column. Null until part C is built.
pub fn json() -> serde_json::Value {
    serde_json::Value::Null
}
