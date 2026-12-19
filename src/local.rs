//! Models on this computer: finding a local server that speaks the OpenAI format (Ollama,
//! LM Studio, llama.cpp's server), so choosing "On this computer" needs no typing.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The usual addresses, in the order they're tried: (name, OpenAI-compatible address).
const KNOWN: &[(&str, &str)] = &[
    ("Ollama", "http://localhost:11434/v1"),
    ("LM Studio", "http://localhost:1234/v1"),
    ("llama.cpp", "http://localhost:8080/v1"),
];

/// While nothing is found, look again this often: someone may be starting Ollama right now.
const RETRY: Duration = Duration::from_secs(4);

#[derive(Clone, PartialEq, Debug)]
pub enum Found {
    Looking,
    /// A server answered: its name and address.
    Server(&'static str, &'static str),
    Nothing,
}

/// Looks in the background when asked, and again every few seconds while nothing answers.
#[derive(Clone, Default)]
pub struct Finder {
    state: Arc<Mutex<Option<(Found, Instant)>>>,
}

impl Finder {
    pub fn get(&self, ctx: &eframe::egui::Context) -> Found {
        let Ok(mut s) = self.state.lock() else { return Found::Nothing };
        match s.as_ref() {
            Some((Found::Nothing, at)) if at.elapsed() >= RETRY => {}
            Some((f @ Found::Nothing, at)) => {
                ctx.request_repaint_after(RETRY.saturating_sub(at.elapsed()));
                return f.clone();
            }
            Some((f, _)) => return f.clone(),
            None => {}
        }
        // Keep showing "nothing" while looking again, so the window doesn't flicker.
        let shown = s.as_ref().map(|(f, _)| f.clone()).unwrap_or(Found::Looking);
        *s = Some((Found::Looking, Instant::now()));
        let (me, ctx) = (self.clone(), ctx.clone());
        std::thread::spawn(move || {
            let found = find().map(|(n, u)| Found::Server(n, u)).unwrap_or(Found::Nothing);
            if let Ok(mut s) = me.state.lock() {
                *s = Some((found, Instant::now()));
            }
            ctx.request_repaint();
        });
        shown
    }
}

/// The first known server that lists its models.
pub fn find() -> Option<(&'static str, &'static str)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_millis(800)))
        .http_status_as_error(false)
        .build()
        .into();
    KNOWN.iter().copied().find(|(_, url)| {
        agent
            .get(&format!("{url}/models"))
            .call()
            .is_ok_and(|r| r.status().is_success())
    })
}
