//! Streamed replies, and switching models without a break in them (plan part H).
//!
//! The reply to a question comes in as it's written, in each AI company's own streaming format
//! (Anthropic's and OpenAI's server-sent events, Gemini's `streamGenerateContent?alt=sse`), the
//! same through Projord's relay as straight from the company. [`run`] reads one model's stream
//! after another:
//!
//! - **Slow to start.** If a model shows no sign of answering within its level's wait
//!   (projord.rs `first_word_wait`), the next model in the chain starts as well, and whichever
//!   answers first is kept; the other is cancelled.
//! - **Dies partway.** If a stream breaks, stalls or ends without finishing, the next model gets
//!   the same request plus the text already produced, told to carry on from exactly there. Any
//!   words it repeats are trimmed ([`join_continuation`]), so the listener hears and sees one
//!   unbroken answer.
//! - Pano says nothing about switching; the log notes it.
//!
//! Only for producing text: never for a task step, which acts on the computer.
//!
//! **For the voice (part N).** `ask::answer_stream(settings, question, on_text)` calls `on_text`
//! with each new piece of the answer, in order, as soon as it's known: pieces join into exactly
//! the answer's raw text (markdown and all; `ask::speakable` turns a finished sentence into plain
//! words to say). It returns the finished, tidied answer (with "That's from …" when it came from
//! a search) once the reply is done; the service's final usage is recorded then (usage.rs, and
//! the relay's usage headers for the ring).

use crate::config::Provider;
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
    /// Finished. The whole reply in the service's usual (not streamed) shape, so it reads as a
    /// normal answer: its sources, and the usage to record.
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
                _ => stall,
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

/// Turns one company's stream events into [`Piece`]s, building the whole reply as it goes.
pub struct Reader {
    provider: Provider,
    started: bool,
    /// Anthropic: the message, its content blocks filled in from the deltas.
    message: Value,
    /// Gemini: the text so far, and the last chunk (it holds the usage and sources).
    text: String,
    last: Value,
    finished: Option<Value>,
}

impl Reader {
    pub fn new(provider: Provider) -> Self {
        Reader { provider, started: false, message: json!({ "content": [] }), text: String::new(), last: Value::Null, finished: None }
    }

    /// The finished reply, once the stream said it's done.
    pub fn finished(&self) -> Option<&Value> {
        self.finished.as_ref()
    }

