//! Orchestrator: starts the three tiers, routes each utterance, and makes sure only one task
//! drives the mouse and keyboard at a time.

use crate::agent::{self, AgentCtx, Handoff, TriggerSource};
use crate::config::RunSettings;
use crate::eyes::Eyes;
use crate::meter::VoiceMeter;
use crate::overlay::Overlay;
use crate::pointer::Pointer;
use crate::router::{self, Intent};
use crate::ui_state::UiHandle;
use crate::{ears, voice};
use crossbeam_channel::RecvTimeoutError;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TRANSCRIPT_WINDOW: Duration = Duration::from_secs(120);
const TRANSCRIPT_MAX: usize = 12;
/// How long an ignored, possibly unfinished utterance can still be joined to what's said next.
const FRAGMENT_WINDOW: Duration = Duration::from_secs(10);
const MAX_FRAGMENTS: usize = 3;
/// How long after a command a bare "more" / "again" still refers to it.
const FOLLOW_UP_WINDOW: Duration = Duration::from_secs(60);

pub struct Engine {
    _overlay: Overlay,
    pointer: Arc<Pointer>,
    running: Arc<AtomicBool>,
    current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
}

struct Task {
    handle: JoinHandle<()>,
    cancel: Arc<AtomicBool>,
    request: String,
}

impl Engine {
    pub fn start(settings: RunSettings, ui: UiHandle) -> Engine {
        let voice_meter = VoiceMeter::new();
        let pointer = Pointer::show();
        let running = Arc::new(AtomicBool::new(true));
        let current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
        let engine = Engine {
            _overlay: Overlay::show(voice_meter.clone(), ui.captions()),
            pointer: pointer.clone(),
            running: running.clone(),
            current_cancel: current_cancel.clone(),
        };

        std::thread::Builder::new()
            .name("controller".into())
            .spawn(move || controller(settings, ui, running, current_cancel, voice_meter, pointer))
            .expect("spawn controller");
        engine
    }

