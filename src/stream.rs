//! Streamed replies, and carrying on without a break in them (plan part H).
//!
//! The reply to a question comes in as it's written, in the Chat Completions streaming format
//! Projord's server speaks (server-sent events). [`run`] reads one attempt's stream after another:
//!
//! - **Slow to start.** With a wait given, if an attempt shows no sign of answering in time, the
//!   next starts as well, and whichever answers first is kept; the other is cancelled.
//! - **Dies partway.** If a stream breaks, stalls or ends without finishing, the next attempt gets
//!   the same request plus the text already produced, told to carry on from exactly there. Any
//!   words it repeats are trimmed ([`join_continuation`]), so the listener hears and sees one
//!   unbroken answer.
//! - Pano says nothing about it; the log notes it.
//!
//! Only for producing text: never for a task step, which acts on the computer.
//!
//! **For the voice (part N).** `ask::answer_stream(settings, question, on_text)` calls `on_text`
//! with each new piece of the answer, in order, as soon as it's known: pieces join into exactly
//! the answer's raw text (markdown and all; `ask::speakable` turns a finished sentence into plain
//! words to say). It returns the finished, tidied answer (with "That's from …" when it came from
//! a search) once the reply is done; the relay's usage headers update the ring.

use anyhow::{anyhow, Result};
use crossbeam_channel::{Receiver, Select, Sender};
use serde_json::{json, Value};
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What a stream says, in order.
#[derive(Debug)]
pub enum Piece {
    /// The model has started (its first event): it's alive, though no words yet (a search can
    /// come first).
    Alive,
    /// More of the answer.
    Text(String),
    /// Finished. The whole reply in its usual (not streamed) shape, so it reads as a normal
    /// answer.
    Done(Value),
    Failed(anyhow::Error),
}

/// One model's stream, running on its own thread.
pub struct Attempt {
    pub rx: Receiver<Piece>,
    /// Set to stop reading it (the other model answered first).
    pub cancel: Arc<AtomicBool>,
}

/// A stream that stops sending for this long, once started, has died.
pub const STALL: Duration = Duration::from_secs(25);