    /// One event.
    pub fn feed(&mut self, event: &str, data: &str, out: &mut Vec<Piece>) {
        let Ok(v) = serde_json::from_str::<Value>(data) else {
            if data.trim() != "[DONE]" {
                out.push(Piece::Failed(anyhow!("the stream sent something unreadable")));
            }
            return;
        };
        let kind = v["type"].as_str().unwrap_or(event).to_string();
        if !self.started {
            self.started = true;
            out.push(Piece::Alive);
        }
        match self.provider {
            Provider::Anthropic => match kind.as_str() {
                "message_start" => {
                    self.message = v["message"].clone();
                    if !self.message["content"].is_array() {
                        self.message["content"] = json!([]);
                    }
                }
                "content_block_start" => {
                    if let Some(c) = self.message["content"].as_array_mut() {
                        c.push(v["content_block"].clone());
                    }
                }
                "content_block_delta" => {
                    let i = v["index"].as_u64().unwrap_or(0) as usize;
                    let d = &v["delta"];
                    let block = &mut self.message["content"][i];
                    match d["type"].as_str() {
                        Some("text_delta") => {
                            let t = d["text"].as_str().unwrap_or_default();
                            let now = format!("{}{t}", block["text"].as_str().unwrap_or_default());
                            block["text"] = now.into();
                            if !t.is_empty() {
                                out.push(Piece::Text(t.to_string()));
                            }
                        }
                        Some("citations_delta") => {
                            if !block["citations"].is_array() {
                                block["citations"] = json!([]);
                            }
                            if let Some(c) = block["citations"].as_array_mut() {
                                c.push(d["citation"].clone());
                            }
                        }
                        _ => {}
                    }
                }
                "message_delta" => {
                    if let Some(r) = v["delta"]["stop_reason"].as_str() {
                        self.message["stop_reason"] = r.into();
                    }
                    if let Some(u) = v["usage"].as_object() {
                        for (k, n) in u {
                            self.message["usage"][k] = n.clone();
                        }
                    }
                }
                "message_stop" => self.finished = Some(self.message.clone()),
                "error" => out.push(Piece::Failed(anyhow!("the AI service stopped: {}", v["error"]["message"].as_str().unwrap_or("an error")))),
                _ => {}
            },
            Provider::OpenAI => match kind.as_str() {
                "response.output_text.delta" => {
                    if let Some(t) = v["delta"].as_str().filter(|t| !t.is_empty()) {
                        out.push(Piece::Text(t.to_string()));
                    }
                }
                "response.completed" | "response.incomplete" => self.finished = Some(v["response"].clone()),
                "response.failed" => out.push(Piece::Failed(anyhow!(
                    "the AI service stopped: {}",
                    v["response"]["error"]["message"].as_str().unwrap_or("an error")
                ))),
                "error" => out.push(Piece::Failed(anyhow!("the AI service stopped: {}", v["message"].as_str().unwrap_or("an error")))),
                _ => {}
            },
            Provider::OpenRouter | Provider::Local | Provider::Projord => {
                // Chat Completions: each chunk's choices carry a piece of the reply in `delta`; the
                // usage comes in a last chunk of its own, after the one with finish_reason.
                if v.get("error").is_some() {
                    out.push(Piece::Failed(anyhow!("the AI service stopped: {}", v["error"]["message"].as_str().unwrap_or("an error"))));
                    return;
                }
                let choice = &v["choices"][0];
                if let Some(t) = choice["delta"]["content"].as_str().filter(|t| !t.is_empty()) {
                    self.text.push_str(t);
                    out.push(Piece::Text(t.to_string()));
                }
                if v.get("usage").is_some_and(|u| !u.is_null()) {
                    self.last["usage"] = v["usage"].clone();
                }
                if choice["finish_reason"].is_string() || self.finished.is_some() {
                    let reason = if choice["finish_reason"].is_string() { choice["finish_reason"].clone() } else { self.last["finish_reason"].clone() };
                    self.last["finish_reason"] = reason.clone();
                    self.finished = Some(json!({
                        "choices": [{ "message": { "role": "assistant", "content": self.text }, "finish_reason": reason }],
                        "usage": self.last["usage"],
                    }));
                }
            }
            Provider::Gemini => {
                // Gemini: each event is a piece of the reply in the usual shape.
                if v.get("error").is_some() {
                    out.push(Piece::Failed(anyhow!("the AI service stopped: {}", v["error"]["message"].as_str().unwrap_or("an error"))));
                    return;
                }
                let cand = &v["candidates"][0];
                for p in cand["content"]["parts"].as_array().into_iter().flatten() {
                    if p["thought"].as_bool() == Some(true) {
                        continue;
                    }
                    if let Some(t) = p["text"].as_str().filter(|t| !t.is_empty()) {
                        self.text.push_str(t);
                        out.push(Piece::Text(t.to_string()));
                    }
                }
                if cand.get("groundingMetadata").is_some() || self.last.is_null() {
                    self.last["groundingMetadata"] = cand["groundingMetadata"].clone();
                }
                if v.get("usageMetadata").is_some() {
                    self.last["usageMetadata"] = v["usageMetadata"].clone();
                }
                if let Some(m) = v["modelVersion"].as_str() {
                    self.last["modelVersion"] = m.into();
                }
                if cand.get("finishReason").is_some() {
                    self.finished = Some(json!({
                        "candidates": [{
                            "content": { "parts": [{ "text": self.text }] },
                            "groundingMetadata": self.last["groundingMetadata"],
                            "finishReason": cand["finishReason"],
                        }],
                        "usageMetadata": self.last["usageMetadata"],
                        "modelVersion": self.last["modelVersion"],
                    }));
                }
            }
        }
    }
}

/// The streaming form of a request: `stream: true`, or Gemini's streaming address.
pub fn streaming(provider: Provider, url: &str, body: &mut Value) -> String {
    match provider {
        Provider::Gemini => url.replace(":generateContent", ":streamGenerateContent?alt=sse"),
        _ => {
            body["stream"] = true.into();
            url.to_string()
        }
    }
}

/// Starts one streamed request on its own thread. Claude's search can pause a long turn
/// (`pause_turn`): the turn is handed back so it carries on, into the same stream.
pub fn start(provider: Provider, url: String, headers: Vec<(String, String)>, body: Value) -> Attempt {
    let (tx, rx) = crossbeam_channel::unbounded();
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let _ = std::thread::Builder::new().name("ai stream".into()).spawn(move || {
        if let Err(e) = stream_into(provider, &url, &headers, body, &tx, &stop) {
            let _ = tx.send(Piece::Failed(e));
        }
    });
    Attempt { rx, cancel }
}

