//! Thread-safe handle the worker threads use to report status and log lines to the window.

use std::sync::{Arc, Mutex};

const MAX_LOG_LINES: usize = 400;

#[derive(Clone)]
pub struct UiHandle {
    inner: Arc<Mutex<UiData>>,
    ctx: eframe::egui::Context,
}

#[derive(Default, Clone)]
pub struct UiData {
    pub status: String,
    pub log: Vec<String>,
}

impl UiHandle {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        Self {
            inner: Arc::new(Mutex::new(UiData {
                status: "Idle".into(),
                log: Vec::new(),
            })),
            ctx,
        }
    }

    pub fn log(&self, line: impl Into<String>) {
        let line = line.into();
        let stamp = now_hms();
        if let Ok(mut d) = self.inner.lock() {
            d.log.push(format!("{stamp}  {line}"));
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
    }
}

/// Time since the app launched, as HH:MM:SS.
fn now_hms() -> String {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    let s = START.get_or_init(Instant::now).elapsed().as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}