/// Reads `chain`'s models' streams (see the module doc) until one finishes the answer.
/// `start(i, so_far)` starts model `i`, carrying on from `so_far` when it isn't empty. `wait` is
/// how long a model may take to show it's started before the next one starts as well (None:
/// never). `can_switch(i, error)`: whether model `i`'s error moves on. Returns which model finished, its final reply, and the whole text.
pub fn run(
    models: usize,
    wait: Option<Duration>,
    stall: Duration,
    start: &dyn Fn(usize, &str) -> Attempt,
    can_switch: &dyn Fn(usize, &anyhow::Error) -> bool,
    on_text: &mut dyn FnMut(&str),
) -> Result<(usize, Value, String)> {
    let mut produced = String::new();
    let mut next = 0usize;
    let mut last = anyhow!("no model to answer");
    'models: while next < models {
        // Waiting for a model to start, starting the next as well when one is slow.
        let mut active: Vec<(usize, Attempt)> = vec![(next, start(next, &produced))];
        next += 1;
        let mut hedge_at = wait.map(|w| Instant::now() + w);
        let (winner, first) = loop {
            if active.is_empty() {
                if next < models {
                    active.push((next, start(next, &produced)));
                    next += 1;
                    hedge_at = wait.map(|w| Instant::now() + w);
                    continue;
                }
                return Err(last);
            }
            let timeout = match hedge_at {
                Some(t) if next < models => t.saturating_duration_since(Instant::now()),
                // A model starting from cold gets longer to show it's started (projord/route.rs).
                _ => stall + crate::projord::cold_extra(),
            };
            let mut sel = Select::new();
            for (_, a) in &active {
                sel.recv(&a.rx);
            }
            let got = match sel.select_timeout(timeout) {
                Ok(op) => {
                    let k = op.index();
                    Some((k, op.recv(&active[k].1.rx)))
                }
                Err(_) => None,
            };
            match got {
                None if hedge_at.is_some() && next < models => {
                    crate::logs::append("projord", &format!("model {} is slow to start; starting the next as well", active[0].0));
                    active.push((next, start(next, &produced)));
                    next += 1;
                    hedge_at = wait.map(|w| Instant::now() + w);
                }
                None => {
                    for (_, a) in &active {
                        a.cancel.store(true, Ordering::Relaxed);
                    }
                    last = anyhow!("the AI service stopped answering");
                    active.clear();
                }
                Some((k, Ok(Piece::Failed(e)))) => {
                    let (i, a) = active.remove(k);
                    a.cancel.store(true, Ordering::Relaxed);
                    if !can_switch(i, &e) {
                        for (_, a) in &active {
                            a.cancel.store(true, Ordering::Relaxed);
                        }
                        return Err(e);
                    }
                    crate::logs::append("projord", &format!("model {i} didn't answer ({e:#}); trying the next"));
                    last = e;
                }
                Some((k, Err(_))) => {
                    let (i, a) = active.remove(k);
                    a.cancel.store(true, Ordering::Relaxed);
                    crate::logs::append("projord", &format!("model {i}'s stream closed before it started; trying the next"));
                    last = anyhow!("the stream closed before it started");
                }
                Some((k, Ok(p))) => {
                    let (i, a) = active.remove(k);
                    for (_, other) in active.drain(..) {
                        other.cancel.store(true, Ordering::Relaxed);
                    }
                    break ((i, a), p);
                }
            }
        };
        // Reading the model that started first, to the end.
        let ((i, a), mut piece) = (winner, first);
        // Carrying on from another model: hold the start back to trim what it repeats.
        let mut holding = !produced.is_empty();
        let mut held = String::new();
        let release = |held: &mut String, produced: &mut String, on_text: &mut dyn FnMut(&str)| {
            let rest = join_continuation(produced, &std::mem::take(held));
            produced.push_str(&rest);
            if !rest.is_empty() {
                on_text(&rest);
            }
        };
        loop {
            match piece {
                Piece::Alive => {}
                Piece::Text(t) if holding => {
                    held.push_str(&t);
                    if held.len() >= HOLD {
                        release(&mut held, &mut produced, on_text);
                        holding = false;
                    }
                }
                Piece::Text(t) => {
                    produced.push_str(&t);
                    on_text(&t);
                }
                Piece::Done(v) => {
                    if holding {
                        release(&mut held, &mut produced, on_text);
                    }
                    return Ok((i, v, produced));
                }
                Piece::Failed(e) => {
                    a.cancel.store(true, Ordering::Relaxed);
                    if holding {
                        release(&mut held, &mut produced, on_text);
                    }
                    if !can_switch(i, &e) {
                        return Err(e);
                    }
                    crate::logs::append("projord", &format!("model {i} stopped partway ({e:#}); the next carries on"));
                    last = e;
                    continue 'models;
                }
            }
            piece = match a.rx.recv_timeout(stall) {
                Ok(p) => p,
                Err(_) => Piece::Failed(anyhow!("the stream stalled or closed before it finished")),
            };
        }
    }
    Err(last)
}

/// The longest reasoning marker's length (llm::THINK_TAGS).
const THINK_TAGS_MAX: usize = 8;

/// How much of a continuation is held back before it's shown, to trim words it repeats.
const HOLD: usize = 48;

/// The new text to add when a model carries on from `so_far` with `more`: without the words it
/// repeated from the end of `so_far`, and with a space between sentences when it left one out.
pub fn join_continuation(so_far: &str, more: &str) -> String {
    let more_t = more.trim_start();
    // The longest end of `so_far` that `more` starts with, at least a few words long.
    let tail: Vec<(usize, char)> = so_far.char_indices().collect();
    let mut cut = 0;
    for &(i, _) in tail.iter().rev().take(400) {
        let end = &so_far[i..];
        let end_t = end.trim_start();
        if end_t.len() >= 12 && more_t.starts_with(end_t) && end_t.len() > cut {
            cut = end_t.len();
        }
    }
    let rest = if cut > 0 { &more_t[cut..] } else { more };
    let prev = so_far.chars().last();
    let first = rest.chars().next();
    match (prev, first) {
        (Some(p), Some(f)) if matches!(p, '.' | '!' | '?' | ',' | ';' | ':') && f.is_alphanumeric() => format!(" {rest}"),
        _ => rest.to_string(),
    }
}

