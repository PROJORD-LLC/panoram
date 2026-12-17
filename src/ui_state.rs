//! Thread-safe handle the worker threads use to report status and log lines to the window.

use std::sync::{Arc, Mutex};

/// Kept for the chat window; most entries are steps, so this is a long session's worth of messages.
const MAX_LOG_LINES: usize = 2000;

#[derive(Clone)]
pub struct UiHandle {
    inner: Arc<Mutex<UiData>>,
    captions: Arc<Captions>,
    ctx: eframe::egui::Context,
}

/// Who a log entry is from, which decides how the window draws it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// What the user said (a chat bubble on the right).
    User,
    /// What Panoram said back (a chat bubble on the left).
    Assistant,
    /// Something happening behind the scenes (a small centered line).
    Event,
    /// Something that went wrong (a small centered line in red).
    Error,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: Kind,
    pub text: String,
    pub at: chrono::DateTime<chrono::Local>,
}

#[derive(Default, Clone)]
pub struct UiData {
    pub status: String,
    pub log: Vec<Entry>,
}

impl UiHandle {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        Self {
            inner: Arc::new(Mutex::new(UiData {
                status: "Idle".into(),
                log: Vec::new(),
            })),
            captions: Arc::new(Captions {
                ctx: Mutex::new(Some(ctx.clone())),
                ..Default::default()
            }),
            ctx,
        }
    }

    /// Shows a message under the bubble (a reply, a question, a preview). Messages stack and each
    /// stays up long enough to read, instead of being replaced by the next status line.
    pub fn message(&self, text: impl Into<String>) {
        self.captions.set_message(text.into());
        self.ctx.request_repaint();
    }

    /// Shows a status line under the voice bubble (the newest replaces the last).
    pub fn caption(&self, text: impl Into<String>) {
        self.captions.set(text.into());
        // macOS/Linux show it in the main window, which must redraw to pick it up.
        self.ctx.request_repaint();
    }

    /// The caption slot the on-screen bubble reads.
    pub fn captions(&self) -> Arc<Captions> {
        self.captions.clone()
    }

    /// Panoram heard something and is working out what to do (transcribing, routing, or waiting
    /// on the AI): says so under the bubble and in the window.
    pub fn thinking(&self) {
        self.caption("Thinking…");
        self.status("Thinking…");
    }

    /// Hides the caption under the bubble (e.g. when what was heard wasn't meant for Panoram).
    pub fn clear_caption(&self) {
        self.caption(String::new());
    }

    /// Marks Panoram as busy until the returned guard is dropped. While anything is busy, the
    /// bubble stays up and the caption doesn't fade.
    pub fn busy(&self) -> Busy {
        self.captions.busy.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.ctx.request_repaint();
        Busy(self.captions.clone())
    }

    /// The newest error since the last clear, if any.
    pub fn last_error(&self) -> Option<String> {
        let d = self.inner.lock().ok()?;
        d.log.iter().rev().find(|e| e.kind == Kind::Error).map(|e| e.text.clone())
    }

    /// A behind-the-scenes event.
    pub fn log(&self, line: impl Into<String>) {
        self.push(Kind::Event, line.into());
    }

    /// Something that went wrong.
    pub fn error(&self, line: impl Into<String>) {
        self.push(Kind::Error, line.into());
    }

    /// Detail for the log file only (timings, which window is in front, full typed text), kept out
    /// of the window so it stays readable.
    pub fn trace(&self, line: impl AsRef<str>) {
        crate::logs::append("trace", line.as_ref());
    }

    /// What the user said.
    pub fn user(&self, text: impl Into<String>) {
        self.push(Kind::User, text.into());
    }

    /// What Panoram said back.
    pub fn assistant(&self, text: impl Into<String>) {
        self.push(Kind::Assistant, text.into());
    }

    fn push(&self, kind: Kind, text: String) {
        append_log_file(kind, &text);
        if let Ok(mut d) = self.inner.lock() {
            d.log.push(Entry {
                kind,
                text,
                at: chrono::Local::now(),
            });
            let n = d.log.len();
            if n > MAX_LOG_LINES {
                d.log.drain(0..n - MAX_LOG_LINES);
            }
        }
        self.ctx.request_repaint();
    }

    pub fn status(&self, s: impl Into<String>) {
        if let Ok(mut d) = self.inner.lock() {
            d.status = s.into();
        }
        self.ctx.request_repaint();
    }

    pub fn snapshot(&self) -> UiData {
        self.inner.lock().map(|d| d.clone()).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut d) = self.inner.lock() {
            d.log.clear();
        }
        // Each session starts a new log file (older ones are kept: see logs.rs).
        crate::logs::new_session();
    }
}

/// The latest on-screen caption, numbered so the reader can tell a new one from a repeat.
#[derive(Default)]
pub struct Captions {
    /// (id, text, is a message rather than a status line).
    latest: Mutex<(u64, String, bool)>,
    /// How many things are in progress (see [`UiHandle::busy`]).
    busy: std::sync::atomic::AtomicUsize,
    /// To wake the main window when a caption is clicked.
    ctx: Mutex<Option<eframe::egui::Context>>,
}

/// Holds Panoram "busy" while alive.
pub struct Busy(Arc<Captions>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.busy.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Captions {
    /// Whether Panoram is transcribing, deciding, or carrying out a request right now.
    pub fn is_busy(&self) -> bool {
        self.busy.load(std::sync::atomic::Ordering::SeqCst) > 0
    }

    /// A status line: what Panoram is doing now. The next one replaces it.
    pub fn set(&self, text: String) {
        self.put(text, false);
    }

    /// A message to read (a reply, a question, a preview): stacks under the bubble and stays
    /// up for its reading time.
    pub fn set_message(&self, text: String) {
        self.put(text, true);
    }

    fn put(&self, text: String, message: bool) {
        if let Ok(mut l) = self.latest.lock() {
            l.0 += 1;
            l.1 = text;
            l.2 = message;
        }
    }

    /// The latest caption's id and text (the main window shows it on macOS and Linux).
    #[cfg_attr(windows, allow(dead_code))]
    pub fn get(&self) -> (u64, String) {
        self.latest.lock().map(|l| (l.0, l.1.clone())).unwrap_or_default()
    }

    pub fn get_full(&self) -> (u64, String, bool) {
        self.latest.lock().map(|l| l.clone()).unwrap_or_default()
    }

    /// A caption was clicked: open the chat in the main window.
    pub fn open_chat(&self) {
        crate::chat::open();
        if let Some(ctx) = self.ctx.lock().ok().and_then(|c| c.clone()) {
            ctx.request_repaint();
        }
    }
}

fn append_log_file(kind: Kind, text: &str) {
    let tag = match kind {
        Kind::User => "heard",
        Kind::Assistant => "said",
        Kind::Event => "event",
        Kind::Error => "ERROR",
    };
    crate::logs::append(tag, text);
}