    pub fn stop(&self) {
        self._overlay.hide();
        self.pointer.hide();
        self.running.store(false, Ordering::Relaxed);
        if let Ok(c) = self.current_cancel.lock() {
            if let Some(flag) = c.as_ref() {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn controller(
    settings: RunSettings,
    ui: UiHandle,
    running: Arc<AtomicBool>,
    current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    voice_meter: Arc<VoiceMeter>,
    pointer: Arc<Pointer>,
) {
    ui.log(format!(
        "Started · {} · router {} ({})",
        settings.agent_model,
        settings.router_model,
        settings.provider.label()
    ));
    crate::llm::set_endpoint(&match settings.provider {
        crate::config::Provider::Anthropic => crate::llm::ANTHROPIC_URL.to_string(),
        crate::config::Provider::OpenAI => crate::llm::OPENAI_URL.to_string(),
        crate::config::Provider::Gemini => crate::llm::gemini_url(&settings.agent_model),
    });
    let echo = Arc::new(voice::Echo::default());
    let eyes = Eyes::spawn(running.clone(), ui.clone());
    let speak = voice::spawn(running.clone(), echo.clone());
    let (utt_tx, utt_rx) = crossbeam_channel::unbounded::<String>();
    ears::spawn(running.clone(), echo.clone(), utt_tx, ui.clone(), voice_meter);

    let mut transcript: VecDeque<(Instant, String)> = VecDeque::new();
    // Recent utterances the router ignored: possibly the start of a request said in pieces.
    let mut fragments: VecDeque<(Instant, String)> = VecDeque::new();
    let last_task: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let mut current: Option<Task> = None;
    // When the last command was given, for short follow-ups like "a little more".
    let mut last_command_at: Option<Instant> = None;

    while running.load(Ordering::Relaxed) {
        let text = match utt_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(t) => t,
            Err(RecvTimeoutError::Timeout) => {
                if current.as_ref().is_some_and(|t| t.handle.is_finished()) {
                    current = None;
                    ui.status("Listening");
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        ui.user(text.clone());

        let busy = current.as_ref().is_some_and(|t| !t.handle.is_finished());
        if !busy {
            current = None;
        }

        // Instant local interrupt: never wait on the network to stop the hands.
        if router::is_stop_phrase(&text) {
            echo.hush();
            if let Some(t) = &current {
                t.cancel.store(true, Ordering::Relaxed);
                ui.log("Stopping the current task.");
                ui.status("Listening");
            }
            push_transcript(&mut transcript, text);
            continue;
        }

        let recent: Vec<String> = transcript.iter().map(|(_, s)| s.clone()).collect();
        fragments.retain(|(at, _)| at.elapsed() < FRAGMENT_WINDOW);
        let unfinished: Vec<String> = fragments.iter().map(|(_, s)| s.clone()).collect();
        let previous = last_task.lock().ok().and_then(|g| g.clone());
        // A plain command ("open Chrome") goes straight to the agent; only ambiguous speech, or
        // speech that may continue earlier pieces, waits for the router's network call.
        let fast = if unfinished.is_empty() {
            router::obvious_command(&text)
        } else {
            None
        };
        // "A little more" / "again" right after a command means: do the last thing again.
        let last_request = current
            .as_ref()
            .map(|t| t.request.clone())
            .or_else(|| previous.as_ref().map(|(r, _)| r.clone()));
        let fast = fast.or_else(|| {
            let recent_cmd = last_command_at.is_some_and(|t| t.elapsed() < FOLLOW_UP_WINDOW);
            match (recent_cmd && router::is_follow_up(&text), &last_request) {
                (true, Some(last)) => Some(format!(
                    "{text} (follow-up: repeat or continue the previous request, \"{last}\", a bit more)"
                )),
                _ => None,
            }
        });
        let intent = match fast {
            Some(cmd) => Ok(Intent::Command(cmd)),
            None => router::classify(
                &settings,
                &recent,
                &unfinished,
                &text,
                current.as_ref().map(|t| t.request.as_str()),
                previous.as_ref(),
            ),
        };
        push_transcript(&mut transcript, text.clone());

        let intent = match intent {
            Ok(i) => i,
            Err(e) => {
                ui.error(format!("Router error: {e:#}"));
                continue;
            }
        };

        match intent {
            Intent::Ignore => {
                ui.log(format!("Not for me (yet): \"{text}\""));
                fragments.push_back((Instant::now(), text.clone()));
                while fragments.len() > MAX_FRAGMENTS {
                    fragments.pop_front();
                }
            }
            Intent::Stop => {
                if let Some(t) = &current {
                    t.cancel.store(true, Ordering::Relaxed);
                    ui.log("Stopping the task.");
                }
            }
            Intent::Command(mut request) => {
                fragments.clear();
                last_command_at = Some(Instant::now());
                // You talked over Panoram with a new request: stop speaking and get to it.
                echo.hush();
                // A new command while busy is a correction or a change of plan: stop the old task.
                if let Some(old) = current.take() {
                    if !old.handle.is_finished() {
                        old.cancel.store(true, Ordering::Relaxed);
                        request = format!(
                            "{request}\n(This interrupts the task you were doing: \"{}\". Check the screen for where it was left.)",
                            old.request
                        );
                        // Wait briefly for the old task to let go of the mouse and keyboard.
                        let deadline = Instant::now() + Duration::from_secs(3);
                        while !old.handle.is_finished() && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
                ui.log(format!("On it: {request}"));

                let cancel = Arc::new(AtomicBool::new(false));
                if let Ok(mut c) = current_cancel.lock() {
                    *c = Some(cancel.clone());
                }
                let ctx = AgentCtx {
                    settings: settings.clone(),
                    eyes: eyes.clone(),
                    cancel: cancel.clone(),
                    ui: ui.clone(),
                    speak: speak.clone(),
                    pointer: pointer.clone(),
                };
                let handoff = Handoff {
                    source: TriggerSource::AudioCommand,
                    request: request.clone(),
                    transcript: transcript.iter().map(|(_, s)| s.clone()).collect(),
                    previous_task: previous,
                };
                let last = last_task.clone();
                let ui2 = ui.clone();
                let req2 = request.clone();
                let handle = std::thread::Builder::new()
                    .name("task".into())
                    .spawn(move || {
                        let summary = agent::run_task(&ctx, handoff);
                        if let Ok(mut l) = last.lock() {
                            *l = Some((req2, summary));
                        }
                        if !ctx.cancel.load(Ordering::Relaxed) {
                            ui2.status("Listening");
                        }
                    })
                    .expect("spawn task");
                current = Some(Task {
                    handle,
                    cancel,
                    request,
                });
            }
        }
    }

    if let Some(t) = current {
        t.cancel.store(true, Ordering::Relaxed);
    }
    ui.log("Stopped.");
    ui.status("Idle");
}

fn push_transcript(t: &mut VecDeque<(Instant, String)>, text: String) {
    t.push_back((Instant::now(), text));
    while t.len() > TRANSCRIPT_MAX
        || t.front().is_some_and(|(at, _)| at.elapsed() > TRANSCRIPT_WINDOW)
    {
        t.pop_front();
    }
}