// --- Reading each company's stream ------------------------------------------------------------------

/// Server-sent events: calls `on(event, data)` for each, until it returns false or the stream ends.
pub fn read_sse(reader: impl BufRead, mut on: impl FnMut(&str, &str) -> bool) -> std::io::Result<()> {
    let (mut event, mut data) = (String::new(), String::new());
    for line in reader.lines() {
        let line = line?;
        if line.is_empty() {
            if !data.is_empty() && !on(&event, &data) {
                return Ok(());
            }
            event.clear();
            data.clear();
        } else if let Some(v) = line.strip_prefix("event:") {
            event = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(v.strip_prefix(' ').unwrap_or(v));
        }
    }
    if !data.is_empty() {
        on(&event, &data);
    }
    Ok(())
}

/// Turns stream events into [`Piece`]s, building the whole reply as it goes. Each chunk's choices
/// carry a piece of the reply in `delta`; the usage comes in a last chunk of its own, after the
/// one with finish_reason.
pub struct Reader {
    started: bool,
    /// The text so far, and what the last chunks said (usage, finish reason).
    text: String,
    /// The tool calls so far, by index: each one's id, name and arguments as they're written.
    calls: Vec<Value>,
    last: Value,
    finished: Option<Value>,
    /// The end of the text so far that could be the start of a reasoning marker
    /// (llm::THINK_TAGS), held back until the next piece says whether it is.
    tail: String,
}

impl Reader {
    pub fn new() -> Self {
        Reader { started: false, text: String::new(), calls: Vec::new(), last: Value::Null, finished: None, tail: String::new() }
    }

    /// The finished reply, once the stream said it's done.
    pub fn finished(&self) -> Option<&Value> {
        self.finished.as_ref()
    }

    /// A piece of the reply as it may be shown and said: never a reasoning marker, even one
    /// split across pieces. The whole reply drops the reasoning before one (llm::chat_text).
    fn shown(&mut self, t: &str) -> String {
        let mut s = std::mem::take(&mut self.tail) + t;
        for tag in crate::llm::THINK_TAGS {
            s = s.replace(tag, "");
        }
        // Hold back an ending that a marker could start with ("<", "</th").
        let keep = (1..s.len().min(THINK_TAGS_MAX) + 1)
            .rev()
            .find(|&n| s.is_char_boundary(s.len() - n) && crate::llm::THINK_TAGS.iter().any(|tag| tag.starts_with(&s[s.len() - n..])))
            .unwrap_or(0);
        self.tail = s.split_off(s.len() - keep);
        s
    }

