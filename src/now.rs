//! The time now, as Unix time (UTC).

/// Seconds since 1970.
pub fn secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Milliseconds since 1970.
pub fn millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
