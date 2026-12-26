//! What's left of the person's usage, and the accounts service's usage answer. Part of Projord's AI (mod.rs re-exports it).

#[allow(unused_imports)]
use super::*;
use std::sync::atomic::AtomicBool;

// --- What's left ---------------------------------------------------------------------------------

/// Usage left, 0 to 1, as f32 bits, of whichever limit (day or month) runs out first; UNKNOWN
/// until Projord says.
static LEFT: AtomicU32 = AtomicU32::new(UNKNOWN);
pub(super) const UNKNOWN: u32 = u32::MAX;
/// When that limit resets.
static RESETS: Mutex<Option<DateTime<Utc>>> = Mutex::new(None);
/// That limit is the month's (`limited_by: "month"`), not the day's.
static MONTH: AtomicBool = AtomicBool::new(false);
/// Set when the relay said usage is out (HTTP 429, `out_of_usage`): until this time, new
/// requests get the line instead of being sent. Cleared by any answer that went through.
static OUT_UNTIL: Mutex<Option<DateTime<Utc>>> = Mutex::new(None);
/// Set while Projord says Free usage is paused for the month (its monthly budget is spent):
/// the line to say instead of "That's all of today's usage". Cleared when Projord says it's back.
static PAUSED: Mutex<Option<String>> = Mutex::new(None);
/// The running engine uses Projord's AI: only then does the bar show the ring.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The last share of usage said in the bar from a quarter down (in 5% steps), so each step is
/// said once.
static LOW_SAID: AtomicU32 = AtomicU32::new(UNKNOWN);
/// Where the "15% of today's usage left" notice goes: the running engine's bar.
static UI: Mutex<Option<crate::ui_state::UiHandle>> = Mutex::new(None);

/// Called when an engine starts: whether it uses Projord's AI, and its bar.
pub fn set_active(on: bool, ui: Option<crate::ui_state::UiHandle>) {
    ACTIVE.store(on, Ordering::Relaxed);
    if let Ok(mut u) = UI.lock() {
        *u = if on { ui } else { None };
    }
    crate::overlay::wake();
}

/// What the bar's ring shows: the usage left, while Projord's AI is in use and Projord has
/// said. None otherwise (no ring).
pub fn ring_fraction() -> Option<f32> {
    if !ACTIVE.load(Ordering::Relaxed) {
        return None;
    }
    match LEFT.load(Ordering::Relaxed) {
        UNKNOWN => None,
        bits => Some(f32::from_bits(bits)),
    }
}