    /// One event.
    pub fn feed(&mut self, data: &str, out: &mut Vec<Piece>) {
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            if data.trim() != "[DONE]" {
                out.push(Piece::Failed(anyhow!("the stream sent something unreadable")));
            }
            return;
        };
        if !self.started {
            self.started = true;
            out.push(Piece::Alive);
        }
        if v.get("error").is_some() {
            out.push(Piece::Failed(anyhow!("Projord's AI stopped: {}", v["error"]["message"].as_str().unwrap_or("an error"))));
            return;
        }
        let choice = &v["choices"][0];
        if let Some(t) = choice["delta"]["content"].as_str().filter(|t| !t.is_empty()) {
            self.text.push_str(t);
            let shown = self.shown(t);
            if !shown.is_empty() {
                out.push(Piece::Text(shown));
            }
        }
        // A tool call comes in pieces by index: its id and name first, its arguments a bit at a time.
        for d in choice["delta"]["tool_calls"].as_array().into_iter().flatten() {
            let i = d["index"].as_u64().unwrap_or(self.calls.len() as u64) as usize;
            while self.calls.len() <= i {
                self.calls.push(json!({ "id": "", "type": "function", "function": { "name": "", "arguments": "" } }));
            }
            let c = &mut self.calls[i];
            if let Some(id) = d["id"].as_str().filter(|s| !s.is_empty()) {
                c["id"] = id.into();
            }
            if let Some(n) = d["function"]["name"].as_str() {
                let name = format!("{}{n}", c["function"]["name"].as_str().unwrap_or(""));
                c["function"]["name"] = name.into();
            }
            if let Some(a) = d["function"]["arguments"].as_str() {
                let args = format!("{}{a}", c["function"]["arguments"].as_str().unwrap_or(""));
                c["function"]["arguments"] = args.into();
            }
        }
        if v.get("usage").is_some_and(|u| !u.is_null()) {
            self.last["usage"] = v["usage"].clone();
        }
        if let Some(m) = v["model"].as_str() {
            self.last["model"] = m.into();
        }
        if choice["finish_reason"].is_string() && !self.tail.is_empty() {
            out.push(Piece::Text(std::mem::take(&mut self.tail)));
        }
        if choice["finish_reason"].is_string() || self.finished.is_some() {
            let reason = if choice["finish_reason"].is_string() { choice["finish_reason"].clone() } else { self.last["finish_reason"].clone() };
            self.last["finish_reason"] = reason.clone();
            let mut message = json!({ "role": "assistant", "content": self.text });
            if !self.calls.is_empty() {
                message["tool_calls"] = json!(self.calls);
            }
            self.finished = Some(json!({
                "model": self.last["model"],
                "choices": [{ "message": message, "finish_reason": reason }],
                "usage": self.last["usage"],
            }));
        }
    }
}

/// Starts one streamed request on its own thread.
pub fn start(url: String, headers: Vec<(String, String)>, mut body: Value) -> Attempt {
    body["stream"] = true.into();
    let (tx, rx) = crossbeam_channel::unbounded();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let _ = std::thread::Builder::new().name("ai stream".into()).spawn(move || {
        if let Err(e) = stream_into(&url, &headers, body, &tx, &stop) {
            let _ = tx.send(Piece::Failed(e));
        }
    });
    Attempt { rx, cancel }
}