fn stream_into(provider: Provider, url: &str, headers: &[(String, String)], mut body: Value, tx: &Sender<Piece>, stop: &AtomicBool) -> Result<()> {
    crate::agreement::require()?;
    crate::local_trust::require(url)?;
    for _ in 0..4 {
        let mut req = crate::llm::agent().post(url);
        for (k, v) in headers {
            req = req.header(k.as_str(), v.as_str());
        }
        let mut resp = req.send_json(&body).map_err(|e| {
            crate::orb::online(false);
            anyhow!("network error: {e}")
        })?;
        crate::orb::online(true);
        let status = resp.status().as_u16();
        let relay = crate::projord::is_relay(url);
        {
            let header = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
            if relay {
                crate::projord::read_headers(header("x-projord-usage-left").as_deref(), header("x-projord-usage-resets").as_deref());
            } else {
                // The user's own key: a service's rate-limit count shows on the ring (part P).
                crate::orb::read_rate_limits(&header);
            }
        }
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
        let mut reader = Reader::new(provider);
        let mut gone = false;
        let r = std::io::BufReader::new(resp.into_body().into_reader());
        read_sse(r, |event, data| {
            if stop.load(Ordering::Relaxed) {
                gone = true;
                return false;
            }
            let mut out = Vec::new();
            reader.feed(event, data, &mut out);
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
        let Some(done) = reader.finished().cloned() else {
            anyhow::bail!("the stream ended before the answer finished");
        };
        if provider == Provider::Anthropic && done["stop_reason"] == "pause_turn" {
            if let Some(m) = body["messages"].as_array_mut() {
                m.push(json!({ "role": "assistant", "content": done["content"] }));
            }
            continue;
        }
        crate::usage::record(&done);
        let _ = tx.send(Piece::Done(done));
        return Ok(());
    }
    anyhow::bail!("the search paused too many times")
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

    fn feed_all(provider: Provider, sse: &str) -> (String, Option<Value>, bool) {
        let mut r = Reader::new(provider);
        let mut text = String::new();
        let mut failed = false;
        read_sse(std::io::Cursor::new(sse.to_string()), |e, d| {
            let mut out = Vec::new();
            r.feed(e, d, &mut out);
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

    #[test]
    fn reads_each_companys_stream() {
        let anthropic = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-sonnet-5-5\",\"content\":[],\"usage\":{\"input_tokens\":10}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello \"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"citations_delta\",\"citation\":{\"url\":\"https://www.reuters.com/x\",\"title\":\"R\"}}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"there.\"}}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":3}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let (text, done, failed) = feed_all(Provider::Anthropic, anthropic);
        let done = done.unwrap();
        assert_eq!((text.as_str(), failed), ("Hello there.", false));
        assert_eq!(crate::llm::anthropic_text(&done), "Hello there.");
        assert_eq!(done["usage"]["output_tokens"], 3);
        assert_eq!(done["content"][0]["citations"][0]["url"], "https://www.reuters.com/x");

        let openai = "event: response.created\ndata: {\"type\":\"response.created\"}\n\n\
event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"Hi\"}\n\n\
event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi\"}]}],\"usage\":{\"input_tokens\":1}}}\n\n";
        let (text, done, _) = feed_all(Provider::OpenAI, openai);
        assert_eq!(text, "Hi");
        assert_eq!(crate::llm::openai_text(&done.unwrap()), "Hi");

        let gemini = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"thinking\",\"thought\":true},{\"text\":\"Sun\"}]}}]}\n\n\
data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ny.\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"totalTokenCount\":5}}\n\n";
        let (text, done, _) = feed_all(Provider::Gemini, gemini);
        let done = done.unwrap();
        assert_eq!(text, "Sunny.");
        assert_eq!(crate::llm::gemini_text(&done), "Sunny.");
        assert_eq!(done["usageMetadata"]["totalTokenCount"], 5);

        // Chat Completions (Projord's own model, OpenRouter, a model on this computer): usage in a
        // chunk of its own after the finish, then [DONE].
        let chat = "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Rain \"}}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"later.\"},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":2}}\n\n\
data: [DONE]\n\n";
        for p in [Provider::Projord, Provider::OpenRouter, Provider::Local] {
            let (text, done, failed) = feed_all(p, chat);
            let done = done.unwrap();
            assert_eq!((text.as_str(), failed), ("Rain later.", false));
            assert_eq!(crate::llm::chat_text(&done), "Rain later.");
            assert_eq!(done["usage"]["completion_tokens"], 2);
            assert_eq!(done["choices"][0]["finish_reason"], "stop");
        }
        let (_, done, _) = feed_all(Provider::Projord, "data: {\"choices\":[{\"delta\":{\"content\":\"Rai\"}}]}\n\n");
        assert!(done.is_none(), "cut off before the finish");

        // Cut off: no finish, so it's not done.
        let (_, done, _) = feed_all(Provider::Gemini, "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Sun\"}]}}]}\n\n");
        assert!(done.is_none());
    }
}