#[cfg(test)]
pub(super) fn ring_fraction_bits() -> Option<f32> {
    match LEFT.load(Ordering::Relaxed) {
        UNKNOWN => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// Keeps what Projord said is left, and whether the month's limit is the one running out (None:
/// not said, the last one kept).
fn set_left(left: f32, resets: Option<DateTime<Utc>>, month: Option<bool>) {
    let left = if left.is_finite() { left.clamp(0.0, 1.0) } else { return };
    LEFT.store(left.to_bits(), Ordering::Relaxed);
    if let (Some(r), Ok(mut slot)) = (resets, RESETS.lock()) {
        *slot = Some(r);
    }
    if let Some(m) = month {
        MONTH.store(m, Ordering::Relaxed);
    }
    crate::overlay::wake();
    if let Some(text) = low_notice(left) {
        if let Some(ui) = UI.lock().ok().and_then(|u| u.clone()) {
            ui.message(text);
        }
    }
}

/// "15% of today's usage left" (or of this month's), from a quarter down, once for each 5% step
/// (approved mock-up: colour is never the only sign). None above a quarter, or when this step
/// was already said.
fn low_notice(left: f32) -> Option<String> {
    let before = LOW_SAID.load(Ordering::Relaxed);
    let (now, said) = low_step(left, before, month_back());
    LOW_SAID.store(now, Ordering::Relaxed);
    said
}

/// [`low_notice`] without the stored step: the step to keep, and what to say. `month`: the
/// month's limit is the one running out, with when it's back.
pub(super) fn low_step(left: f32, before: u32, month: Option<Option<DateTime<Utc>>>) -> (u32, Option<String>) {
    if left > 0.25 {
        return (UNKNOWN, None);
    }
    if left <= 0.0 {
        return (before, None);
    }
    let step = ((left * 20.0).ceil() as u32).max(1);
    if before == UNKNOWN || step < before {
        let line = match month {
            Some(back) => month_left_line(left, back),
            None => format!("{} of today's usage left.", percent(left)),
        };
        (step, Some(line))
    } else {
        (before, None)
    }
}

/// Reads the usage the relay's answer carries (`x-projord-usage-left`, `x-projord-usage-resets`).
/// The headers don't say which limit it is, but the day's always resets within 24 hours (midnight
/// UTC), so a reset further off is the month's.
pub fn read_headers(left: Option<&str>, resets: Option<&str>) {
    let Some(left) = left.and_then(|l| l.trim().parse::<f32>().ok()) else { return };
    let resets = resets.and_then(parse_time);
    let month = resets.map(|r| r - Utc::now() > chrono::Duration::hours(25));
    set_left(left, resets, month);
    if let Ok(mut o) = OUT_UNTIL.lock() {
        *o = None;
    }
    set_paused(None);
}

fn set_paused(line: Option<String>) {
    if let Ok(mut p) = PAUSED.lock() {
        *p = line;
    }
}

/// Whether Projord last said Free usage is paused for the month.
pub fn is_paused() -> bool {
    PAUSED.lock().map(|p| p.is_some()).unwrap_or(false)
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim()).ok().map(|t| t.with_timezone(&Utc))
}

/// Whether Projord's `limited_by` names the month's limit. Missing (older servers): the day's.
fn is_month(limited_by: &Value) -> bool {
    limited_by.as_str() == Some("month")
}

/// While the month's limit is the one running out: Some, with when it's back.
fn month_back() -> Option<Option<DateTime<Utc>>> {
    MONTH.load(Ordering::Relaxed).then(|| RESETS.lock().ok().and_then(|r| *r))
}

/// The relay refused a request because the day's or the month's usage and any credit packs are
/// used up, or because Free usage is paused for the month.
#[derive(Debug)]
pub struct OutOfUsage {
    pub resets_at: Option<DateTime<Utc>>,
}

impl std::fmt::Display for OutOfUsage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&out_line(self.resets_at))
    }
}

/// What to say while Free usage is paused: Projord's own message when it sent a usable one, else
/// "Free usage is paused until January 1. Plans and credit packs still work." The date is the
/// UTC day of `resets_at` (the 1st, as Projord counts the month), the way Projord words it.
pub fn pause_line(message: Option<&str>, resets_at: Option<DateTime<Utc>>) -> String {
    if let Some(m) = message.map(str::trim) {
        if !m.is_empty() && m.len() <= 200 && !m.contains(['\n', '<']) {
            return m.to_string();
        }
    }
    format!("Free usage is paused until {}. Plans and credit packs still work.", pause_until(resets_at))
}

/// "January 1": the UTC day Free usage is back, or "the 1st" when Projord didn't say.
pub fn pause_until(resets_at: Option<DateTime<Utc>>) -> String {
    match resets_at {
        Some(at) => at.format("%B %-d").to_string(),
        None => "the 1st".to_string(),
    }
}

impl std::error::Error for OutOfUsage {}

/// A 429 from the relay: Some when it says usage is out (and keeps that), None for any other
/// 429 (a rate limit, retried as usual).
pub fn out_of_usage(body: &str) -> Option<OutOfUsage> {
    let v: Value = serde_json::from_str(body).ok()?;
    let err = &v["error"];
    if err["code"] != "out_of_usage" {
        return None;
    }
    let resets_at = err["resets_at"].as_str().and_then(parse_time).or_else(|| RESETS.lock().ok().and_then(|r| *r));
    if err["free_paused"] == true {
        set_paused(Some(pause_line(err["message"].as_str(), err["resets_at"].as_str().and_then(parse_time))));
    } else {
        set_paused(None);
    }
    set_left(0.0, resets_at, Some(is_month(&err["limited_by"])));
    if let Ok(mut o) = OUT_UNTIL.lock() {
        // Unknown reset: held for a minute, then the relay is asked again.
        *o = Some(resets_at.unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(1)));
    }
    Some(OutOfUsage { resets_at })
}