fn stream_into(url: &str, headers: &[(String, String)], body: Value, tx: &Sender<Piece>, stop: &AtomicBool) -> Result<()> {
    crate::agreement::require()?;
    let mut req = crate::llm::agent().post(url);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    let body = crate::projord::with_conversation(url, &body).unwrap_or(body);
    // The exact bytes sent, which a Projord session key's proof covers (session_key.rs).
    let bytes = serde_json::to_vec(&body)?;
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
        req = req.header("content-type", "application/json");
    }
    if let Some(p) = crate::session_key::proof_for("POST", url, headers, &bytes) {
        req = req.header(crate::session_key::HEADER, p);
    }
    let mut resp = req.send(&bytes[..]).map_err(|e| {
        crate::orb::online(false);
        anyhow!("network error: {e}")
    })?;
    crate::orb::online(true);
    let status = resp.status().as_u16();
    let relay = crate::projord::is_relay(url);
    let answered = {
        let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
        if relay {
            crate::projord::read_headers(header("x-projord-usage-left").as_deref(), header("x-projord-usage-resets").as_deref());
            crate::projord::note_answer();
        }
        header("x-projord-model")
    };
    if !(200..300).contains(&status) {
        if relay && status == 401 {
            crate::account::drop_access_token();
        }
        let text = resp.body_mut().read_to_string().unwrap_or_default();
        if relay && status == 403 && crate::account::note_agreement_body(&text) {
            return Err(crate::account::NeedsAgreement.into());
        }
        if relay && status == 429 {
            if let Some(out) = crate::projord::out_of_usage(&text) {
                return Err(out.into());
            }
        }
        let snippet: String = text.chars().take(700).collect();
        anyhow::bail!("HTTP {status}: {snippet}");
    }
    let mut reader = Reader::new();
    let mut gone = false;
    let r = std::io::BufReader::new(resp.into_body().into_reader());
    read_sse(r, |_, data| {
        if stop.load(Ordering::Relaxed) {
            gone = true;
            return false;
        }
        let mut out = Vec::new();
        reader.feed(data, &mut out);
        for p in out {
            if tx.send(p).is_err() {
                gone = true;
                return false;
            }
        }
        reader.finished().is_none()
    })
    .map_err(|e| anyhow!("the stream broke: {e}"))?;
    if gone {
        return Ok(());
    }
    let Some(mut done) = reader.finished().cloned() else {
        anyhow::bail!("the stream ended before the answer finished");
    };
    // Projord's route names which of its models answered (projord/route.rs `answered`).
    if let Some(m) = answered {
        done["model"] = Value::String(m);
    }
    crate::usage::record(&done);
    let _ = tx.send(Piece::Done(done));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A model that sends `words`, then finishes, or dies after `die_after` of them.
    fn fake(words: Vec<&'static str>, die_after: Option<usize>, delay: Duration) -> Attempt {
        let (tx, rx) = crossbeam_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let _ = tx.send(Piece::Alive);
            for (n, w) in words.iter().enumerate() {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                if die_after == Some(n) {
                    let _ = tx.send(Piece::Failed(anyhow!("connection reset")));
                    return;
                }
                let _ = tx.send(Piece::Text(w.to_string()));
                std::thread::sleep(Duration::from_millis(2));
            }
            let _ = tx.send(Piece::Done(json!({ "ok": true })));
        });
        Attempt { rx, cancel }
    }

    #[test]
    fn carries_on_when_a_stream_dies_mid_sentence() {
        let asked = Mutex::new(Vec::new());
        let start = |i: usize, so_far: &str| {
            asked.lock().unwrap().push((i, so_far.to_string()));
            match i {
                // Dies partway through the second sentence.
                0 => fake(vec!["The Eiffel Tower ", "is 330 metres tall. ", "It was ", "built in"], Some(3), Duration::ZERO),
                // Carries on, repeating the end it saw.
                _ => fake(vec!["is 330 metres tall. It was built ", "in 1889 for the World's Fair."], None, Duration::ZERO),
            }
        };
        let mut heard = String::new();
        let (i, _, text) = run(3, None, Duration::from_secs(5), &start, &|_, _| true, &mut |t| heard.push_str(t)).unwrap();
        assert_eq!(i, 1);
        assert_eq!(text, "The Eiffel Tower is 330 metres tall. It was built in 1889 for the World's Fair.");
        assert_eq!(heard, text, "the listener hears one unbroken answer");
        let asked = asked.into_inner().unwrap();
        assert_eq!(asked[1], (1, "The Eiffel Tower is 330 metres tall. It was ".to_string()), "the next model sees what was said");
    }

    #[test]
    fn starts_the_next_model_when_one_is_slow() {
        let start = |i: usize, _: &str| match i {
            // Starts just after the next one: too late, so it's cancelled and never heard.
            0 => fake(vec!["LOSER TEXT"], None, Duration::from_millis(400)),
            _ => fake(vec!["Quick ", "answer."], None, Duration::ZERO),
        };
        let t = Instant::now();
        let mut heard = String::new();
        let (i, _, text) = run(2, Some(Duration::from_millis(100)), Duration::from_secs(5), &start, &|_, _| true, &mut |t| heard.push_str(t)).unwrap();
        assert_eq!((i, text.as_str()), (1, "Quick answer."));
        assert_eq!(heard, "Quick answer.", "nothing of the slower model is shown, said or kept");
        assert!(t.elapsed() < Duration::from_secs(2), "didn't wait for the slow one");
    }

    #[test]
    fn stops_on_errors_every_model_would_give() {
        let start = |_: usize, _: &str| {
            let (tx, rx) = crossbeam_channel::unbounded();
            tx.send(Piece::Failed(anyhow!("out of usage"))).unwrap();
            Attempt { rx, cancel: Arc::new(AtomicBool::new(false)) }
        };
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let counted = |i: usize, s: &str| {
            calls.fetch_add(1, Ordering::Relaxed);
            start(i, s)
        };
        assert!(run(3, None, Duration::from_secs(1), &counted, &|_, _| false, &mut |_| {}).is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn joins_a_continuation() {
        assert_eq!(join_continuation("It was built in", " 1889."), " 1889.");
        assert_eq!(join_continuation("It's tall. It was built", "tall. It was built in 1889."), " in 1889.");
        assert_eq!(join_continuation("It's 330 metres tall.", "It was built in 1889."), " It was built in 1889.");
        assert_eq!(join_continuation("It was bui", "lt in 1889."), "lt in 1889.");
    }

    fn feed_all(sse: &str) -> (String, Option<Value>, bool) {
        let mut r = Reader::new();
        let mut text = String::new();
        let mut failed = false;
        read_sse(std::io::Cursor::new(sse.to_string()), |_, d| {
            let mut out = Vec::new();
            r.feed(d, &mut out);
            for p in out {
                match p {
                    Piece::Text(t) => text.push_str(&t),
                    Piece::Failed(_) => failed = true,
                    _ => {}
                }
            }
            true
        })
        .unwrap();
        (text, r.finished().cloned(), failed)
    }

    /// A reasoning marker split across pieces is never shown, and words with "<" still are.
    #[test]
    fn reasoning_markers_never_stream() {
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"One.</th\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\"ink> Two < three.\"},\"finish_reason\":\"stop\"}]}\n\n";
        let (text, done, _) = feed_all(sse);
        assert_eq!(text, "One. Two < three.");
        assert_eq!(crate::llm::chat_text(&done.unwrap()), "Two < three.");
        let (text, _, _) = feed_all("data: {\"choices\":[{\"delta\":{\"content\":\"a <\"},\"finish_reason\":\"stop\"}]}\n\n");
        assert_eq!(text, "a <", "a held ending comes out at the end");
    }

    #[test]
    fn reads_the_stream() {
        // Usage in a chunk of its own after the finish, then [DONE].
        let chat = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Rain \"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"later.\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2}}\n\n\
data: [DONE]\n\n";
        let (text, done, failed) = feed_all(chat);
        let done = done.unwrap();
        assert_eq!((text.as_str(), failed), ("Rain later.", false));
        assert_eq!(crate::llm::chat_text(&done), "Rain later.");
        assert_eq!(done["usage"]["completion_tokens"], 2);
        assert_eq!(done["choices"][0]["finish_reason"], "stop");
        let (_, done, _) = feed_all("data: {\"choices\":[{\"delta\":{\"content\":\"Rai\"}}]}\n\n");
        assert!(done.is_none(), "cut off before the finish");
        let (_, _, failed) = feed_all("data: {\"error\":{\"message\":\"down\"}}\n\n");
        assert!(failed);
    }

    /// A reply with words and then a tool call, its id and name first and its arguments in pieces,
    /// comes out whole in the usual (not streamed) shape.
    #[test]
    fn builds_tool_calls_from_their_pieces() {
        let chat = "data: {\"choices\":[{\"delta\":{\"content\":\"On it.\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"type\":\"function\",\"function\":{\"name\":\"computer\",\"arguments\":\"\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"action\\\":\"}}]}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"screenshot\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";
        let (text, done, failed) = feed_all(chat);
        assert_eq!((text.as_str(), failed), ("On it.", false));
        let msg = &done.unwrap()["choices"][0]["message"];
        assert_eq!(msg["tool_calls"][0]["id"], "c1");
        assert_eq!(msg["tool_calls"][0]["function"]["name"], "computer");
        assert_eq!(msg["tool_calls"][0]["function"]["arguments"], "{\"action\":\"screenshot\"}");
    }
}