/// Whether an error (anywhere in its chain) is the relay saying usage is out.
pub fn is_out(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.downcast_ref::<OutOfUsage>().is_some())
}

/// Before a new request on Projord's AI: the line to say instead, if the relay already said
/// usage is out and it hasn't reset yet. Something already running isn't stopped by this.
pub fn out_now() -> Option<String> {
    let mut o = OUT_UNTIL.lock().ok()?;
    let until = (*o)?;
    if Utc::now() >= until {
        *o = None;
        return None;
    }
    let resets = RESETS.lock().ok().and_then(|r| *r).or(Some(until));
    Some(out_line(resets))
}

/// Said once usage is out: the pause line while Free usage is paused, else [`today_line`].
pub fn out_line(resets_at: Option<DateTime<Utc>>) -> String {
    if let Some(line) = PAUSED.lock().ok().and_then(|p| p.clone()) {
        return line;
    }
    today_line(resets_at, MONTH.load(Ordering::Relaxed))
}

/// "That's all of today's usage until 4 pm. …", or with the month's limit used up, "That's all of
/// your usage until January 5. …"
pub fn today_line(resets_at: Option<DateTime<Utc>>, month: bool) -> String {
    let local = resets_at.map(|at| at.with_timezone(&chrono::Local));
    if month {
        let until = local.map(|at| format!(" until {}", spoken_date(at))).unwrap_or_default();
        return format!(
            "That's all of your usage{until}. I can show you the plans."
        );
    }
    let until = local.map(|at| format!(" until {}", spoken_time(at, chrono::Local::now()))).unwrap_or_default();
    format!(
        "That's all of today's usage{until}. I can show you the plans."
    )
}

/// "15% of this month's usage left. It's back on January 5."
fn month_left_line(left: f32, back: Option<DateTime<Utc>>) -> String {
    let mut s = format!("{} of this month's usage left.", percent(left));
    if let Some(at) = back {
        s.push_str(&format!(" It's back on {}.", spoken_date(at.with_timezone(&chrono::Local))));
    }
    s
}

/// A day said the way people say it: "January 5".
pub fn spoken_date<Tz: TimeZone>(at: DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    at.format("%B %-d").to_string()
}

/// A time later today said the way people say it ("4 pm", "4:30 pm", "noon"), or "tomorrow at
/// 1 am" when it's another day.
pub fn spoken_time<Tz: TimeZone>(at: DateTime<Tz>, now: DateTime<Tz>) -> String {
    let (h, m) = (at.hour(), at.minute());
    let clock = match (h, m) {
        (0, 0) => "midnight".to_string(),
        (12, 0) => "noon".to_string(),
        _ => {
            let h12 = if h % 12 == 0 { 12 } else { h % 12 };
            let half = if h < 12 { "am" } else { "pm" };
            if m == 0 { format!("{h12} {half}") } else { format!("{h12}:{m:02} {half}") }
        }
    };
    let days = at.date_naive().num_days_from_ce() - now.date_naive().num_days_from_ce();
    match days {
        d if d <= 0 => clock,
        // Midnight tonight is said as "midnight", not "tomorrow at midnight".
        1 if (h, m) == (0, 0) => clock,
        1 => format!("tomorrow at {clock}"),
        _ => format!("{} at {clock}", at.weekday()),
    }
}

/// "20%", or "less than 1%" when a little is left.
pub fn percent(left: f32) -> String {
    let p = (left * 100.0).round() as u32;
    if p == 0 && left > 0.0 {
        "Less than 1%".to_string()
    } else {
        format!("{p}%")
    }
}

// --- The accounts service ------------------------------------------------------------------------

/// How long a GET from the accounts service may take.
const GET_TIMEOUT: Duration = Duration::from_secs(8);

/// A GET from accounts.projord.com, with the sign-in when `signed_in` (account.rs `api`).
pub(super) fn get(path: &str, signed_in: bool) -> Result<Value> {
    let (status, text) = if signed_in {
        let r = crate::account::api(crate::account::Method::Get, path, None)
            .timeout(GET_TIMEOUT)
            .unreachable(|e| anyhow!("couldn't reach Projord ({e})"))
            .reply()?
            .ok_or_else(|| anyhow!("not signed in to a Projord account"))?;
        (r.status, r.text)
    } else {
        let url = format!("{ACCOUNTS_URL}{path}");
        crate::gate::check(&url)?;
        let mut res = crate::llm::agent()
            .get(&url)
            .config()
            .timeout_global(Some(GET_TIMEOUT))
            .build()
            .call()
            .map_err(|e| anyhow!("couldn't reach Projord ({e})"))?;
        (res.status().as_u16(), res.body_mut().read_to_string().unwrap_or_default())
    };
    if !(200..300).contains(&status) {
        if status == 403 && crate::account::note_agreement_body(&text) {
            return Err(crate::account::NeedsAgreement.into());
        }
        return Err(anyhow!("Projord answered HTTP {status}"));
    }
    Ok(serde_json::from_str(&text)?)
}

/// What `GET /api/usage` says.
#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub left: f32,
    pub resets_at: Option<DateTime<Utc>>,
    /// Credits left from packs, used once the day's usage runs out.
    pub pack_credits: u64,
    /// Free usage is paused for the month (Projord's monthly budget is spent) until `resets_at`.
    pub free_paused: bool,
    /// `left` and `resets_at` are the month's limit (`limited_by: "month"`), not the day's.
    pub month: bool,
}

pub(super) fn parse_usage(v: &Value) -> Option<Usage> {
    Some(Usage {
        left: v["left_fraction"].as_f64()? as f32,
        resets_at: v["resets_at"].as_str().and_then(parse_time),
        pack_credits: v["packs_credits"].as_u64().unwrap_or(0),
        free_paused: v["free_paused"] == true,
        month: is_month(&v["limited_by"]),
    })
}

/// Asks Projord what's left (and keeps it for the ring).
pub fn fetch_usage() -> Result<Usage> {
    let v = get("/api/usage", true)?;
    crate::voiceprint::note_place(&v);
    let u = parse_usage(&v).ok_or_else(|| anyhow!("Projord sent a usage answer Panoram doesn't understand"))?;
    set_left(u.left, u.resets_at, Some(u.month));
    set_paused(u.free_paused.then(|| pause_line(None, u.resets_at)));
    if u.left > 0.0 || u.pack_credits > 0 {
        if let Ok(mut o) = OUT_UNTIL.lock() {
            *o = None;
        }
    }
    Ok(u)
}

/// "20% of today's usage left. It resets at 4 pm.", or "20% of this month's usage left. It's
/// back on January 5."
pub fn usage_line(u: &Usage) -> String {
    if u.free_paused {
        let mut s = format!("Free usage is paused until {}.", pause_until(u.resets_at));
        if u.pack_credits > 0 {
            s.push_str(&format!(" You have {} from packs, and they still work.", credits(u.pack_credits)));
        }
        return s;
    }
    if u.month {
        let mut s = month_left_line(u.left, u.resets_at);
        if u.pack_credits > 0 {
            s.push_str(&format!(" You also have {} from packs.", credits(u.pack_credits)));
        }
        return s;
    }
    let mut s = format!("{} of today's usage left.", percent(u.left));
    if let Some(at) = u.resets_at {
        s.push_str(&format!(" It resets at {}.", spoken_time(at.with_timezone(&chrono::Local), chrono::Local::now())).replace("at tomorrow at", "tomorrow at"));
    }
    if u.pack_credits > 0 {
        s.push_str(&format!(" You also have {} from packs.", credits(u.pack_credits)));
    }
    s
}

/// The answer to "how much usage do I have left?".
pub fn usage_answer() -> String {
    match fetch_usage() {
        Ok(u) => usage_line(&u),
        Err(e) => {
            crate::logs::append("projord", &format!("usage: {e:#}"));
            "I can't check your usage right now. Try again in a moment.".to_string()
        }
    }
}
