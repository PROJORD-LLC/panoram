//! Orchestrator: starts the three tiers, routes each utterance, and makes sure only one task
//! drives the mouse and keyboard at a time.

use crate::agent::{self, AgentCtx, Handoff, TriggerSource};
use crate::config::RunSettings;
use crate::eyes::Eyes;
use crate::meter::VoiceMeter;
use crate::overlay::Overlay;
use crate::pointer::Pointer;
use crate::router::{self, Intent};
use crate::ui_state::{Tone, UiHandle};
use crate::{ears, telemetry, voice};
use crossbeam_channel::RecvTimeoutError;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long an ignored, possibly unfinished utterance can still be joined to what's said next.
/// Set when one of Pano's questions (renaming, agreeing again) heard a turn-off phrase: Panoram
/// goes to sleep, as it does from the conversation ([`Engine::went_to_sleep`]). Cleared at each start.
static SLEEP_ASKED: AtomicBool = AtomicBool::new(false);

const FRAGMENT_WINDOW: Duration = Duration::from_secs(10);
const MAX_FRAGMENTS: usize = 3;
/// How long after a command a bare "more" / "again" still refers to it.
const FOLLOW_UP_WINDOW: Duration = Duration::from_secs(60);
/// How often a name taken from the Projord account is checked for a change there.
const PROFILE_SYNC: Duration = Duration::from_secs(180);

/// The training question is first asked by itself only once this many tasks went well this
/// launch: after Pano has done something real for the person, not straight after setup.
const TRAINING_AFTER_TASKS: u32 = 2;
/// Tasks this launch that finished ("done" or "repeated") having done something on the computer.
/// Kept across sleep and wake (each wake starts a new engine).
static TASKS_DONE: AtomicU32 = AtomicU32::new(0);
/// When the last of those finished: the question waits a moment after it.
static LAST_DONE: Mutex<Option<Instant>> = Mutex::new(None);
/// The training question was asked by itself this launch. Unanswered, it's asked again on a later
/// launch; answered, never by itself again (profile.rs training_asked).
static OFFERED: AtomicBool = AtomicBool::new(false);
/// Said just before the training question when it follows a task that went well.
const TRAINING_LEAD_IN: &str = "Glad that worked.";
/// Said once when Projord can't take the answer to the training question right now.
const CANT_REACH_TRAINING: &str = "I can't reach Projord right now, so training hasn't started. I'll ask you again another time.";

/// Whether it's a good moment to ask about training by itself: enough tasks went well, the last
/// finished a few seconds ago, and it hasn't been asked yet this launch.
fn training_moment() -> bool {
    !OFFERED.load(Ordering::Relaxed)
        && TASKS_DONE.load(Ordering::Relaxed) >= TRAINING_AFTER_TASKS
        && LAST_DONE.lock().ok().and_then(|l| *l).is_some_and(|t| t.elapsed() > Duration::from_secs(3))
}

pub struct Engine {
    _overlay: Arc<Overlay>,
    meter: Arc<VoiceMeter>,
    /// Handing the bar to the next engine: stopping doesn't hide it.
    handing_over: AtomicBool,
    pointer: Arc<Pointer>,
    running: Arc<AtomicBool>,
    current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    /// Why it turned itself off: "Escape pressed", or the words that turned it off.
    off_reason: Arc<Mutex<String>>,
    /// It stopped because "go to sleep" was said (part K, sleep.rs), not to turn off.
    asleep: Arc<AtomicBool>,
}

struct Task {
    handle: JoinHandle<()>,
    cancel: Arc<AtomicBool>,
    /// Set when a newer command replaced this task (rather than the user saying "stop").
    interrupted: Arc<AtomicBool>,
    request: String,
}

impl Engine {
    /// Starts, taking over the bar from the agreement mode if given (so it doesn't close and
    /// reopen), and says `greeting` first if given.
    pub fn start_with(
        settings: RunSettings,
        ui: UiHandle,
        bar: Option<(Arc<Overlay>, Arc<VoiceMeter>)>,
        greeting: Option<String>,
    ) -> Engine {
        Self::start_woken(settings, ui, bar, greeting, None)
    }

    /// Like [`Engine::start_with`], with `first` (what was asked with Pano's name while asleep)
    /// handled as soon as it starts.
    pub fn start_woken(
        settings: RunSettings,
        ui: UiHandle,
        bar: Option<(Arc<Overlay>, Arc<VoiceMeter>)>,
        greeting: Option<String>,
        first: Option<ears::Heard>,
    ) -> Engine {
        SLEEP_ASKED.store(false, Ordering::Relaxed);
        let (overlay, voice_meter) = match bar {
            Some(b) => b,
            None => {
                let m = VoiceMeter::new();
                (Arc::new(Overlay::show(m.clone(), ui.captions())), m)
            }
        };
        let pointer = Pointer::show();
        let running = Arc::new(AtomicBool::new(true));
        let current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::new(Mutex::new(None));
        let engine = Engine {
            meter: voice_meter.clone(),
            handing_over: AtomicBool::new(false),
            _overlay: overlay.clone(),
            pointer: pointer.clone(),
            running: running.clone(),
            current_cancel: current_cancel.clone(),
            off_reason: Arc::new(Mutex::new("turned off".into())),
            asleep: Arc::new(AtomicBool::new(false)),
        };
        let off_reason = engine.off_reason.clone();
        let asleep = engine.asleep.clone();

        // Escape, pressed anywhere while Pano is acting, stops what it's doing mid-action, as
        // "stop" does (hotkey.rs); Panoram stays on.
        {
            let (cancel, ui) = (current_cancel.clone(), ui.clone());
            crate::hotkey::watch_escape(running.clone(), move || {
                if let Ok(c) = cancel.lock() {
                    if let Some(flag) = c.as_ref() {
                        if !flag.swap(true, Ordering::Relaxed) {
                            crate::chime::play(crate::chime::Sound::Stopped);
                        }
                    }
                }
                ui.log("Escape pressed: stopping the task.");
                // The metronome stops with it, as with "stop".
                crate::connectors::metronome::stop();
            });
        }

        std::thread::Builder::new()
            .name("controller".into())
            .spawn(move || controller(settings, ui, running, current_cancel, voice_meter, pointer, off_reason, greeting, first, asleep))
            .expect("spawn controller");
        engine
    }

    /// Stops this engine but keeps its bar up, for the next engine to take over.
    pub fn hand_over(self) -> (Arc<Overlay>, Arc<VoiceMeter>) {
        self.handing_over.store(true, Ordering::Relaxed);
        (self._overlay.clone(), self.meter.clone())
    }

    /// Before the terms are agreed: only the bar and the microphone, listening for a clear
    /// "I agree" (agreement.rs). Nothing else runs: no screen, no AI, no mouse or keyboard. Stops
    /// itself once Projord confirms.
    pub fn start_agreement(install_id: String, ui: UiHandle, connected: bool) -> Engine {
        SLEEP_ASKED.store(false, Ordering::Relaxed);
        let voice_meter = VoiceMeter::new();
        let pointer = Pointer::hidden();
        let running = Arc::new(AtomicBool::new(true));
        let overlay = Arc::new(Overlay::show(voice_meter.clone(), ui.captions()));
        let engine = Engine {
            meter: voice_meter.clone(),
            handing_over: AtomicBool::new(false),
            _overlay: overlay,
            pointer,
            running: running.clone(),
            current_cancel: Arc::new(Mutex::new(None)),
            off_reason: Arc::new(Mutex::new(String::new())),
            asleep: Arc::new(AtomicBool::new(false)),
        };
        std::thread::Builder::new()
            .name("agreement".into())
            .spawn(move || {
                agree_by_voice(&install_id, &ui, &running, voice_meter, connected);
                // Wakes the window, which takes over from here (main.rs).
                ui.status("Ready");
            })
            .expect("spawn agreement");
        engine
    }

    /// False once stopped, including by the Escape key or by voice.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Whether it stopped to go to sleep: asked by voice to sleep, turn off, shut down or stop
    /// listening, in the conversation or in one of its questions. Only the tray icon turns
    /// Panoram fully off.
    pub fn went_to_sleep(&self) -> bool {
        self.asleep.load(Ordering::Relaxed) || SLEEP_ASKED.load(Ordering::Relaxed)
    }

    /// Why it turned itself off, once `is_running` is false.
    pub fn off_reason(&self) -> String {
        self.off_reason.lock().map(|r| r.clone()).unwrap_or_default()
    }

    pub fn stop(&self) {
        if !self.handing_over.load(Ordering::Relaxed) {
            self._overlay.hide();
        }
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

/// At the first setup, on a computer set to one of Pano's other languages: Pano asks, in that
/// language and its voice, whether to carry on in it. Heard by the English speech model (the
/// other language's is downloaded only once it's picked), so a yes is taken in English, as the
/// English model writes the language's own yes ("sí" comes out "See"), or as the language's name.
/// Anything else, or nothing for 20 seconds, stays in English; the language can be changed
/// anytime by asking.
fn offer_language(l: &'static crate::lang::Language, ui: &UiHandle, running: &Arc<AtomicBool>, echo: &Arc<voice::Echo>, speak: &voice::Speak, voice_meter: Arc<VoiceMeter>) {
    crate::profile::set_language_offered();
    if crate::voices::ensure_pack(l.code, &|s| ui.caption(s)).is_err() {
        return;
    }
    let ask = crate::lang::tr_in(l, &format!("I can speak {} too. Shall we carry on in {}?", l.own_name, l.own_name));
    ui.message(ask.clone());
    let _ = speak.send(voice::in_voices(&[(l.voices[0], ask)]));
    let listening = Arc::new(AtomicBool::new(true));
    let (tx, rx) = crossbeam_channel::unbounded::<ears::Heard>();
    ears::spawn(listening.clone(), echo.clone(), tx, ui.clone(), voice_meter);
    let started = Instant::now();
    let mut yes = false;
    while running.load(Ordering::Relaxed) && started.elapsed() < Duration::from_secs(20) {
        let Ok(heard) = rx.recv_timeout(Duration::from_millis(200)) else { continue };
        if heard.doubtful || heard.over_pano {
            continue;
        }
        ui.user(heard.text.clone());
        yes = crate::lang::is_offer_yes(l, &heard.text);
        break;
    }
    listening.store(false, Ordering::Relaxed);
    if yes {
        crate::lang::set(l.code);
        crate::settings::save_language(l.code);
        let line = crate::lang::tr_in(l, &format!("Okay, I'll speak {} from now on.", l.own_name));
        ui.message(line.clone());
        let _ = speak.send(format!("{}{}", voice::ALWAYS, line));
    } else {
        ui.message("Okay, English it is. You can ask me to speak another language anytime.");
        let _ = speak.send(format!("{}{}", voice::ALWAYS, "Okay, English it is. You can ask me to speak another language anytime."));
    }
    // The answer's ears stop before the next ones start.
    std::thread::sleep(Duration::from_millis(400));
}

/// Said before the terms in another language (translated when shown and said, lang/mod.rs).
const TERMS_IN_ENGLISH: &str = "The terms come next, in English: that's the version that counts. When you're ready, agree by saying \u{201c}I agree\u{201d} in English.";

/// Shows and reads the terms notice and waits for a clear "I agree": the record is kept here
/// (agreement::agree_here) and sent to Projord; if it can't be confirmed yet, setup carries on and
/// it's sent in the background. A clear "I don't agree" closes Panoram, with nothing more said. Asking to hear it again repeats the terms (without the hello).
fn agree_by_voice(install_id: &str, ui: &UiHandle, running: &Arc<AtomicBool>, voice_meter: Arc<VoiceMeter>, connected: bool) {
    use crate::agreement::{self, Outcome};
    // Setup stays in the default language: its small model knows set phrases only.
    crate::lang::follow(false);
    // Not over the start's intro sound.
    crate::overlay::wait_for_intro();
    let echo = Arc::new(voice::Echo::default());
    let speak = voice::spawn(running.clone(), echo.clone());
    // The computer's language, offered once before anything else (plan part I).
    if !agreement::accepted() && crate::lang::is_english() && !crate::profile::language_offered() {
        if let Some(l) = crate::lang::computer() {
            offer_language(l, ui, running, &echo, &speak, voice_meter.clone());
        }
    }
    let (tx, rx) = crossbeam_channel::unbounded::<ears::Heard>();
    ears::spawn(running.clone(), echo.clone(), tx, ui.clone(), voice_meter);
    // Expected answers for the speech model; the name and AI steps inside set their own.
    let _hear = crate::whisper::hint_english(agreement::HEAR);
    let say = |text: &str| {
        let _ = speak.send(format!("{}{}", voice::ALWAYS, text.replace('\u{2022}', "")));
    };
    // One line at a time, each up while Pano says it (or for its reading time if nothing is
    // said aloud), ending on the question, which stays. Anything said meanwhile is dropped: the
    // answer only counts once the whole notice has been given. Talking over Pano doesn't stop it
    // here: the notice is read whole, the question included.
    let show_notice = |steps: Vec<String>| {
        let _hold = crate::interrupt::hold();
        // In another language: the terms are agreed to in English (plan part I, until the legal
        // side has agreed each language's own "I agree"), and Pano says so in that language.
        if !crate::lang::is_english() {
            let note = TERMS_IN_ENGLISH;
            ui.message(note);
            say(note);
            std::thread::sleep(Duration::from_millis(1500 + note.split_whitespace().count() as u64 * 300));
        }
        for step in steps {
            if !running.load(Ordering::Relaxed) {
                return;
            }
            let links = if step.contains("Terms of Use") { agreement::LINKS } else { &[] };
            ui.notice(step.clone(), Tone::Normal, links);
            if step == agreement::question() {
                say(&step);
                // Held until the question has been said too (what's said over it never counts).
                let started = Instant::now();
                while running.load(Ordering::Relaxed) && started.elapsed() < Duration::from_millis(1500) && !echo.speaking() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                while running.load(Ordering::Relaxed) && echo.speaking() && started.elapsed() < Duration::from_secs(30) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                break;
            }
            say(&step);
            let words = step.split_whitespace().count() as u64;
            let started = Instant::now();
            let read = Duration::from_millis(1200 + words * 260);
            // Wait for the voice to start (it may be busy with the previous line), then to finish.
            while running.load(Ordering::Relaxed) && started.elapsed() < Duration::from_millis(1500) && !echo.speaking() {
                std::thread::sleep(Duration::from_millis(50));
            }
            while running.load(Ordering::Relaxed) && echo.speaking() && started.elapsed() < read * 3 {
                std::thread::sleep(Duration::from_millis(50));
            }
            while running.load(Ordering::Relaxed) && started.elapsed() < read.min(Duration::from_millis(1500 + words * 120)) {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        while rx.try_recv().is_ok() {}
    };
    ui.log("Waiting for agreement to the terms, by voice.");
    // A quiet "what was that?" can sound like noise to Whisper: here it may still repeat the terms.
    struct Doubtful;
    impl Drop for Doubtful {
        fn drop(&mut self) {
            ears::take_doubtful(false);
        }
    }
    ears::take_doubtful(true);
    let _doubtful = Doubtful;

    // Already agreed, with no AI service yet: straight to connecting one.
    if agreement::accepted() {
        ears::take_doubtful(false);
        if !crate::profile::name_asked() {
            name_by_voice(ui, &rx, &say, running);
        }
        connect_by_voice(ui, &rx, &say, running, None);
        running.store(false, Ordering::Relaxed);
        return;
    }
    // Asked again because Projord didn't confirm an agreement given here earlier: say why.
    match agreement::take_ask_again() {
        Some(why) => {
            let links = if why == Outcome::Outdated { &[][..] } else { agreement::LINKS };
            ui.notice(agreement::waiting_line(&why), Tone::Warning, links);
            say(agreement::waiting_line(&why));
        }
        None => show_notice(agreement::steps()),
    }
    while running.load(Ordering::Relaxed) {
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        // Said over Pano's own voice: it may be Pano saying "I agree" in the notice. Never counts.
        if heard.over_pano {
            ui.log(format!("Heard \"{}\" while Pano was speaking: not taken as an answer.", heard.text));
            ui.clear_caption();
            continue;
        }
        // Whisper wasn't sure this was words: it can only ask for the terms again.
        if heard.doubtful {
            if agreement::wants_notice_again(&heard.text) {
                ui.user(heard.text.clone());
                show_notice(agreement::terms_steps());
            } else {
                ui.log(format!("Ignored a sound that may not have been speech (it came out as \"{}\")", heard.text));
                ui.clear_caption();
            }
            continue;
        }
        if base_command(ui, &heard.text, &say) {
            continue;
        }
        if router::is_turn_off(&heard.text) {
            // Turned off by voice while the terms wait: Pano goes to sleep, as it does anywhere
            // else, and asks again when woken. Stopping outright left the terms up with nothing
            // listening, and no way to agree (Dec 22, 2026).
            SLEEP_ASKED.store(true, Ordering::Relaxed);
            running.store(false, Ordering::Relaxed);
            break;
        }
        // "I don't agree": Panoram closes, with nothing more said.
        if agreement::is_clear_decline(&heard.text) {
            ui.log(format!("Heard a clear no to the terms: \"{}\". Closing Panoram.", heard.text));
            running.store(false, Ordering::Relaxed);
            crate::tray::quit();
            break;
        }
        ui.user(heard.text.clone());
        if agreement::is_clear_agreement(&heard.text) {
            ui.log(format!("Heard a clear agreement: \"{}\"", heard.text));
            let outcome = {
                // Answered: the terms make way for what Pano is doing, beside the busy orb.
                let _busy = ui.working("Confirming with Projord");
                // Kept here (sealed, the recording locked), so Panoram can be used from now on, even
                // offline. Sent at once; if it can't be confirmed yet, it's sent in the background.
                agreement::agree_here(agreement::Record::new(install_id, &heard.text, &heard.audio));
                agreement::send_answer_now()
            };
            ui.log(format!("Agreement sent to Projord: {outcome:?}"));
            let line = match &outcome {
                Some(Outcome::Confirmed(_)) | None => {
                    let line = agreement::confirmed_line();
                    ui.success(line.clone());
                    line
                }
                // Not through yet: kept here, so Panoram can be used, and sent in the background
                // without a word. Only a refusal from Projord is said (it asks again).
                Some(Outcome::Offline | Outcome::ProjordDown | Outcome::NotReady) => {
                    agreement::send_in_background();
                    let line = agreement::agreed_line();
                    ui.success(line.clone());
                    line
                }
                // The window gives this copy a new ID and asks again (main.rs).
                Some(Outcome::KeyChanged) => continue,
                Some(o) => {
                    let links = if *o == Outcome::Outdated { &[][..] } else { agreement::LINKS };
                    ui.notice(agreement::waiting_line(o), Tone::Warning, links);
                    say(agreement::waiting_line(o));
                    continue;
                }
            };
            say(&line);
            // Leave the line up for its reading time, then ask what to call them. Then hand over:
            // Pano starts and asks what to do (main.rs), in the same bar. With no AI service yet,
            // say what's next instead.
            std::thread::sleep(Duration::from_millis(3500));
            ears::take_doubtful(false);
            while rx.try_recv().is_ok() {}
            if !crate::profile::name_asked() {
                name_by_voice(ui, &rx, &say, running);
            }
            if !connected && running.load(Ordering::Relaxed) {
                while rx.try_recv().is_ok() {}
                connect_by_voice(ui, &rx, &say, running, None);
            }
            running.store(false, Ordering::Relaxed);
            return;
        } else {
            // The set phrase, or the small model on this computer: "read it again" or a question.
            // It never decides an agreement: that's the exact phrase above.
            let rules = agreement::wants_notice_again(&heard.text).then_some("repeat");
            match crate::understand::meant(crate::understand::Step::Terms, &heard.text, rules) {
                Some("repeat") => show_notice(agreement::terms_steps()),
                Some("ask") => {
                    ui.notice(agreement::ABOUT_TERMS, Tone::Normal, agreement::LINKS);
                    say(agreement::ABOUT_TERMS);
                }
                // A request: only setup until an AI is connected (setup_ai.rs `may_act`).
                _ if crate::setup_ai::is_request_here(&heard.text) => {
                    if let Some(first) = crate::setup_ai::off_topic_line() {
                        let line = format!("{first} {}", agreement::UNCLEAR);
                        ui.notice(line.clone(), Tone::Normal, agreement::LINKS);
                        say(&line);
                    }
                }
                _ => {
                    crate::orb::unclear();
                    ui.notice(agreement::UNCLEAR, Tone::Warning, agreement::LINKS);
                    say(agreement::UNCLEAR);
                }
            }
        }
    }
}

/// Asked right after the terms: what to call the user (profile.rs). Signed in with a Projord
/// account that has a name, Pano offers that name instead. The name is checked back before it's
/// kept (worded differently each time), and the question can be skipped. Signed in, a name of
/// their own goes on the Projord account too; otherwise it stays on this computer.
fn name_by_voice(ui: &UiHandle, rx: &crossbeam_channel::Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>) {
    use crate::profile::{self, Confirm};
    // Expected answers for the speech model, changed with the name being checked. Cleared before
    // it's set again, so the guard puts back the hint from before this step.
    let mut hear: Option<crate::whisper::HintGuard> = None;
    let mut expect = |checking: bool| {
        hear = None;
        hear = Some(crate::whisper::hint(profile::hear(checking)));
    };
    // The last line stays up while it's said and read, before the next step replaces it.
    let last_line = |line: &str| {
        ui.message(line.to_string());
        say(line);
        let words = line.split_whitespace().count() as u64;
        let until = Instant::now() + Duration::from_millis(1500 + words * 350);
        while running.load(Ordering::Relaxed) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let ask = |text: &str| {
        ui.notice(text.to_string(), Tone::Normal, &[]);
        say(text);
    };
    let from_account = crate::account::signed_in()
        .and_then(|_| crate::account::profile_name().ok().flatten())
        .and_then(|n| profile::first_name(&n));
    // The name being checked, and whether it's the account's.
    let mut checking: Option<(String, bool)> = None;
    match from_account {
        Some(n) => {
            expect(true);
            ask(&format!("Should I call you {n}?"));
            checking = Some((n, true));
        }
        None => {
            expect(false);
            ask(profile::WHAT_NAME);
        }
    }
    // How many times a name was checked back, and unclear answers, so each line is worded anew.
    let (mut checks, mut unclear) = (0usize, 0usize);
    let mut last = Instant::now();
    while running.load(Ordering::Relaxed) {
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => {
                // Two minutes without an answer: go on without a name, and don't ask again.
                if last.elapsed() > Duration::from_secs(120) {
                    profile::skip_name();
                    ui.close_notice();
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if (heard.over_pano && !heard.talked_over) || heard.doubtful {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off(&heard.text) {
            // Turning off by voice ends on the same chime as quitting.
            crate::chime::play(crate::chime::Sound::Quit);
            running.store(false, Ordering::Relaxed);
            return;
        }
        last = Instant::now();
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
        if profile::is_skip(&heard.text) {
            profile::skip_name();
            last_line(profile::SKIPPED);
            return;
        }
        // The phrases here first; only what they miss goes to the setup model on this computer
        // (setup_ai.rs), as one of this step's tools. A request, a question or a control it's
        // sure of comes first, so "open Chrome" isn't taken for a name.
        let missed = match &checking {
            Some((n, _)) => matches!(profile::understood(&heard.text, n), Some(Confirm::Unclear)),
            None => profile::heard_name(&heard.text).is_none(),
        };
        let ai = crate::setup_ai::understand(&crate::setup_ai::Step::Name(checking.as_ref().map(|(n, _)| n.clone())), &heard.text).filter(|m| {
            use crate::setup_ai::Tool;
            missed || (m.sure && matches!(m.tool, Tool::OffTopic | Tool::Answer(_) | Tool::Control(_)))
        });
        // Without the setup model: a request still isn't a name (setup_ai.rs `may_act`).
        if ai.is_none() && crate::setup_ai::is_request_here(&heard.text) {
            let again = match &checking {
                Some((n, _)) => format!("Should I call you {n}?"),
                None => "What should I call you?".to_string(),
            };
            match crate::setup_ai::off_topic_line() {
                Some(first) => ask(&format!("{first} {again}")),
                None => ui.clear_caption(),
            }
            continue;
        }
        // The setup model's answer to the name, when it gave one.
        let (mut picked, mut picked_name): (Option<Confirm>, Option<String>) = (None, None);
        if let Some(m) = ai {
            use crate::setup_ai::Tool;
            match m.tool {
                Tool::Control(phrase) => {
                    if !base_command(ui, &phrase, say) && router::is_turn_off_in_setup(&phrase) {
                        crate::chime::play(crate::chime::Sound::Quit);
                        running.store(false, Ordering::Relaxed);
                        return;
                    }
                    continue;
                }
                Tool::OffTopic if m.say.is_empty() => {
                    ui.clear_caption();
                    continue;
                }
                Tool::Answer(_) | Tool::OffTopic => {
                    let again = match &checking {
                        Some((n, _)) => format!("Should I call you {n}?"),
                        None => "What should I call you?".to_string(),
                    };
                    ask(&format!("{} {again}", m.say));
                    continue;
                }
                Tool::Nothing => {
                    ui.clear_caption();
                    continue;
                }
                Tool::SkipName => {
                    profile::skip_name();
                    last_line(profile::SKIPPED);
                    return;
                }
                Tool::Yes => picked = Some(Confirm::Yes),
                Tool::No => picked = Some(Confirm::No),
                Tool::Name(n) if checking.is_some() => picked = Some(Confirm::Instead(n)),
                Tool::Name(n) => picked_name = Some(n),
                _ => {}
            }
        }
        match checking.clone() {
            Some((n, account)) => match picked.map(Some).unwrap_or_else(|| profile::understood(&heard.text, &n)) {
                None => {
                    profile::skip_name();
                    last_line(profile::SKIPPED);
                    return;
                }
                Some(answer) => match answer {
                    Confirm::Yes if account => {
                        profile::set_name(&n, true);
                        ui.log("Name kept from the Projord account.");
                        last_line(&format!("Nice to meet you, {n}."));
                        return;
                    }
                    // A name of their own: kept here and, signed in, put on the Projord account too.
                    Confirm::Yes => {
                        let _busy = ui.working("Saving your name");
                        let said = profile::change(&n, profile::part_of(&n), true);
                        last_line(&said);
                        return;
                    }
                    Confirm::No => {
                        checking = None;
                        expect(false);
                        ask(if account { "Okay. What should I call you?" } else { "Sorry about that. What should I call you? You can spell it if that's easier." });
                    }
                    Confirm::Instead(m) => {
                        expect(true);
                        checks += 1;
                        ask(&profile::check_back(&m, &heard.text, checks));
                        checking = Some((m, false));
                    }
                    Confirm::Unclear => {
                        unclear += 1;
                        ask(&if unclear % 2 == 1 {
                            format!("Sorry, I missed that. Should I call you {n}?")
                        } else {
                            format!("Sorry, was that a yes or a no for {n}?")
                        });
                    }
                },
            },
            None => match picked_name.or_else(|| profile::heard_name(&heard.text)) {
                Some(n) => {
                    expect(true);
                    ask(&profile::check_back(&n, &heard.text, checks));
                    checks += 1;
                    checking = Some((n, false));
                }
                None => {
                    crate::orb::unclear();
                    ask("Sorry, I didn't catch that. What should I call you? You can spell it if that's easier.")
                }
            },
        }
    }
}

/// "Call me Sam" / "change my last name to Lee": changes the name here and on the Projord
/// account (profile.rs), off this thread since it talks to accounts.projord.com.
fn change_name(ui: &UiHandle, speak: &voice::Speak, name: String, part: crate::profile::Part) {
    let (ui, speak) = (ui.clone(), speak.clone());
    std::thread::spawn(move || {
        let _busy = ui.busy();
        let said = crate::profile::change(&name, part, false);
        ui.message(said.clone());
        let _ = speak.send(said);
    });
}

/// Renaming Pano (name.rs): asks for the name when it wasn't given, checks it back, and keeps
/// it once the person says yes. "Never mind", or a minute without an answer, leaves the name.
fn rename_by_voice(ui: &UiHandle, rx: &crossbeam_channel::Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>, asked: crate::name::Rename) {
    use crate::name::{self, Rename};
    use crate::profile::{check_back, confirm, Confirm};
    let ask = |text: &str| {
        ui.notice(text.to_string(), Tone::Normal, &[]);
        say(text);
    };
    // Said in the new name's own words: these lines carry the name, never "Pano" for it.
    let done = |text: String| {
        ui.success(text.clone());
        say(&text);
    };
    let again = "Sorry, I didn't catch that. What would you like to call me? You can spell it if that's easier.";
    let mut checking: Option<String> = None;
    let mut checks = 0usize;
    match asked {
        Rename::Back => {
            if name::custom().is_none() {
                done("I'm already Pano.".to_string());
            } else {
                name::set(None);
                ui.log("Pano's name: back to Pano.");
                done("Okay, I'm Pano again.".to_string());
            }
            return;
        }
        Rename::To(n) => {
            ask(&check_back(&n, "", checks));
            checks += 1;
            checking = Some(n);
        }
        Rename::Ask => ask(name::WHAT_NAME),
    }
    let mut unclear = 0usize;
    let mut last = Instant::now();
    while running.load(Ordering::Relaxed) {
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => {
                if last.elapsed() > Duration::from_secs(60) {
                    ui.close_notice();
                    return;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if (heard.over_pano && !heard.talked_over) || heard.doubtful {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off(&heard.text) {
            SLEEP_ASKED.store(true, Ordering::Relaxed);
            running.store(false, Ordering::Relaxed);
            return;
        }
        last = Instant::now();
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
        if name::is_cancel(&heard.text) || router::is_stop_phrase(&heard.text) {
            done(format!("Okay, I'll stay {}.", name::get()));
            return;
        }
        match checking.clone() {
            Some(n) => match confirm(&heard.text, &n) {
                Confirm::Yes => {
                    name::set(Some(&n));
                    ui.log("Pano was renamed.");
                    done(format!("Okay, from now on I'm {n}."));
                    return;
                }
                Confirm::No => {
                    checking = None;
                    ask("Sorry about that. What would you like to call me? You can spell it if that's easier.");
                }
                Confirm::Instead(m) => {
                    ask(&check_back(&m, &heard.text, checks));
                    checks += 1;
                    checking = Some(m);
                }
                // A new name said on its own ("Maxine") is a correction too.
                Confirm::Unclear => match name::answer(&heard.text).filter(|m| !m.eq_ignore_ascii_case(&n)) {
                    Some(m) if unclear > 0 => {
                        ask(&check_back(&m, &heard.text, checks));
                        checks += 1;
                        checking = Some(m);
                    }
                    _ => {
                        unclear += 1;
                        crate::orb::unclear();
                        ask(&format!("Sorry, was that a yes or a no for {n}?"));
                    }
                },
            },
            None => match name::answer(&heard.text) {
                Some(n) if n.eq_ignore_ascii_case(name::DEFAULT) => {
                    name::set(None);
                    done("Okay, I'm Pano.".to_string());
                    return;
                }
                Some(n) => {
                    ask(&check_back(&n, &heard.text, checks));
                    checks += 1;
                    checking = Some(n);
                }
                None => {
                    crate::orb::unclear();
                    ask(again);
                }
            },
        }
    }
}

/// How long Pano has waited for an answer to what it just said: counted from when its voice went
/// quiet, and again from zero whenever it speaks (a question read in full, a hint said again).
struct AnswerWait {
    quiet_since: Option<Instant>,
}

impl AnswerWait {
    fn new() -> Self {
        AnswerWait { quiet_since: None }
    }

    /// True once Pano has been quiet for `limit` (checked on each tick of the waiting loop).
    fn over(&mut self, limit: Duration) -> bool {
        if crate::voice::speaking_now() {
            self.quiet_since = None;
            return false;
        }
        self.quiet_since.get_or_insert_with(Instant::now).elapsed() > limit
    }
}

/// The training question (training_voice.rs), asked once by itself or when the user asks to
/// start (`asked`: then said as a notice, not asked as a question): exactly "I agree" starts it,
/// after Projord checks the answer and signs a receipt; any clear no declines. Something else said
/// is handed back, so a command given meanwhile isn't lost. Asked by itself at most once a launch;
/// once answered, never by itself again.
///
/// The answer is listened for until two minutes after Pano's voice has finished the question
/// (not from when it was queued: a question read in full takes half a minute). Whenever listening
/// ends without an answer, the notice comes down with it, so no notice stays up that "I agree" no
/// longer works for (owner, Dec 23, 2026).
///
/// A member whose Training Terms are out of date is asked about the new ones instead: "I agree"
/// carries on (Projord is told, with the receipt), a clear no stops training and deletes what
/// they sent, and "not now" leaves recording off until they agree.
fn offer_training(
    ui: &UiHandle,
    rx: &crossbeam_channel::Receiver<ears::Heard>,
    say: &dyn Fn(&str),
    running: &Arc<AtomicBool>,
    app: Option<String>,
    lead_in: Option<&str>,
    asked: bool,
) -> Option<ears::Heard> {
    use crate::agreement::{self, Outcome};
    use crate::training_voice::{self as tv, Answer, Notice};
    let renewing = crate::tester::joined();
    if crate::tester::token_lost() {
        ui.log("This computer's Training Program token is gone from the credential store: agreeing again gets it back.");
    }
    let notice = if renewing {
        Notice::Renew
    } else if asked {
        Notice::Joining
    } else {
        Notice::Offer
    };
    if renewing {
        crate::profile::set_training_renew_asked();
    }
    // Not asked by itself again this launch; on a later one only if this goes unanswered.
    OFFERED.store(true, Ordering::Relaxed);
    let answered = || {
        if !renewing {
            crate::profile::set_training_asked();
        }
    };
    let _hear = crate::whisper::hint_english(tv::HEAR);
    // A no to the new terms: stop now and delete what was sent ("not now" only waits).
    let declined = |soft: bool| {
        if renewing && soft {
            ui.log("Put off the new Training Terms.");
            ui.message(tv::RENEW_LATER);
            say(tv::RENEW_LATER);
        } else if renewing {
            ui.log("Declined the new Training Terms: leaving the Training Program.");
            let (line, ok) = tv::leave();
            if ok {
                ui.message(line.clone());
            } else {
                ui.warning(line.clone());
            }
            say(&line);
        } else {
            ui.log("Declined helping train Pano.");
            ui.message(tv::DECLINED);
            say(tv::DECLINED);
        }
    };
    ui.log(format!(
        "Asking about {}{}.",
        if renewing { "the new Training Terms" } else { "helping train Pano" },
        app.as_deref().map(|a| format!(" (in front: {a})")).unwrap_or_default()
    ));
    let question = notice.for_app(app.as_deref());
    // Read whole, like the terms at setup (interrupt.rs `hold`): talking over it doesn't stop the
    // voice, and anything said over it isn't taken as the answer (Dec 21, 2026: the voice
    // stopped at "I agree" while the answer still had to wait for the question's end).
    let _hold = crate::interrupt::hold();
    ui.notice(question.clone(), Tone::Normal, tv::LINKS);
    match lead_in {
        Some(l) => say(&format!("{l} {question}")),
        None => say(&question),
    }
    while rx.try_recv().is_ok() {}
    let mut wait = AnswerWait::new();
    let mut hinted = false;
    let heard = loop {
        if !running.load(Ordering::Relaxed) {
            ui.close_notice();
            return None;
        }
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => {
                // No answer two minutes after the question was said: left unanswered (it stays
                // off), and the notice comes down.
                if wait.over(Duration::from_secs(120)) {
                    ui.log("No answer to the Training Program question.");
                    ui.close_notice();
                    return None;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                ui.close_notice();
                return None;
            }
        };
        // Pano saying "I agree" in the question never counts.
        if heard.over_pano || heard.doubtful {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off(&heard.text) {
            ui.close_notice();
            return Some(heard);
        }
        if base_command(ui, &heard.text, say) {
            continue;
        }
        match tv::answer(&heard.text) {
            Answer::Yes => {
                ui.user(heard.text.clone());
                break heard;
            }
            Answer::No => {
                ui.user(heard.text.clone());
                answered();
                declined(tv::is_later(&heard.text));
                return None;
            }
            // "Not today", or a question: the small model on this computer. It never decides an
            // agreement: that's the exact phrase above, and never deletes anything either.
            Answer::Unclear if crate::understand::meant(crate::understand::Step::Training, &heard.text, None) == Some("decline") => {
                ui.user(heard.text.clone());
                answered();
                declined(true);
                return None;
            }
            Answer::Unclear if crate::understand::meant(crate::understand::Step::Training, &heard.text, None) == Some("ask") => {
                ui.user(heard.text.clone());
                hinted = true;
                ui.notice(tv::ABOUT, Tone::Normal, tv::LINKS);
                say(tv::ABOUT);
                wait = AnswerWait::new();
            }
            // A plain command, or a second answer that isn't one: back to the usual handling, and
            // the notice comes down (its "I agree" isn't listened for any more).
            Answer::Unclear if hinted || router::obvious_command(&heard.text).is_some() => {
                ui.log("Training Program question left: something else was said.");
                ui.close_notice();
                return Some(heard);
            }
            Answer::Unclear => {
                ui.user(heard.text.clone());
                hinted = true;
                let hint = if renewing { tv::RENEW_HINT } else { tv::HINT };
                ui.notice(hint, Tone::Normal, tv::LINKS);
                say(hint);
                wait = AnswerWait::new();
            }
        }
    };
    // Answered: the question makes way while the answer is sealed and sent.
    let _busy = ui.working("Sending your answer to Projord");
    // Projord checks the answer and signs; only then does training start.
    let install_id = crate::config::Config::load().install_id;
    let rec = tv::record(&install_id, &heard.text, &heard.audio, notice);
    // The same check Projord makes.
    if !tv::is_clear_agreement(&rec.transcript) {
        ui.close_notice();
        return None;
    }
    for attempt in 0..4u32 {
        if !running.load(Ordering::Relaxed) {
            return None;
        }
        // After "Can't reach Projord yet": sending again.
        if attempt > 0 {
            ui.caption("Sending your answer to Projord");
            ui.status("Sending your answer to Projord");
        }
        let outcome = agreement::submit(&rec);
        ui.log(format!("Training answer sent to Projord: {outcome:?}"));
        let line = match outcome {
            Outcome::Confirmed(receipt) => match if renewing {
                crate::tester::renew(&receipt)
            } else {
                crate::tester::join(&receipt)
            } {
                Ok(()) => {
                    answered();
                    ui.log(format!(
                        "{} (agreement {}).",
                        if renewing { "Agreed to the new Training Terms" } else { "Started helping train Pano" },
                        receipt.record_id
                    ));
                    ui.success(tv::AGREED);
                    say(tv::AGREED);
                    // A Mac asks for its Screen Recording and Input Monitoring permissions now;
                    // on Wayland only conversations can be recorded (tester/os).
                    if let Some(more) = crate::tester::permissions() {
                        say(&more);
                    }
                    return None;
                }
                Err(e) => {
                    ui.log(format!("Projord confirmed the answer, but the tester service refused: {e:#}"));
                    CANT_REACH_TRAINING.to_string()
                }
            },
            // A short outage: tried again quietly for about twenty seconds before saying anything
            // (the terms' waiting line is about using Panoram at all, not about training).
            Outcome::Offline | Outcome::ProjordDown if attempt < 3 => {
                ui.caption("Can't reach Projord yet. Trying again");
                ui.status("Can't reach Projord yet. Trying again");
                std::thread::sleep(agreement::retry_delay(attempt).min(Duration::from_secs(20)));
                continue;
            }
            // Projord's side isn't ready (or can't be reached): said once, plainly, and asked
            // again on a later launch, since nothing was started.
            Outcome::Offline | Outcome::ProjordDown | Outcome::NotReady => CANT_REACH_TRAINING.to_string(),
            Outcome::Rejected | Outcome::KeyChanged => {
                answered();
                "Projord couldn't confirm your answer, so training hasn't started. Ask me again if you'd like.".to_string()
            }
            Outcome::Outdated => {
                answered();
                "The Training Terms changed since this version of Panoram. Once it updates, ask me again.".to_string()
            }
        };
        ui.warning(line.clone());
        say(&line);
        return None;
    }
    None
}

/// Making a voice print (voiceprint.rs), only when the person asked for it: where it's offered,
/// Pano says what it is and how it's kept, the person agrees with the exact words "I agree", then
/// reads four sentences. Nothing is kept until the print is made; turning Panoram off (Esc) at any
/// point keeps nothing. Returns something said that wasn't part of it, to handle as usual.
fn voice_print_by_voice(
    ui: &UiHandle,
    rx: &crossbeam_channel::Receiver<ears::Heard>,
    say: &dyn Fn(&str),
    running: &Arc<AtomicBool>,
) -> Option<ears::Heard> {
    use crate::voiceprint::{self as vp, Offer};
    match vp::offered() {
        Offer::Yes => {}
        o => {
            let (line, why) = if o == Offer::NotHere {
                (vp::NOT_HERE, "not offered in this place")
            } else {
                (vp::UNKNOWN, "can't tell where this computer is")
            };
            ui.log(format!("Voice print asked for: {why}."));
            ui.message(line);
            say(line);
            return None;
        }
    }
    ui.log("Asking about a voice print.");
    ui.notice(vp::NOTICE, Tone::Normal, vp::LINKS);
    say(vp::NOTICE);
    while rx.try_recv().is_ok() {}
    // The next thing said, or None when Panoram was turned off or nothing came for `wait` after
    // Pano's voice went quiet.
    let next = |wait: Duration| -> Option<ears::Heard> {
        let mut quiet = AnswerWait::new();
        loop {
            if !running.load(Ordering::Relaxed) {
                return None;
            }
            match rx.recv_timeout(Duration::from_millis(250)) {
                Ok(h) if h.over_pano || h.doubtful => ui.clear_caption(),
                Ok(h) => return Some(h),
                Err(RecvTimeoutError::Timeout) if quiet.over(wait) => return None,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    };
    let agreed = {
        let _hear = crate::whisper::hint_english("I agree.");
        let mut asked_again = false;
        loop {
            let Some(h) = next(Duration::from_secs(120)) else {
                // No answer: the notice comes down, as its "I agree" isn't listened for now.
                ui.close_notice();
                return None;
            };
            if router::is_turn_off(&h.text) {
                ui.close_notice();
                return Some(h);
            }
            if vp::is_agreement(&h.text) {
                ui.answered();
                ui.user(h.text.clone());
                break h.text;
            }
            if vp::is_no(&h.text) {
                ui.user(h.text.clone());
                ui.message(vp::CANCELLED);
                say(vp::CANCELLED);
                return None;
            }
            // A command, or a second answer that isn't one: nothing is made, and it's handled
            // as usual.
            if asked_again || router::obvious_command(&h.text).is_some() {
                ui.close_notice();
                ui.log("No voice print: the answer wasn't \u{201c}I agree\u{201d}.");
                return Some(h);
            }
            ui.user(h.text.clone());
            asked_again = true;
            ui.notice(vp::NOTICE_AGAIN, Tone::Normal, vp::LINKS);
            say(vp::NOTICE_AGAIN);
        }
    };
    ui.log("Agreed to a voice print.");
    {
        let _busy = ui.busy();
        if !vp::dir().join(vp::FILE).exists() {
            ui.message(vp::PREPARING);
            say(vp::PREPARING);
        }
        if let Err(e) = vp::ensure(&vp::dir(), &|s| ui.status(s)) {
            ui.error(format!("Voice print model: {e:#}"));
            ui.warning(vp::BROKEN);
            say(vp::BROKEN);
            return None;
        }
        ui.status("Listening");
    }
    let mut readings = vec![];
    for (i, sentence) in vp::READINGS.iter().enumerate() {
        say(if i == 0 { vp::READ_INTRO } else { vp::READ_NEXT });
        ui.message(format!("\u{201c}{sentence}\u{201d}"));
        let _hear = crate::whisper::hint(*sentence);
        let mut tries = 0;
        loop {
            let Some(h) = next(Duration::from_secs(60)) else {
                ui.clear_caption();
                if running.load(Ordering::Relaxed) {
                    ui.message(vp::FAILED);
                    say(vp::FAILED);
                }
                return None;
            };
            if router::is_turn_off(&h.text) {
                return Some(h);
            }
            if vp::is_no(&h.text) && !vp::read_well(sentence, &h.text) {
                ui.user(h.text.clone());
                ui.message(vp::CANCELLED);
                say(vp::CANCELLED);
                return None;
            }
            // Read, and long enough to learn from (a second and a half).
            if vp::read_well(sentence, &h.text) && h.audio.len() >= 24_000 {
                ui.clear_caption();
                readings.push(h.audio);
                break;
            }
            tries += 1;
            if tries >= 3 {
                break;
            }
            ui.clear_caption();
            say(vp::READ_AGAIN);
            ui.message(format!("\u{201c}{sentence}\u{201d}"));
        }
    }
    let _busy = ui.busy();
    match vp::make(&readings, &agreed) {
        Ok(true) => {
            ui.log("Voice print made: only your voice is answered now.");
            ui.success(vp::DONE);
            say(vp::DONE);
        }
        Ok(false) => {
            ui.log("No voice print: the readings didn't agree well enough.");
            ui.warning(vp::FAILED);
            say(vp::FAILED);
        }
        Err(e) => {
            ui.error(format!("Voice print: {e:#}"));
            ui.warning(vp::BROKEN);
            say(vp::BROKEN);
        }
    }
    None
}

/// Connecting an AI service by voice (connect.rs): Pano lists the choices, you say one. A key is
/// made on the service's page in your browser and read from the clipboard when you say you've
/// copied it; a model on this computer is found by itself. Ends once connected (green), handing
/// the connection to the window to keep, or when Panoram is turned off.
/// What to do with something heard during setup that wasn't an answer.
#[derive(Debug, PartialEq)]
enum Chatter {
    Answer,
    Quiet,
    TurnOff,
}

/// Said when Pano turns off after a run of talk that wasn't to it.
const CHATTER_OFF: &str = "Sounds like you're busy. Turning off for now.";

/// Counts things heard in a row during a setup step that weren't answers. The first is answered;
/// more within half a minute of that answer aren't (Pano repeating itself to a conversation in
/// the room); and with `can_turn_off`, the fifth in a row turns Pano off.
struct ChatterCount {
    in_a_row: u32,
    answered: Option<Instant>,
    can_turn_off: bool,
}

impl ChatterCount {
    const TURN_OFF_AFTER: u32 = 5;
    const QUIET_FOR: Duration = Duration::from_secs(30);

    fn new(can_turn_off: bool) -> Self {
        ChatterCount { in_a_row: 0, answered: None, can_turn_off }
    }

    /// `answer`: what was heard was an answer to the step.
    fn heard(&mut self, answer: bool) -> Chatter {
        if answer {
            self.in_a_row = 0;
            self.answered = None;
            return Chatter::Answer;
        }
        self.in_a_row += 1;
        if self.can_turn_off && self.in_a_row >= Self::TURN_OFF_AFTER {
            return Chatter::TurnOff;
        }
        if self.answered.is_some_and(|t| t.elapsed() < Self::QUIET_FOR) {
            return Chatter::Quiet;
        }
        self.answered = Some(Instant::now());
        Chatter::Answer
    }
}

/// Asks a yes-or-no question out loud (`ask` shows and says it) and waits up to a minute for the
/// answer. Only a clear yes in the person's own voice counts; a no, two unclear answers or no
/// answer is a no. Turning off by voice turns off.
fn yes_by_voice(ui: &UiHandle, rx: &crossbeam_channel::Receiver<ears::Heard>, ask: &dyn Fn(&str), running: &Arc<AtomicBool>, question: &str) -> bool {
    ask(question);
    let t = Instant::now();
    let mut unclear = 0;
    while running.load(Ordering::Relaxed) && t.elapsed() < Duration::from_secs(60) {
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return false,
        };
        if (heard.over_pano && !heard.talked_over) || heard.doubtful {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off_in_setup(&heard.text) {
            crate::chime::play(crate::chime::Sound::Quit);
            running.store(false, Ordering::Relaxed);
            return false;
        }
        ui.user(heard.text.clone());
        match crate::screen_guard::answer(&heard.text) {
            Some(yes) => return yes,
            None if unclear == 0 => {
                unclear += 1;
                crate::orb::unclear();
                ask("Sorry, was that a yes or a no?");
            }
            None => return false,
        }
    }
    false
}

fn connect_by_voice(
    ui: &UiHandle,
    rx: &crossbeam_channel::Receiver<ears::Heard>,
    say: &dyn Fn(&str),
    running: &Arc<AtomicBool>,
    // From settings, with the service already named ("use OpenAI"), or `Some(None)` for any
    // ("add a key"): straight to it, and "never mind" stops. `None`: first run, no way out.
    from_settings: Option<Option<crate::config::Provider>>,
) -> bool {
    use crate::config::Provider;
    use crate::connect::{self, Connection};
    enum Wait {
        /// Step 1: the Projord account, or their own AI.
        Choice,
        /// Step 2: which of their own (a service's key, or this computer).
        Own,
        Key(Provider),
        /// Asked whether to download the free model.
        FreeModel,
        /// Setting the free model up (free_model.rs).
        Downloading,
    }
    let ask = |text: &str, tone: Tone| {
        ui.notice(text.to_string(), tone, &[]);
        say(text);
    };
    let _hear = crate::whisper::hint(connect::HEAR);
    let mut chatter = ChatterCount::new(true);
    // After answering a question, what's needed next.
    let next = |wait: &Wait| -> String {
        match wait {
            Wait::Choice => connect::NEXT_CHOICE.to_string(),
            Wait::Own => connect::OWN.to_string(),
            Wait::Key(p) => format!("When you're ready, copy your {} key and let me know.", connect::name(*p)),
            Wait::FreeModel => "Should I download the free model?".to_string(),
            Wait::Downloading => crate::free_model::busy_line(),
        }
    };
    let step_of = |wait: &Wait| match wait {
        Wait::Choice => crate::setup_ai::Step::Choice,
        Wait::Own => crate::setup_ai::Step::Own,
        Wait::Key(p) => crate::setup_ai::Step::Key(*p),
        Wait::FreeModel => crate::setup_ai::Step::FreeModel,
        Wait::Downloading => crate::setup_ai::Step::Downloading,
    };
    // What Pano wasn't sure of and asked about first ("Should I open OpenRouter's page?").
    let mut asked_first: Option<crate::setup_ai::Meant> = None;
    // "Later" at the AI step, during first setup: Pano says so and turns off (Panoram stays in the
    // tray), and setup picks up at this step next time.
    let pausable = |wait: &Wait| from_settings.is_none() && matches!(wait, Wait::Choice | Wait::Own | Wait::Key(_));
    let pause = |wait: &Wait| {
        crate::setup_ai::pause_at(step_of(wait));
        ask(connect::PAUSED, Tone::Normal);
        crate::chime::play(crate::chime::Sound::Quit);
        running.store(false, Ordering::Relaxed);
    };
    // A model already on this computer (local.rs): a server running, then Ollama or LM Studio
    // installed, then a model file; started if needed, saying so. Before the terms, running only.
    // A server Panoram didn't start is used only after a yes (local_trust.rs).
    let find_local = || {
        crate::local::connect_best(&|line: &str| ask(line, Tone::Normal), &|q: &str| {
            yes_by_voice(ui, rx, &|t: &str| ask(t, Tone::Normal), running, q)
        })
        .map(Connection::Local)
    };
    // The free model, when no model program is running: started if it's here, or offered.
    let mut setup: Option<crate::free_model::Setup> = None;
    let begin_free = || {
        let ui = ui.clone();
        crate::free_model::Setup::begin(move |p| {
            if let Some(n) = p.percent() {
                ui.status(format!("Downloading the free model\u{2026} {n}%"));
            }
        })
    };
    let offer_free = |setup: &mut Option<crate::free_model::Setup>| -> Wait {
        if crate::free_model::installed() {
            ask(crate::free_model::STARTING, Tone::Normal);
            *setup = Some(begin_free());
            return Wait::Downloading;
        }
        let fit = crate::free_model::fit();
        let (line, question) = crate::free_model::offer_line(&fit, crate::free_model::download_size());
        ask(&line, Tone::Normal);
        if question {
            Wait::FreeModel
        } else {
            Wait::Own
        }
    };
    let finish = |c: Connection| {
        ui.log(format!(
            "Connected by voice: {}",
            match &c {
                Connection::Key(p, _) => p.label(),
                Connection::Local(_) => "this computer",
                Connection::Projord => "Projord's AI",
            }
        ));
        let line = connect::connected_line(&c);
        connect::deliver(c);
        ui.success(line.clone());
        say(&line);
        std::thread::sleep(Duration::from_millis(3000));
    };
    let mut wait = Wait::Choice;
    match from_settings {
        // "Connect the model on this computer": found at once if it's running.
        Some(Some(Provider::Local)) => match find_local() {
            Some(c) => {
                finish(c);
                return true;
            }
            None => wait = offer_free(&mut setup),
        },
        Some(Some(p)) if p != Provider::Local => {
            connect::open_page(p.key_url());
            ask(&connect::key_page_line(p), Tone::Normal);
            wait = Wait::Key(p);
        }
        // "Add a key": straight to step 2.
        Some(None) => {
            ask(connect::OWN, Tone::Normal);
            wait = Wait::Own;
        }
        // Paused last time ("later"): picked up at the same step.
        _ if from_settings.is_none() => match crate::setup_ai::take_paused() {
            Some(crate::setup_ai::Step::Own) => {
                ask(connect::OWN, Tone::Normal);
                wait = Wait::Own;
            }
            Some(crate::setup_ai::Step::Key(p)) => {
                connect::open_page(p.key_url());
                ask(&connect::key_page_line(p), Tone::Normal);
                wait = Wait::Key(p);
            }
            _ => ask(connect::ASK, Tone::Normal),
        },
        _ => ask(connect::ASK, Tone::Normal),
    }
    while running.load(Ordering::Relaxed) {
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => {
                // The free model, set up in the background: connected once it answers.
                if let Some(r) = setup.as_ref().and_then(|s| s.result()) {
                    setup = None;
                    match r {
                        Ok(url) => {
                            finish(Connection::Local(url));
                            return true;
                        }
                        Err(why) if why == "stopped" => {}
                        Err(why) => {
                            ask(&crate::free_model::failed_line(&why), Tone::Warning);
                            wait = Wait::FreeModel;
                        }
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return false,
        };
        if heard.over_pano && !heard.talked_over {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off_in_setup(&heard.text) {
            // Turning off by voice ends on the same chime as quitting.
            crate::chime::play(crate::chime::Sound::Quit);
            running.store(false, Ordering::Relaxed);
            return false;
        }
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
        if pausable(&wait) && asked_first.is_none() && connect::wants_pause(&heard.text) {
            pause(&wait);
            return false;
        }
        // "The first one" etc. in the order this step lists them, and "try again" after the
        // sign-in page timed out, was turned down or couldn't open: read here, before the rest.
        let first = match wait {
            Wait::Choice => connect::ordinal(&heard.text, false),
            Wait::Own => connect::ordinal(&heard.text, true),
            _ => None,
        }
        .or_else(|| (matches!(wait, Wait::Choice) && connect::wants_retry(&heard.text)).then_some("sign_in"));
        // The setup model on this computer (setup_ai.rs): what was meant, as one of this step's
        // tools. A yes to what it asked about first does it; a no doesn't.
        let ai = match asked_first.take().map(|m| (crate::free_model::answer(&heard.text), m)) {
            Some((Some(true), m)) => Some(crate::setup_ai::Meant { sure: true, ..m }),
            Some((Some(false), _)) => {
                ask(&format!("Okay. {}", next(&wait)), Tone::Normal);
                continue;
            }
            // From settings, the connected AI carries on: set phrases and the sorter, as before.
            _ if first.is_some() || from_settings.is_some() => None,
            _ => crate::setup_ai::understand(&step_of(&wait), &heard.text),
        };
        let mut from_ai: Option<&'static str> = None;
        if let Some(m) = &ai {
            use crate::setup_ai::Tool;
            // Not sure, and it would do something: asked first.
            if m.acts() && !m.sure {
                let q = if m.say.is_empty() { "Sorry, I'm not sure what you'd like. Could you say it another way?".to_string() } else { m.say.clone() };
                ask(&q, Tone::Normal);
                asked_first = Some(m.clone());
                continue;
            }
            match &m.tool {
                Tool::PauseSetup if pausable(&wait) => {
                    pause(&wait);
                    return false;
                }
                Tool::Control(phrase) => {
                    if !base_command(ui, phrase, say) && router::is_turn_off_in_setup(phrase) {
                        crate::chime::play(crate::chime::Sound::Quit);
                        running.store(false, Ordering::Relaxed);
                        return false;
                    }
                    continue;
                }
                Tool::OffTopic if m.say.is_empty() => {
                    ui.clear_caption();
                    continue;
                }
                Tool::Answer(_) | Tool::OffTopic => {
                    chatter.heard(true);
                    ask(&format!("{} {}", m.say, next(&wait)), Tone::Normal);
                    continue;
                }
                Tool::Nothing => {
                    if chatter.heard(false) == Chatter::TurnOff {
                        ask(CHATTER_OFF, Tone::Normal);
                        crate::chime::play(crate::chime::Sound::Quit);
                        running.store(false, Ordering::Relaxed);
                        return false;
                    }
                    ui.clear_caption();
                    continue;
                }
                _ => {}
            }
            from_ai = match &m.tool {
                Tool::SignIn => Some("sign_in"),
                Tool::Service(Provider::Anthropic) => Some("anthropic"),
                Tool::Service(Provider::OpenAI) => Some("openai"),
                Tool::Service(Provider::Gemini) => Some("gemini"),
                Tool::Service(_) => Some("openrouter"),
                Tool::OwnAi => Some("own_ai"),
                Tool::ThisComputer(_) => Some("local"),
                Tool::KeyCopied => Some("copied"),
                Tool::Choices => Some("other"),
                Tool::Cancel | Tool::PauseSetup => Some("cancel"),
                Tool::FreeModel(true) => Some("yes"),
                Tool::FreeModel(false) => Some("no"),
                _ => None,
            };
        }
        // While the free model downloads: stopping it, or how far along it is.
        if matches!(wait, Wait::Downloading) {
            if let Some(label) = from_ai {
                if matches!(label, "cancel" | "no") {
                    setup = None;
                    ask(&format!("{} {}", crate::free_model::STOPPED, connect::OWN), Tone::Normal);
                    wait = Wait::Own;
                } else {
                    ask(&crate::free_model::busy_line(), Tone::Normal);
                }
                continue;
            }
        }
        if matches!(wait, Wait::FreeModel) {
            match from_ai {
                Some("yes") => {
                    ask(crate::free_model::STARTED, Tone::Normal);
                    setup = Some(begin_free());
                    wait = Wait::Downloading;
                    continue;
                }
                Some("no") => {
                    ask(&format!("{} {}", crate::free_model::DECLINED, connect::OWN), Tone::Normal);
                    wait = Wait::Own;
                    continue;
                }
                _ => {}
            }
        }
        // Without the setup model (none in this copy, or it couldn't load or answer): the set
        // phrases and the sorter, as before.
        if ai.is_none() && matches!(wait, Wait::Downloading) {
            if connect::is_cancel(&heard.text) || crate::free_model::answer(&heard.text) == Some(false) {
                setup = None;
                ask(&format!("{} {}", crate::free_model::STOPPED, connect::OWN), Tone::Normal);
                wait = Wait::Own;
            } else {
                ask(&crate::free_model::busy_line(), Tone::Normal);
            }
            continue;
        }
        // Asked whether to download it: any yes or no. Anything else goes on below (another
        // choice, or a question).
        if ai.is_none() && matches!(wait, Wait::FreeModel) {
            match crate::free_model::answer(&heard.text) {
                Some(true) => {
                    ask(crate::free_model::STARTED, Tone::Normal);
                    setup = Some(begin_free());
                    wait = Wait::Downloading;
                    continue;
                }
                Some(false) => {
                    ask(&format!("{} {}", crate::free_model::DECLINED, connect::OWN), Tone::Normal);
                    wait = Wait::Own;
                    continue;
                }
                None => {}
            }
        }
        // Signing in to Projord, before the set phrases and the sorter.
        let first = first.or_else(|| connect::wants_sign_in(&heard.text).then_some("sign_in"));
        // What was meant: the setup model's pick, or the set phrases with the sorter behind them.
        let meant = if ai.is_some() { from_ai } else { first.or_else(|| connect::meant(&heard.text)) };
        // A request: only setup until an AI is connected (setup_ai.rs `may_act`). Said once, with
        // what's needed next; the setup model says so itself (`Tool::OffTopic`).
        if from_settings.is_none() && ai.is_none() && meant.is_none() && crate::setup_ai::is_request_here(&heard.text) {
            chatter.heard(true);
            match crate::setup_ai::off_topic_line() {
                Some(first) => ask(&format!("{first} {}", next(&wait)), Tone::Normal),
                None => ui.clear_caption(),
            }
            continue;
        }
        // Talk that isn't to Pano (a conversation in the room): answered once, then left alone,
        // and after a few in a row Pano turns off rather than repeating itself.
        match chatter.heard(meant.is_some()) {
            Chatter::Answer => {}
            Chatter::Quiet => {
                ui.clear_caption();
                continue;
            }
            Chatter::TurnOff => {
                ask(CHATTER_OFF, Tone::Normal);
                crate::chime::play(crate::chime::Sound::Quit);
                running.store(false, Ordering::Relaxed);
                return false;
            }
        }
        if meant == Some("sign_in") {
            if crate::account::is_signed_in() {
                finish(Connection::Projord);
                return true;
            }
            match sign_in_by_voice(ui, rx, say, running) {
                SignedIn::Yes => {
                    finish(Connection::Projord);
                    return true;
                }
                SignedIn::Off => return false,
                SignedIn::No => {
                    wait = Wait::Choice;
                    continue;
                }
                SignedIn::Cancelled => {
                    ask(connect::NEXT_CHOICE, Tone::Normal);
                    wait = Wait::Choice;
                    continue;
                }
            }
        }
        if from_settings.is_some() && meant == Some("cancel") {
            ui.message(connect::CANCELLED);
            say(connect::CANCELLED);
            return false;
        }
        let service = |label: &str| match label {
            "anthropic" => Some(Provider::Anthropic),
            "openai" => Some(Provider::OpenAI),
            "gemini" => Some(Provider::Gemini),
            "openrouter" => Some(Provider::OpenRouter),
            _ => None,
        };
        let mut done: Option<Connection> = None;
        // A choice can be (re)made at any point.
        match meant {
            Some("local") if !matches!(wait, Wait::FreeModel) => match {
                // Set phrases: what they called it, for finding it (the setup model keeps its own).
                if ai.is_none() {
                    crate::setup_ai::note_local_hint(&heard.text);
                }
                find_local()
            } {
                Some(c) => done = Some(c),
                None => wait = offer_free(&mut setup),
            },
            Some(label) if service(label).is_some() => {
                let p = service(label).unwrap();
                crate::heard_fixes::noticed(&heard.text, connect::name(p));
                connect::open_page(p.key_url());
                ask(&connect::key_page_line(p), Tone::Normal);
                wait = Wait::Key(p);
            }
            // Step 2: their own AI's choices.
            Some("own_ai") => {
                ask(connect::OWN, Tone::Normal);
                wait = Wait::Own;
            }
            Some("other") => {
                ask(connect::OTHER, Tone::Normal);
                wait = Wait::Choice;
            }
            Some("ask_key") => ask(&format!("{} {}", connect::ABOUT_KEYS, next(&wait)), Tone::Normal),
            Some("ask_local") => ask(&format!("{} {}", connect::ABOUT_LOCAL, next(&wait)), Tone::Normal),
            _ => match wait {
                // "Done" while waiting for a key means the key is copied.
                Wait::Key(p) if matches!(meant, Some("copied" | "done")) => {
                    let key = connect::clipboard_text().unwrap_or_default();
                    if !connect::looks_like_key(p, &key) {
                        ask(&format!("The clipboard doesn't hold a {} key. Copy the key from the page, then let me know.", connect::name(p)), Tone::Warning);
                    } else {
                        let _busy = ui.working("Checking the key");
                        match connect::check_key(p, &key) {
                            Ok(()) => {
                                // The service it took as theirs was the right one.
                                crate::heard_fixes::settle(true);
                                connect::forget_copied_key(&key);
                                done = Some(Connection::Key(p, key));
                            }
                            Err(e) => {
                                ui.log(format!("{} didn't accept the key: {e:#}", connect::name(p)));
                                ask(&format!("{} didn't accept that key. Copy it again, then let me know.", connect::name(p)), Tone::Warning);
                            }
                        }
                    }
                }
                Wait::Choice => {
                    crate::orb::unclear();
                    ask(connect::UNCLEAR, Tone::Warning)
                }
                Wait::Own => {
                    crate::orb::unclear();
                    ask(connect::UNCLEAR_OWN, Tone::Warning)
                }
                // Anything else: no AI is connected to answer it, so say what's needed next
                // (and the bar doesn't stay on "Thinking").
                Wait::Key(p) => ask(&connect::waiting_key_line(p), Tone::Normal),
                Wait::FreeModel => ask("Sorry, I didn't catch that. Should I download the free model?", Tone::Normal),
                Wait::Downloading => ask(&crate::free_model::busy_line(), Tone::Normal),
            },
        }
        if let Some(c) = done {
            finish(c);
            return true;
        }
    }
    false
}

enum Agreed {
    Yes,
    /// Said no (the line about what's left was said).
    No,
    /// Panoram was turned off (by voice or Esc).
    Off,
}

/// Agreeing again, by voice, to Projord's updated Terms or Privacy Policy (account.rs, "Agreeing
/// again"), the way the terms step works: the pages are links in the bar, only a clear "I agree"
/// counts, and a clear "no" leaves Projord's AI unused. Esc and "turn off" stop it as everywhere.
fn agree_again_by_voice(
    ui: &UiHandle,
    rx: &crossbeam_channel::Receiver<ears::Heard>,
    say: &dyn Fn(&str),
    running: &Arc<AtomicBool>,
    mut a: crate::account::Agreement,
    signing_in: Option<&crate::account::DeviceSignIn>,
) -> Agreed {
    use crate::connect;
    let ask = |a: &crate::account::Agreement, line: &str, tone: Tone| {
        ui.notice(line.to_string(), tone, connect::agreement_links(a));
        say(line);
    };
    ui.log("Projord asks to agree to its updated pages.");
    // Agreed in English in every language (plan part I).
    let _hear = crate::whisper::hint_english("I agree.");
    if !crate::lang::is_english() {
        ui.message(TERMS_IN_ENGLISH);
        say(TERMS_IN_ENGLISH);
    }
    ask(&a, &connect::agreement_line(&a), Tone::Normal);
    while running.load(Ordering::Relaxed) {
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return Agreed::Off,
        };
        if heard.over_pano {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off(&heard.text) {
            // Asleep, as anywhere else; before agreeing there's nothing to wake to, so main.rs
            // turns Panoram off instead.
            SLEEP_ASKED.store(true, Ordering::Relaxed);
            running.store(false, Ordering::Relaxed);
            return Agreed::Off;
        }
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
        if crate::agreement::is_clear_agreement(&heard.text) {
            let result = {
                let _busy = ui.working("Telling Projord");
                crate::account::accept_agreement(&a, signing_in)
            };
            match result {
                Ok(crate::account::Accepted::Yes) => {
                    ui.log("Agreed to Projord's updated pages.");
                    ui.success(connect::AGREED);
                    say(connect::AGREED);
                    return Agreed::Yes;
                }
                // Changed again since: the new pages instead.
                Ok(crate::account::Accepted::Changed(new)) => {
                    a = new;
                    ask(&a, &connect::agreement_line(&a), Tone::Normal);
                }
                Err(e) => {
                    ui.log(format!("Agreeing failed: {e:#}"));
                    ask(&a, connect::AGREEMENT_FAILED, Tone::Warning);
                }
            }
        } else if crate::agreement::is_clear_decline(&heard.text) {
            ui.notice(connect::AGREEMENT_DECLINED.to_string(), Tone::Normal, &[]);
            say(connect::AGREEMENT_DECLINED);
            return Agreed::No;
        } else if crate::agreement::wants_notice_again(&heard.text) {
            ask(&a, &connect::agreement_line(&a), Tone::Normal);
        } else {
            ask(&a, connect::AGREEMENT_UNCLEAR, Tone::Normal);
        }
    }
    Agreed::Off
}

enum SignedIn {
    Yes,
    /// Not signed in: turned down, timed out or Projord out of reach (already said).
    No,
    /// "Never mind" (already said).
    Cancelled,
    /// Panoram was turned off (by voice or Esc).
    Off,
}

/// Signing in to Projord by voice: opens Projord's sign-in page in the browser, says the code the
/// page shows, and waits for the account to come back (account.rs `device_start`), listening the
/// whole time. Esc and "turn off" stop it as everywhere; "never mind" goes back.
fn sign_in_by_voice(
    ui: &UiHandle,
    rx: &crossbeam_channel::Receiver<ears::Heard>,
    say: &dyn Fn(&str),
    running: &Arc<AtomicBool>,
) -> SignedIn {
    use crate::account::{self, DevicePoll};
    use crate::connect;
    let tell = |(shown, said): (String, String), tone: Tone| {
        ui.notice(shown, tone, &[]);
        say(&said);
    };
    let warn = |text: &str| tell((text.to_string(), text.to_string()), Tone::Warning);
    // What Pano wasn't sure of and asked about first.
    let mut asked_first: Option<crate::setup_ai::Meant> = None;
    let started = {
        let _busy = ui.working("Opening Projord's sign-in page");
        account::device_start()
    };
    let d = match started {
        Ok(d) => d,
        Err(e) => {
            ui.log(format!("Couldn't start signing in: {e:#}"));
            warn(connect::SIGN_IN_FAILED);
            return SignedIn::No;
        }
    };
    // The bar moves off the code on the page if it covers it (uncover.rs).
    let _keep_code_in_view = crate::uncover::watch_code(&d.user_code);
    if connect::open_sign_in_page(&d.verify_url) {
        tell(connect::sign_in_page_line(&d.user_code), Tone::Normal);
    } else {
        tell(connect::no_browser_line(&d.verify_url, &d.user_code), Tone::Normal);
    }
    let until = Instant::now() + d.expires_in;
    let mut chatter = ChatterCount::new(false);
    // They said it's done: if Projord doesn't have it yet, say so (once).
    let mut claimed = false;
    let mut gap = d.interval;
    let mut next = Instant::now() + gap;
    let mut failures = 0u32;
    while running.load(Ordering::Relaxed) {
        if Instant::now() >= until {
            warn(connect::SIGN_IN_EXPIRED);
            return SignedIn::No;
        }
        if Instant::now() >= next {
            match account::device_poll(&d) {
                Ok(DevicePoll::Done(_)) => {
                    ui.log("Signed in to Projord by voice.");
                    return SignedIn::Yes;
                }
                Ok(DevicePoll::Pending) => {
                    failures = 0;
                    if std::mem::take(&mut claimed) {
                        tell(connect::sign_in_not_yet(&d.user_code), Tone::Normal);
                    }
                }
                Ok(DevicePoll::SlowDown) => gap += Duration::from_secs(5),
                Ok(DevicePoll::Expired) => {
                    warn(connect::SIGN_IN_EXPIRED);
                    return SignedIn::No;
                }
                Ok(DevicePoll::Denied) => {
                    warn(connect::SIGN_IN_DENIED);
                    return SignedIn::No;
                }
                // Signed in on the page, with Projord's updated pages still to agree to.
                Ok(DevicePoll::AgreementNeeded(a)) => match agree_again_by_voice(ui, rx, say, running, a, Some(&d)) {
                    Agreed::Yes => {
                        next = Instant::now();
                        continue;
                    }
                    Agreed::No => return SignedIn::No,
                    Agreed::Off => return SignedIn::Off,
                },
                // A dropped connection: keep asking, and give up after a minute of them.
                Err(e) => {
                    failures += 1;
                    ui.log(format!("Asking about the sign-in: {e:#}"));
                    if failures * gap.as_secs() as u32 >= 60 {
                        warn(connect::SIGN_IN_FAILED);
                        return SignedIn::No;
                    }
                }
            }
            next = Instant::now() + gap;
        }
        let heard = match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return SignedIn::Off,
        };
        if heard.over_pano && !heard.talked_over {
            ui.clear_caption();
            continue;
        }
        if router::is_turn_off_in_setup(&heard.text) {
            // Turning off by voice ends on the same chime as quitting.
            crate::chime::play(crate::chime::Sound::Quit);
            running.store(false, Ordering::Relaxed);
            return SignedIn::Off;
        }
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
        // The setup model understands it (setup_ai.rs); the set phrases below when it can't.
        let ai = match asked_first.take().map(|m| (crate::free_model::answer(&heard.text), m)) {
            Some((Some(true), m)) => Some(crate::setup_ai::Meant { sure: true, ..m }),
            Some((Some(false), _)) => {
                tell(connect::waiting_sign_in_line(&d.user_code), Tone::Normal);
                continue;
            }
            _ => {
                let _busy = ui.busy();
                crate::setup_ai::understand(&crate::setup_ai::Step::SignIn, &heard.text)
            }
        };
        if let Some(m) = ai {
            use crate::setup_ai::Tool;
            if m.acts() && !m.sure {
                let q = if m.say.is_empty() { "Sorry, I'm not sure what you'd like. Could you say it another way?".to_string() } else { m.say.clone() };
                tell((q.clone(), q), Tone::Normal);
                asked_first = Some(m);
                continue;
            }
            match m.tool {
                Tool::Cancel | Tool::Choices => {
                    tell((connect::SIGN_IN_CANCELLED.to_string(), connect::SIGN_IN_CANCELLED.to_string()), Tone::Normal);
                    return SignedIn::Cancelled;
                }
                Tool::PageAgain => {
                    if connect::open_sign_in_page(&d.verify_url) {
                        tell((connect::SIGN_IN_PAGE_AGAIN.to_string(), connect::SIGN_IN_PAGE_AGAIN.to_string()), Tone::Normal);
                    } else {
                        tell(connect::no_browser_line(&d.verify_url, &d.user_code), Tone::Normal);
                    }
                }
                Tool::SignedIn => {
                    chatter.heard(true);
                    claimed = true;
                    next = Instant::now();
                }
                Tool::Control(phrase) => {
                    if !base_command(ui, &phrase, say) && router::is_turn_off_in_setup(&phrase) {
                        crate::chime::play(crate::chime::Sound::Quit);
                        running.store(false, Ordering::Relaxed);
                        return SignedIn::Off;
                    }
                }
                Tool::OffTopic if m.say.is_empty() => ui.clear_caption(),
                Tool::Answer(_) | Tool::OffTopic => {
                    chatter.heard(true);
                    let (shown, said) = connect::waiting_sign_in_line(&d.user_code);
                    tell((format!("{} {shown}", m.say), format!("{} {said}", m.say)), Tone::Normal);
                }
                _ => {
                    // Not said to Pano: left alone (they may be signing in while talking).
                    chatter.heard(false);
                    ui.clear_caption();
                }
            }
            continue;
        }
        if connect::is_cancel(&heard.text) || connect::wants_other(&heard.text) {
            tell((connect::SIGN_IN_CANCELLED.to_string(), connect::SIGN_IN_CANCELLED.to_string()), Tone::Normal);
            return SignedIn::Cancelled;
        }
        if connect::wants_page_again(&heard.text) {
            if connect::open_sign_in_page(&d.verify_url) {
                tell((connect::SIGN_IN_PAGE_AGAIN.to_string(), connect::SIGN_IN_PAGE_AGAIN.to_string()), Tone::Normal);
            } else {
                tell(connect::no_browser_line(&d.verify_url, &d.user_code), Tone::Normal);
            }
            continue;
        }
        // "Approved" / "I'm in": ask Projord now, and say so if it isn't done yet.
        if connect::says_signed_in(&heard.text) {
            chatter.heard(true);
            claimed = true;
            next = Instant::now();
            continue;
        }
        // A request: only setup until an AI is connected (setup_ai.rs `may_act`).
        if crate::setup_ai::is_request_here(&heard.text) {
            chatter.heard(true);
            match crate::setup_ai::off_topic_line() {
                Some(line) => {
                    let (shown, said) = connect::waiting_sign_in_line(&d.user_code);
                    tell((format!("{line} {shown}"), format!("{line} {said}")), Tone::Normal);
                }
                None => ui.clear_caption(),
            }
            continue;
        }
        // Anything else: reminded once, then left alone (they may be signing in while talking).
        if chatter.heard(false) == Chatter::Quiet {
            ui.clear_caption();
            continue;
        }
        tell(connect::waiting_sign_in_line(&d.user_code), Tone::Normal);
    }
    SignedIn::Off
}

fn controller(
    settings: RunSettings,
    ui: UiHandle,
    running: Arc<AtomicBool>,
    current_cancel: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    voice_meter: Arc<VoiceMeter>,
    pointer: Arc<Pointer>,
    off_reason: Arc<Mutex<String>>,
    greeting: Option<String>,
    first: Option<ears::Heard>,
    asleep: Arc<AtomicBool>,
) {
    // The setup-only rule (setup_ai.rs `may_act`): this is the part that acts on the computer, so
    // it runs only once the terms are agreed and an AI is connected. Before that, only setup runs
    // (`start_agreement`).
    // The Training Program records only while this runs (tester.rs `asleep`).
    let _awake = crate::tester::awake();
    if !crate::setup_ai::ai_ready(&crate::config::Config::load()) {
        ui.log("Not started: setup comes first (the terms, then an AI).");
        if let Ok(mut r) = off_reason.lock() {
            *r = "setup isn't finished".into();
        }
        running.store(false, Ordering::Relaxed);
        return;
    }
    let action = match &settings.fast_model {
        Some(fast) => format!("auto ({fast} / {})", settings.agent_model),
        None => settings.agent_model.clone(),
    };
    ui.log(format!(
        "Started · {} · router {} ({})",
        action,
        settings.router_model,
        settings.provider.label()
    ));
    crate::llm::set_endpoint(&match settings.provider {
        p if settings.projord => crate::projord::relay_url(p, &settings.agent_model).unwrap_or_default(),
        crate::config::Provider::Anthropic => crate::llm::ANTHROPIC_URL.to_string(),
        crate::config::Provider::OpenAI => crate::llm::OPENAI_URL.to_string(),
        crate::config::Provider::Gemini => crate::llm::gemini_url(&settings.agent_model),
        crate::config::Provider::OpenRouter | crate::config::Provider::Local => crate::llm::chat_url(&settings.base_url),
        // Only ever through the relay (the first arm).
        crate::config::Provider::Projord => String::new(),
    });
    // A model on this computer costs nothing per request, and Projord's AI costs the person
    // nothing (it's counted as Projord usage instead).
    crate::usage::set_free(crate::llm::is_local(&settings.base_url) || settings.projord);
    // Projord's AI: the ring shows what's left of the usage, asked for once now so it's right
    // from the start; each answer updates it after.
    crate::projord::set_active(settings.projord, Some(ui.clone()));
    // Their own AI first again at each start (projord.rs `own_first`).
    crate::projord::reset_fallback();
    if settings.projord {
        let _ = std::thread::Builder::new().name("usage".into()).spawn(|| {
            if let Err(e) = crate::projord::fetch_usage() {
                crate::logs::append("projord", &format!("usage at start: {e:#}"));
            }
        });
    }
    let echo = Arc::new(voice::Echo::default());
    // A new conversation starts in Pano's normal voice, in the default language.
    voice::set_old_computer(false);
    crate::lang::follow(false);
    crate::lang::end_conversation();
    let eyes = Eyes::spawn(running.clone(), ui.clone());
    let speak = voice::spawn(running.clone(), echo.clone());
    let (utt_tx, utt_rx) = crossbeam_channel::unbounded::<ears::Heard>();
    // The audio player (media.rs): what's playing is turned down while the person or Pano talks.
    {
        let (meter, echo) = (voice_meter.clone(), echo.clone());
        let ring_meter = meter.clone();
        crate::media::duck_while_talking(running.clone(), move || meter.read().active, move || ring_meter.voice_heard(), move || echo.speaking());
        crate::media::show_when_anything_plays(running.clone());
    }
    crate::widgets::checkout::set_voice(&ui, &speak);
    crate::widgets::addon::set_voice(&ui, &speak);
    crate::game_host::connect(ui.clone(), speak.clone());
    // Safe listening for other apps' sound (safe_listening/apps.rs): what it lowered goes back
    // when this stops.
    crate::safe_listening::apps::watch(running.clone());
    crate::usage_notice::set_voice(&ui, &speak);
    // Lines about the Projord account's key (a recovery code, or a key to allow on another device).
    crate::e2e::set_voice(&ui, &speak);
    // The voice print's model, loaded now rather than on the first thing said.
    crate::voiceprint::warm();
    // Where the computer's own sound can't be recorded, Pano says once that only its own sounds
    // are filtered out (ears.rs, playback.rs `own`).
    {
        let (tell, told) = std::sync::mpsc::channel();
        if let Ok(mut t) = ears::HEARS_COMPUTER.lock() {
            *t = Some(tell);
        }
        let (ui, speak) = (ui.clone(), speak.clone());
        let _ = std::thread::Builder::new().name("own-sound-note".into()).spawn(move || {
            let mark = crate::config::app_dir().join("said-own-sound-only");
            if told.recv() == Ok(false) && !mark.exists() {
                let _ = std::fs::write(&mark, "");
                ui.message(ears::OWN_SOUND_ONLY);
                let _ = speak.send(format!("{}{}", voice::ALWAYS, ears::OWN_SOUND_ONLY));
            }
        });
    }
    ears::spawn(running.clone(), echo.clone(), utt_tx, ui.clone(), voice_meter);
    // The model server on this computer, when Panoram didn't start it and the person hasn't said
    // yes to the program listening there (local_trust.rs): asked once, before anything is sent.
    if settings.provider == crate::config::Provider::Local && !settings.projord {
        if let crate::local_trust::Trust::Ask(owner) = crate::local_trust::check(&settings.base_url) {
            let ask = |text: &str| {
                ui.notice(text.to_string(), Tone::Normal, &[]);
                let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
            };
            if yes_by_voice(&ui, &utt_rx, &ask, &running, &crate::local_trust::question(&owner)) {
                crate::local_trust::allow(&owner);
            } else if running.load(Ordering::Relaxed) {
                ask(crate::local_trust::refused_line());
            }
        }
    }
    // Never asked what to call them (set up before this was asked): ask now, once.
    if !crate::profile::name_asked() && crate::agreement::accepted() {
        let say = |text: &str| {
            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
        };
        name_by_voice(&ui, &utt_rx, &say, &running);
    } else if let Some(g) = greeting {
        // Just after agreeing to the terms: a friendly hand-off, said aloud like the notice was.
        ui.message(g.clone());
        let _ = speak.send(format!("{}{}", voice::ALWAYS, g));
    } else if crate::greet::take_on_open() {
        // Panoram just opened: a hello, new each time, once the intro has settled.
        let (ui, speak, settings) = (ui.clone(), speak.clone(), settings.clone());
        let _ = std::thread::Builder::new().name("greet".into()).spawn(move || {
            crate::overlay::wait_for_intro();
            match crate::greet::line(&settings) {
                Some(g) => {
                    ui.message(g.clone());
                    let _ = speak.send(format!("{}{}", voice::ALWAYS, g));
                }
                None => ui.log("No hello this time: the AI didn't give a usable line."),
            }
        });
    }
    // A name taken from the Projord account follows a change made there: checked now and every
    // few minutes while Pano is on.
    {
        let (running, ui) = (running.clone(), ui.clone());
        let _ = std::thread::Builder::new().name("profile-sync".into()).spawn(move || {
            let mut next = Instant::now();
            while running.load(Ordering::Relaxed) {
                if Instant::now() >= next {
                    if crate::profile::sync_from_account().is_some() {
                        ui.log("Your name changed on your Projord account; Pano uses the new one.");
                    }
                    next = Instant::now() + PROFILE_SYNC;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
    // The training question is asked once, the first time another program is in front while
    // nothing is happening (training_voice.rs).
    let mut training_check = Instant::now();
    let mut last_heard = Instant::now();
    // Something said while the training question was up that wasn't an answer: handled next.
    // Woken by name with a request ("Pano, open Chrome", part K): handled first.
    let mut handed_back: Option<ears::Heard> = first;
    // What was actually said, when `handed_back` is the router's phrase for one of Pano's own
    // controls (router.rs "pano"). If no phrase here takes it, those words go to the AI as a task.
    let mut replay: Option<String> = None;
    // When Pano asked where to move its bar: the next answer can be just a place.
    let mut asked_where: Option<Instant> = None;

    // The recent conversation (conversation.rs), for the router and question answers. It ends
    // with this loop: when Panoram stops or goes to sleep.
    let mut transcript = crate::conversation::Recent::default();
    // An item allowed to interrupt (interruptions.rs), while awake: its sound, and Pano shows and
    // says its line into this conversation. Clock's timers and alarms ring this way: Panoram's
    // ring, and which one it was, with what it was for.
    {
        let (ui, speak, said) = (ui.clone(), speak.clone(), transcript.clone());
        crate::interruptions::on_present(move |s| {
            crate::interruptions::play_sound(&s);
            ui.message(s.line.clone());
            said.pano(&s.line);
            let _ = speak.send(voice::reply(s.line));
        });
    }
    // Recent utterances the router ignored: possibly the start of a request said in pieces.
    let mut fragments: VecDeque<(Instant, String)> = VecDeque::new();
    // The last task, and the tasks closed this session (closed_tasks.rs): a stopped or replaced
    // task never starts again unless the person asks for it.
    let last_task: Arc<Mutex<Option<crate::closed_tasks::LastTask>>> = Arc::new(Mutex::new(None));
    let closed: Arc<Mutex<crate::closed_tasks::Closed>> = Arc::default();
    let mut current: Option<Task> = None;
    // When the last command was given, for short follow-ups like "a little more".
    let mut last_command_at: Option<Instant> = None;
    // The chat page last shown by voice, and when: "earlier" goes back from it.
    let mut chat_page: Option<(usize, Instant)> = None;
    // Questions waiting for a spoken yes: "Delete it?" (delete my data), "Forget them?" (forget
    // what you've learned, care.rs) and "Leave?" (the Training Program). Each is answered by the
    // next thing said, and stays open until then unless Pano says something else first.
    let mut pending_delete: Option<Asked> = None;
    let mut pending_forget: Option<Asked> = None;
    // When the voices were last listed: a bare name right after picks one.
    let mut voices_offered: Option<Instant> = None;
    let mut pending_leave: Option<Asked> = None;
    // The service's models, for changing them by voice (settings.rs): one free request, in the
    // background, when Pano starts.
    let model_list: Arc<Mutex<Option<Vec<String>>>> = Arc::new(Mutex::new(None));
    {
        let (out, p) = (model_list.clone(), settings.provider);
        let key = if p == crate::config::Provider::Local { settings.base_url.clone() } else { settings.api_key.clone() };
        // Projord's AI has the one model Projord runs.
        if settings.projord {
            if let Ok(mut l) = out.lock() {
                *l = Some(vec![settings.agent_model.clone()]);
            }
        }
        let _ = (!settings.projord).then(|| std::thread::Builder::new().name("models".into()).spawn(move || {
            if let Ok(list) = crate::models::list(p, &key) {
                if let Ok(mut l) = out.lock() {
                    *l = Some(list);
                }
            }
        }));
    }

    // From here each sentence is answered in the language it was said in (lang/mod.rs).
    crate::lang::follow(true);
    while running.load(Ordering::Relaxed) {
        let (next, replayed) = match handed_back.take() {
            Some(h) => (Ok(h), replay.take()),
            None => (utt_rx.recv_timeout(Duration::from_millis(200)), None),
        };
        // The router's phrase isn't what the user said: the chat keeps their own words.
        ui.skip_next_user(replayed.is_some());
        // Something new was said: an earlier router decision belongs to nothing (tester/said.rs).
        if replayed.is_none() {
            crate::tester::said::forget_routed();
        }
        // Whisper was sure these were words, and they didn't start while Pano was talking: the
        // user's own voice, which alone can answer "Should I place the order?" (screen_guard.rs).
        let (raw, sure) = match next {
            // Heard too long ago to act on now (handed back from a question, or queued while
            // Pano was busy): dropped, so nothing old is carried out late.
            Ok(h) if replayed.is_none() && h.stale() => {
                ui.log(format!("Dropped \"{}\": it was said {:.0} s ago and wasn't handled in time.", h.text, h.at.elapsed().as_secs_f32()));
                continue;
            }
            Ok(h) => {
                // Pano's next first sound is timed from this (latency.rs); not a replayed phrase.
                if replayed.is_none() {
                    crate::latency::begin(h.timing);
                }
                // With the voice print on, another voice is ignored unless it says Pano's name
                // (voiceprint.rs). What it said isn't kept or shown.
                if h.mine == Some(false) && !crate::voiceprint::says_name(&h.text) {
                    ui.log("Ignored a voice that isn't yours (it didn't say my name).");
                    ui.clear_caption();
                    ui.status("Listening");
                    continue;
                }
                // Heard over Pano's voice without stopping it: its own voice coming back, mostly.
                // Not taken (ears.rs logs it so), as in every other step: Pano's echo of "Linked
                // platforms" came back as "Click the plot" and was carried out (Dec 22, 2026).
                // Talking to Pano over its voice fades it (talked_over), and that is taken.
                if h.over_pano && !h.talked_over {
                    ui.clear_caption();
                    continue;
                }
                let sure = !h.doubtful && h.mine != Some(false);
                // Pano answers in the language this was said in (lang/mod.rs).
                if let Some(l) = h.lang {
                    follow_language(l, &ui);
                }
                (h.text, sure)
            }
            Err(RecvTimeoutError::Timeout) => {
                if current.as_ref().is_some_and(|t| t.handle.is_finished()) {
                    current = None;
                    ui.status("Listening");
                }
                // The main model asked to start joining the Training Program (its tool,
                // training_voice.rs): the notice, once its reply is done.
                if current.is_none() && !echo.speaking() && crate::training_voice::take_join_request() {
                    let say = |text: &str| {
                        let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                    };
                    handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
                    last_heard = Instant::now();
                    continue;
                }
                // The training question: after a task or two went well (training_moment), quiet
                // for a while, nothing running, Pano not talking, and another program in front.
                let idle = current.is_none() && last_heard.elapsed() > Duration::from_secs(8) && !echo.speaking();
                if idle && training_check.elapsed() > Duration::from_secs(2) {
                    training_check = Instant::now();
                    let member = crate::tester::joined();
                    // A member is asked again, once, when the Training Terms change.
                    let ask_now = if member {
                        !crate::tester::terms_current() && !crate::profile::training_renew_asked()
                    } else {
                        !crate::profile::training_asked() && training_moment() && crate::training_voice::open_here()
                    };
                    if crate::tester::unsupported().is_none() && ask_now {
                        if let Some(app) = crate::skill::front_program() {
                            let say = |text: &str| {
                                let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                            };
                            // Tied to what just happened, before the question itself (whose words
                            // stay as they are: they're the notice Projord keeps).
                            let lead_in = (!member).then_some(TRAINING_LEAD_IN);
                            handed_back = offer_training(&ui, &utt_rx, &say, &running, Some(app), lead_in, false);
                            last_heard = Instant::now();
                        }
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        last_heard = Instant::now();
        // Something new was said: answers still being worked out for earlier ones give way. The
        // router says below whether it's for Pano at all.
        let asked_before = ASKED.fetch_add(1, Ordering::Relaxed);
        // Never let a {name} the user said reach the AI as if Pano wrote it (profile.rs).
        let raw = crate::profile::strip_marker(&raw);
        // Renamed (name.rs): the new name said to Pano reads as "Pano" from here on.
        let raw = crate::name::heard(&raw);
        // This is the next thing said: it answers a question waiting for a yes, or closes it.
        let answers_delete = still_open(pending_delete.take(), &ui);
        let answers_forget = still_open(pending_forget.take(), &ui);
        let answers_leave = still_open(pending_leave.take(), &ui);
        // Working on what was heard: keeps the bubble up and "Thinking…" showing while routing.
        let routing = ui.busy();

        let busy = current.as_ref().is_some_and(|t| !t.handle.is_finished());
        if !busy {
            current = None;
        }

        // "Pano, go to sleep", "turn off", "shut down", "stop listening" (part K; all the same
        // since December 22, 2026): the bar closes and Panoram listens for its name only
        // (sleep.rs, main.rs), so it keeps running and wakes only when called. Checked here,
        // before the router, so it works even while a task is running and never waits on the
        // network. Only Quit Panoram, from its icon by the clock, turns it fully off.
        if crate::sleep::asks_sleep(&raw) || router::is_turn_off(&raw) {
            ui.user(raw.clone());
            echo.hush();
            if let Some(t) = &current {
                t.cancel.store(true, Ordering::Relaxed);
            }
            asleep.store(true, Ordering::Relaxed);
            if let Ok(mut r) = off_reason.lock() {
                *r = "asleep".into();
            }
            ui.log("Going to sleep by voice: listening for Pano's name only.");
            ui.clear_caption();
            telemetry::utterance(&raw, "sleep", None);
            running.store(false, Ordering::Relaxed);
            ui.status("Asleep");
            break;
        }

        // The answer to a click or key press Pano held to ask about (screen_guard.rs): a yes lets
        // it go ahead; anything else cancels it, and what isn't a plain yes or no is handled below.
        if crate::screen_guard::hear(&raw, sure) == crate::screen_guard::Heard::Answered {
            crate::tester::said::decided(&raw, "guard_answer", None);
            ui.user(raw.clone());
            push_transcript(&mut transcript, raw);
            continue;
        }

        // "Only answer my voice" / "forget my voice" / "is voice print on?" (voiceprint.rs): asked
        // for only by the person, never prompted. Usage data gets only that it was asked.
        if let Some(asked) = crate::voiceprint::ask(&raw) {
            use crate::voiceprint::{self as vp, Ask};
            ui.user(raw.clone());
            echo.hush();
            telemetry::utterance("(about the voice print)", "voiceprint", None);
            let said = match asked {
                Ask::Off => {
                    if vp::forget() {
                        ui.log("Voice print deleted by voice.");
                        vp::OFF
                    } else {
                        vp::OFF_NONE
                    }
                }
                Ask::Status if vp::on() => vp::STATUS_ON,
                Ask::Status => vp::STATUS_OFF,
                Ask::On if vp::on() => vp::ALREADY,
                Ask::On => {
                    let say = |text: &str| {
                        let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                    };
                    handed_back = voice_print_by_voice(&ui, &utt_rx, &say, &running);
                    continue;
                }
            };
            ui.message(said);
            let _ = speak.send(said.to_string());
            continue;
        }

        // "Turn on voice replies" / "be quiet": a setting, handled here (before "stop talking"
        // could be taken as a stop). The settings checkbox follows it.
        if let Some(on) = router::voice_toggle(&raw) {
            ui.user(raw.clone());
            voice::set_enabled(on);
            if on {
                ui.message("Voice replies are on.");
                let _ = speak.send("Voice replies are on.".into());
            } else {
                echo.hush();
                ui.message("Voice replies off");
            }
            ui.log(if on { "Voice replies turned on by voice." } else { "Voice replies turned off by voice." });
            telemetry::utterance(&raw, "voice_toggle", None);
            push_transcript(&mut transcript, raw);
            continue;
        }

        // Another language, asked for in any of Pano's languages (lang/mod.rs; the router hands
        // other wordings back as "speak LANGUAGE"): its voice is fetched now, then the engine
        // starts again on its speech model (main.rs), which says so in the new language.
        if let Some(l) = crate::lang::asks_switch(&raw) {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "language", None);
            push_transcript(&mut transcript, raw);
            // It sets the default too, so "speak Spanish" in a Spanish conversation still counts.
            if l.code == crate::lang::current().code && l.code == crate::lang::default().code {
                ui.message(format!("I'm already speaking {}.", l.own_name));
                continue;
            }
            if l.code != "en" {
                ui.message(format!("Getting my {} voice ready\u{2026}", l.own_name));
                let status = |s: String| ui.caption(s);
                let ready = crate::voices::ensure_pack(l.code, &status)
                    .map_err(|e| format!("{e:#}"))
                    .and_then(|_| voice::model(&status).and_then(|m| m.add_language(l.code).map(|_| ()).map_err(|e| format!("{e:#}"))));
                if let Err(e) = ready {
                    ui.error(format!("Couldn't get the {} voice: {e}", l.english_name));
                    ui.warning("I couldn't download that voice. Check the internet connection and ask me again.");
                    continue;
                }
            }
            crate::settings::ask(crate::settings::Change::Language(l.code));
            ui.log(format!("Language changed by voice to {}.", l.english_name));
            continue;
        }

        // Pano's voices (voices.rs): "what voices are there?" (each says hello in its own voice),
        // "let me hear Fenrir" (a sample, no switch), "switch to the British man's voice".
        if crate::voices::asks_list(&raw) {
            ui.user(raw.clone());
            echo.hush();
            let lines = crate::voices::list_lines(&voice::voice());
            ui.message(lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n"));
            let _ = speak.send(voice::in_voices(&lines));
            voices_offered = Some(Instant::now());
            telemetry::utterance(&raw, "voices", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        if let Some(v) = crate::voices::asks_try(&raw) {
            ui.user(raw.clone());
            echo.hush();
            let line = crate::voices::sample_line(v);
            ui.message(line.clone());
            let _ = speak.send(voice::in_voices(&[(v.id, line)]));
            voices_offered = Some(Instant::now());
            telemetry::utterance(&raw, "voice_try", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        let picked = crate::voices::asks_switch(&raw)
            .or_else(|| voices_offered.filter(|t| t.elapsed() < Duration::from_secs(60)).and_then(|_| crate::voices::named(&raw)));
        if let Some(v) = picked {
            voices_offered = None;
            ui.user(raw.clone());
            echo.hush();
            voice::set_voice(v.id);
            voice::set_old_computer(false);
            let text = format!("Okay. This is {}, {}.", v.name, v.who);
            ui.message(text.clone());
            // Answered in the new voice, even with spoken replies off: that's what was asked.
            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
            ui.log(format!("Voice changed by voice to {}.", v.id));
            telemetry::utterance(&raw, "voice_switch", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // The easter egg (daisy.rs): a song, and the old computer voice.
        if crate::daisy::asks_song(&raw) {
            ui.user(raw.clone());
            echo.hush();
            let (song, starts) = crate::daisy::sing();
            if voice::play(&echo, &song, &crate::daisy::LYRICS.join(" ")) {
                let (ui2, echo2) = (ui.clone(), echo.clone());
                let _ = std::thread::Builder::new().name("song".into()).spawn(move || {
                    let t0 = Instant::now();
                    for (line, at) in crate::daisy::LYRICS.iter().zip(&starts) {
                        let wait = Duration::from_secs_f32(*at).saturating_sub(t0.elapsed());
                        std::thread::sleep(wait);
                        if echo2.cut_or_hushed() {
                            return;
                        }
                        ui2.message(line.to_string());
                    }
                    std::thread::sleep(Duration::from_secs_f32((song.len() as f32 / 24_000.0 - t0.elapsed().as_secs_f32()).max(0.0)));
                    echo2.done_playing();
                });
            } else {
                ui.message(crate::daisy::LYRICS.join("\n"));
            }
            telemetry::utterance(&raw, "song", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        if let Some(on) = crate::daisy::asks_old_voice(&raw) {
            ui.user(raw.clone());
            voice::set_old_computer(on);
            let text = crate::daisy::old_voice_line(&raw, on);
            ui.message(text);
            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
            telemetry::utterance(&raw, "old_voice", None);
            push_transcript(&mut transcript, raw);
            continue;
        }

        // The answer to "Delete it?": only a clear yes deletes; anything else cancels.
        if answers_delete {
            ui.user(raw.clone());
            let said = if crate::care::confirms_delete(&raw) {
                crate::care::queue(crate::care::Request::DeleteData);
                "Deleting your data\u{2026}"
            } else {
                crate::care::DELETE_CANCELLED
            };
            ui.message(said);
            let _ = speak.send(said.to_string());
            push_transcript(&mut transcript, raw);
            continue;
        }
        // The answer to "Forget them?": only a clear yes forgets; anything else keeps them.
        if answers_forget {
            ui.user(raw.clone());
            let said = if crate::care::confirms_forget(&raw) {
                crate::care::forget_learned()
            } else {
                crate::care::FORGET_CANCELLED.to_string()
            };
            ui.message(said.clone());
            let _ = speak.send(said);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // The answer to "Should I stop?" about training: only a yes stops it.
        if answers_leave {
            ui.user(raw.clone());
            if crate::training_voice::confirms_leave(&raw) {
                ui.status("Stopping training");
                let (ui2, speak2) = (ui.clone(), speak.clone());
                std::thread::spawn(move || {
                    let _busy = ui2.busy();
                    let (said, ok) = crate::training_voice::leave();
                    if ok {
                        ui2.success(said.clone());
                    } else {
                        ui2.warning(said.clone());
                    }
                    let _ = speak2.send(said);
                });
            } else {
                ui.message(crate::training_voice::LEAVE_CANCELLED);
                let _ = speak.send(crate::training_voice::LEAVE_CANCELLED.to_string());
            }
            push_transcript(&mut transcript, raw);
            continue;
        }
        // "Can I rename you?" / "I'll call you Max" / "go back to Pano" (name.rs). Pano never
        // offers it; asked, it takes the new name, checks it back and keeps it on this computer.
        if let Some(asked) = crate::name::rename(&raw) {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "rename", None);
            push_transcript(&mut transcript, raw);
            let say = |text: &str| {
                let _ = speak.send(text.to_string());
            };
            rename_by_voice(&ui, &utt_rx, &say, &running, asked);
            continue;
        }
        // "Call me Sam" / "what's my name?" / "forget my name" (profile.rs): on this computer only.
        if let Some(asked) = crate::profile::ask(&raw) {
            use crate::profile::Ask;
            ui.user(raw.clone());
            let said = match asked {
                Ask::Set(n, part) => {
                    change_name(&ui, &speak, n, part);
                    telemetry::utterance("(about the user's name)", "name", None);
                    continue;
                }
                Ask::What => match crate::profile::name() {
                    Some(n) => format!("I call you {n}. If you'd like something else, just tell me."),
                    None => "You haven't told me your name. If you'd like me to use it, just tell me what to call you.".to_string(),
                },
                Ask::Forget => {
                    crate::profile::forget_name();
                    "Okay, I've forgotten your name.".to_string()
                }
            };
            ui.message(said.clone());
            let _ = speak.send(said);
            telemetry::utterance("(about the user's name)", "name", None);
            continue;
        }
        // Training by voice (training_voice.rs).
        let member = crate::tester::joined();
        if let Some(asked) = crate::training_voice::ask(&raw).filter(|a| member || !a.members_only()) {
            use crate::training_voice::{self as tv, Ask};
            ui.user(raw.clone());
            let said = match asked {
                Ask::Status => tv::status(),
                Ask::Join if member && crate::tester::terms_current() => crate::training_voice::ALREADY.to_string(),
                Ask::Join if crate::tester::unsupported().is_some() => crate::tester::unsupported().unwrap_or_default().to_string(),
                Ask::Join if !tv::open_here() => tv::NOT_HERE.to_string(),
                Ask::Join => {
                    telemetry::utterance(&raw, "training", None);
                    push_transcript(&mut transcript, raw);
                    if let Some(t) = &current {
                        t.cancel.store(true, Ordering::Relaxed);
                    }
                    let say = |text: &str| {
                        let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                    };
                    handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
                    continue;
                }
                _ if !member => tv::NOT_JOINED.to_string(),
                Ask::Leave => tv::LEAVE_QUESTION.to_string(),
                Ask::Block(name) => tv::block(&name),
                Ask::Unblock(name) => tv::unblock(&name),
                Ask::DeleteLast => tv::delete_last(),
            };
            ui.message(said.clone());
            if said == tv::LEAVE_QUESTION {
                pending_leave = waiting_for_yes(&ui);
            }
            let _ = speak.send(said.replace('\u{2022}', ""));
            telemetry::utterance(&raw, "training", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // Connecting, disconnecting and listing services in the usual words; other wordings go to
        // the AI, which has the same as tools.
        if let Some(asked) = crate::connectors::ask(&raw) {
            ui.user(raw.clone());
            let said = crate::connectors::handle(asked, &ui, &speak);
            // Empty when the door asks its own question (an unchecked server's warning).
            if !said.is_empty() {
                ui.message(said.clone());
                let _ = speak.send(said);
            }
            telemetry::utterance(&raw, "connectors", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // "Pause", "skip", "what's playing?" for whatever is playing (media.rs). With nothing
        // playing, it goes to the AI as usual.
        if let Some(asked) = crate::media::ask(&raw) {
            if asked == crate::media::Ask::Close && crate::widgets::checkout::close() {
                ui.user(raw.clone());
                ui.message("Okay, the checkout's closed.");
                push_transcript(&mut transcript, raw);
                continue;
            }
            if let Some(said) = crate::media::answer(asked) {
                // Done by rule, with no model (actor.rs).
                crate::actor::rule_step(&raw, "done");
                ui.user(raw.clone());
                if !said.is_empty() {
                    ui.message(said.clone());
                    let _ = speak.send(said);
                }
                telemetry::utterance(&raw, "media", None);
                push_transcript(&mut transcript, raw);
                continue;
            }
        }
        // "How much usage do I have left?", "what plans are there?", "how much is Pro?", "show
        // me the plans" (projord.rs), answered by Projord's connector with the list widget (connectors/
        // builtin.rs). Fetched live, so answered in the background.
        if let Some(asked) = crate::projord::ask(&raw) {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "plans", None);
            push_transcript(&mut transcript, raw);
            let (ui, speak, on_projord, heard) = (ui.clone(), speak.clone(), settings.projord, transcript.clone());
            let _ = std::thread::Builder::new().name("plans".into()).spawn(move || {
                let _busy = ui.busy();
                let (said, shown, items) = match asked {
                    crate::projord::Ask::UsageLeft if !on_projord => (crate::projord::usage_answer(false), None, vec![]),
                    a => crate::connectors::builtin::plans_by_voice(&a),
                };
                // The list widget says the details; the bar's line is short, and Pano says it all.
                // From Projord's account service: its icon starts the line (part P).
                let from = if items.is_empty() { vec![] } else { vec![crate::icons::connection_key("projord")] };
                crate::widgets::list::offer(items);
                ui.message_from(shown.unwrap_or_else(|| said.clone()), from);
                heard.pano(&said);
                let _ = speak.send(said);
            });
            continue;
        }
        // "Send my log", "delete my data", "show my lessons", "how much have I spent?" (care.rs).
        if let Some(asked) = crate::care::ask(&raw) {
            use crate::care::Ask;
            ui.user(raw.clone());
            let said = match asked {
                Ask::SendLog => {
                    crate::care::queue(crate::care::Request::SendLog);
                    crate::care::SENDING_LOG.to_string()
                }
                Ask::DeleteData => crate::care::DELETE_QUESTION.to_string(),
                Ask::Lessons => crate::care::open_lessons(),
                Ask::ForgetLast => crate::care::forget_last(),
                // A question before something destructive: red, and up until it's answered.
                Ask::Forget => match crate::care::forget_question() {
                    Some(q) => {
                        ui.confirm(q.clone());
                        pending_forget = waiting_for_yes(&ui);
                        let _ = speak.send(q);
                        push_transcript(&mut transcript, raw);
                        continue;
                    }
                    None => crate::care::NOTHING_LEARNED.to_string(),
                },
                // On Projord's AI nothing is spent: what's left of Projord usage instead.
                Ask::Spending if settings.projord => crate::projord::usage_answer(true),
                Ask::Spending => crate::care::spending_line(),
            };
            ui.message(said.clone());
            if asked == Ask::DeleteData {
                pending_delete = waiting_for_yes(&ui);
            }
            let _ = speak.send(said);
            if asked != Ask::DeleteData {
                telemetry::utterance(&raw, "care", None);
            }
            push_transcript(&mut transcript, raw);
            continue;
        }

        // "Show the chat" / "earlier": what was said this session, in the bar (history.rs). Not
        // added to the chat itself.
        let earlier = chat_page.filter(|(_, at)| at.elapsed() < Duration::from_secs(45)).is_some()
            && crate::history::wants_earlier(&raw);
        if crate::history::wants_chat(&raw) || earlier {
            let n = if earlier { chat_page.map_or(0, |(n, _)| n + 1) } else { 0 };
            match crate::history::page(&ui.snapshot().log, n) {
                Some(text) => {
                    ui.message(text);
                    chat_page = Some((n, Instant::now()));
                }
                None => {
                    ui.message("That's the start of the chat.");
                    chat_page = None;
                }
            }
            telemetry::utterance(&raw, "chat", None);
            continue;
        }

        // "What are my settings?" / "turn off spoken replies" / "use OpenAI": settings by voice
        // (settings.rs), handled here with no network. The window saves and applies changes.
        if crate::settings::wants_list(&raw) || crate::settings::wants_advanced(&raw) {
            ui.user(raw.clone());
            let text = if crate::settings::wants_advanced(&raw) { crate::settings::advanced() } else { crate::settings::list() };
            ui.message(text.clone());
            let _ = speak.send(text.replace('\u{2022}', ""));
            telemetry::utterance(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // "Sign in to Projord": the sign-in page in the browser, here in the bar. With an AI of
        // your own connected, it keeps answering; without one, Pano is already on Projord's.
        if crate::connect::wants_projord_sign_in(&raw) {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            let say = |text: &str| {
                let _ = speak.send(text.to_string());
            };
            if crate::account::is_signed_in() {
                ui.message(crate::connect::ALREADY_SIGNED_IN);
                say(crate::connect::ALREADY_SIGNED_IN);
            } else if let SignedIn::Yes = sign_in_by_voice(&ui, &utt_rx, &say, &running) {
                ui.success(crate::connect::SIGNED_IN_OWN_AI);
                say(crate::connect::SIGNED_IN_OWN_AI);
            }
            continue;
        }
        // "Connect OpenAI", "add a key", or switching to a service that isn't connected yet:
        // connecting by voice, here in the bar. The window keeps it and restarts on it (main.rs).
        let connect_to = crate::settings::wants_connect(&raw).or_else(|| match crate::settings::change(&raw) {
            Some(crate::settings::Change::Provider(p)) if !crate::settings::is_connected(p) => Some(Some(p)),
            _ => None,
        });
        if let Some(to) = connect_to {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            if let Some(t) = &current {
                t.cancel.store(true, Ordering::Relaxed);
            }
            let say = |text: &str| {
                let _ = speak.send(text.replace('\u{2022}', ""));
            };
            connect_by_voice(&ui, &utt_rx, &say, &running, Some(to));
            continue;
        }
        // "What models are there?" / "use Claude Sonnet 5.5": the service's models, listed once
        // at the start (no waiting here).
        let models = model_list.lock().ok().and_then(|l| l.clone());
        if crate::settings::wants_models(&raw) {
            ui.user(raw.clone());
            let text = crate::settings::models_text(models.as_deref());
            ui.message(text.clone());
            let _ = speak.send(text.replace('\u{2022}', ""));
            telemetry::utterance(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        if let Some(change) =
            crate::settings::change(&raw).or_else(|| crate::settings::model_change(&raw, models.as_deref()))
        {
            ui.user(raw.clone());
            let (said, done) = crate::settings::ask(change.clone());
            if let crate::settings::Change::SpeakReplies(on) = change {
                // At once, so this reply follows the new setting.
                voice::set_enabled(on);
                if !on {
                    echo.hush();
                }
            }
            if done {
                ui.log(format!("Setting changed by voice: {change:?}"));
                if change.restarts() {
                    // This engine stops for the new one, which says so (main.rs).
                    push_transcript(&mut transcript, raw);
                    continue;
                }
                ui.message(said.clone());
            } else {
                ui.warning(said.clone());
            }
            let _ = speak.send(said);
            telemetry::utterance(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            continue;
        }

        // Pano offered to open windows that closed during its task (truth.rs): a yes opens them.
        if crate::truth::offer_waiting() {
            if let Some(yes) = crate::screen_guard::answer(&raw) {
                ui.user(raw.clone());
                let wins = crate::truth::take_offer();
                let said = if yes { crate::truth::reopen(&wins) } else { "Okay, I'll leave them closed.".to_string() };
                ui.message(said.clone());
                let _ = speak.send(said);
                telemetry::utterance(&raw, "reopen", None);
                push_transcript(&mut transcript, raw);
                continue;
            }
        }
        // "Pano, clear" / "move to the bottom right": the island bar, handled here at once. A
        // move the router recognised but whose spot nothing here could read ("pano move to the
        // …") is out of the way: moving Pano is never a task for the AI.
        let where_answer = asked_where
            .take()
            .filter(|t| t.elapsed() < Duration::from_secs(30))
            .and_then(|_| router::bar_command(&format!("pano move {raw}"), true))
            .filter(|c| *c != crate::ui_state::BarCommand::OutOfTheWay);
        let bar = router::bar_command(&raw, ui.captions().spoke_recently())
            .or(where_answer)
            .or_else(|| (replayed.is_some() && raw.to_lowercase().starts_with("pano move")).then_some(crate::ui_state::BarCommand::OutOfTheWay));
        if let Some(cmd) = bar {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "bar", None);
            let cmd = match cmd {
                crate::ui_state::BarCommand::OutOfTheWay => match away_from_what_is_in_front() {
                    Some(c) => c,
                    None => {
                        // Nothing to go by (no window or pointer could be read): ask.
                        let q = "Where would you like me to go?".to_string();
                        asked_where = Some(Instant::now());
                        ui.message(q.clone());
                        let _ = speak.send(q);
                        push_transcript(&mut transcript, raw);
                        continue;
                    }
                },
                c => c,
            };
            ui.captions().command(cmd);
            ui.log(format!("Bar: {cmd:?}"));
            push_transcript(&mut transcript, raw);
            continue;
        }

        // A move or control of the game showing ("put the red seven on the black eight",
        // "shoot the 3 in the corner"): Pano's own controls, handled here at once.
        if let Some(line) = crate::game_host::voice(&raw) {
            ui.user(raw.clone());
            telemetry::utterance(&raw, "game", None);
            if let Some(line) = line {
                ui.message(line.clone());
                let _ = speak.send(line);
            }
            push_transcript(&mut transcript, raw);
            continue;
        }

        // "Record me playing Minecraft" / "stop recording": training data,
        // handled here without the AI.
        if let Some(cmd) = crate::recorder::voice(&raw, &crate::recorder::titles()) {
            ui.user(raw.clone());
            let said = match cmd {
                crate::recorder::Voice::Start { game } => match crate::recorder::start(&game) {
                    Ok(()) => {
                        let game = if game.is_empty() { "the game".to_string() } else { game };
                        ui.log(format!("Recording training data: {game}."));
                        format!("Recording. Switch to {game} and play, and tell me when you're done.")
                    }
                    Err(e) => format!("{e:#}"),
                },
                crate::recorder::Voice::Stop => {
                    if crate::recorder::is_active() {
                        crate::recorder::stop();
                        ui.log("Recording stopped.");
                        "Recording stopped and saved.".to_string()
                    } else {
                        "Nothing is being recorded.".to_string()
                    }
                }
                crate::recorder::Voice::Pause | crate::recorder::Voice::Resume if !crate::tester::joined() => {
                    "Only the Training Program's recording can be paused, and you haven't joined it.".to_string()
                }
                crate::recorder::Voice::Pause => {
                    crate::tester::set_paused(true);
                    ui.log("Tester recording paused.");
                    "Recording paused. Let me know when you'd like me to go on.".to_string()
                }
                crate::recorder::Voice::Resume => {
                    crate::tester::set_paused(false);
                    ui.log("Tester recording resumed.");
                    "Recording again.".to_string()
                }
            };
            ui.message(said.clone());
            let _ = speak.send(said);
            telemetry::utterance(&raw, "record", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // A timer or alarm ringing: a stop word stops the ring ("okay, stop", "turn it off"), a
        // snooze word rings it again later ("snooze", "five more minutes"). With nothing else to
        // stop, that's all it does; otherwise a stop goes on to stop the rest below.
        if crate::chime::ringing() {
            match crate::clock::ring_word(&raw) {
                Some(crate::clock::RingWord::Snooze(after)) => {
                    if let Some(d) = crate::clock::snooze(after) {
                        ui.user(raw.clone());
                        telemetry::utterance(&raw, "stop", Some("snooze"));
                        push_transcript(&mut transcript, raw);
                        let line = crate::clock::say::snoozed(crate::lang::current().code, d);
                        ui.message(line.clone());
                        transcript.pano(&line);
                        let _ = speak.send(voice::reply(line));
                        continue;
                    }
                }
                Some(crate::clock::RingWord::Stop) if crate::chime::stop_ring() => {
                    ui.log("Stopped the ring.");
                    if (current.is_none() && !echo.speaking()) || !router::is_stop_phrase(&raw) {
                        ui.user(raw.clone());
                        telemetry::utterance(&raw, "stop", Some("timer_ring"));
                        push_transcript(&mut transcript, raw);
                        continue;
                    }
                }
                _ => {}
            }
        }
        // Instant local interrupt: never wait on the network to stop the hands.
        if router::is_stop_phrase(&raw) {
            ui.user(raw.clone());
            // Something was stopped (a task, Pano talking, the metronome): the stop chime says it was.
            let clicks = crate::connectors::metronome::stop();
            if current.is_some() || echo.speaking() || clicks {
                crate::chime::play(crate::chime::Sound::Stopped);
            }
            echo.hush();
            ui.clear_caption();
            if let Some(t) = &current {
                t.cancel.store(true, Ordering::Relaxed);
                ui.log("Stopping the current task.");
                ui.status("Listening");
            }
            telemetry::utterance(&raw, "stop", None);
            push_transcript(&mut transcript, raw);
            continue;
        }

        // "Open Chrome. Open Chrome. Open Chrome." is one request (said again because it seemed
        // unheard, or a speech-recognition loop). Usage data keeps the raw text to spot these.
        let text = router::collapse_repeats(&raw);
        // Pano just asked something: this is very likely the answer, with its choices heard as
        // themselves ("Less do mentally" is "Less do monthly"), and not dropped (answering.rs).
        let answer = crate::answering::open();
        if answer.is_none() {
            if let Some(q) = crate::answering::saying() {
                ui.trace(format!("heard before Pano finished saying \"{q}\": not taken as its answer"));
            }
        }
        let (text, named) = match &answer {
            Some(q) => crate::answering::correct(&text, &crate::answering::options(q)),
            None => (text, false),
        };
        if named && text != router::collapse_repeats(&raw) {
            ui.log(format!("Heard as an answer to \"{}\": \"{text}\"", answer.as_deref().unwrap_or("")));
        }
        ui.user(text.clone());
        if text != raw {
            ui.log(format!("Heard the same words repeated; treating them as one: \"{text}\""));
        }
        // "Why did you close my Chrome?" / "what did you just do?": answered from the record of
        // Pano's last task (truth.rs), with no AI: it can't guess, and no undo picks it up.
        if router::asks_what_pano_did(&text) {
            let answer = crate::truth::what_i_did(&text);
            telemetry::utterance(&raw, "what_i_did", None);
            ui.message(answer.clone());
            push_transcript(&mut transcript, format!("(Pano replied) {answer}"));
            let _ = speak.send(answer);
            continue;
        }
        // About Panoram itself ("what version are you?"): answered here, with no network call.
        if let Some(answer) = crate::about::instant(&text) {
            telemetry::utterance(&raw, "about", None);
            ui.message(answer.clone());
            push_transcript(&mut transcript, format!("(Pano replied) {answer}"));
            let _ = speak.send(answer);
            continue;
        }
        // Projord's updated pages to agree to first: asked by voice; once agreed, what was said
        // is carried out.
        if settings.projord {
            if let Some(a) = crate::account::agreement_needed() {
                let say = |t: &str| {
                    let _ = speak.send(t.to_string());
                };
                match agree_again_by_voice(&ui, &utt_rx, &say, &running, a, None) {
                    Agreed::Yes => {}
                    Agreed::No | Agreed::Off => continue,
                }
            }
        }
        // Projord's AI with its usage used up (the day's or the month's): one line instead of a request that would be
        // refused. Anything already running carries on. With a model on this computer loaded,
        // it quietly takes over what it can (understanding, questions); a task that needs the
        // screen still gets the line (agent.rs).
        if let Some(line) = settings.projord.then(crate::projord::out_now).flatten().filter(|_| settings.simple_local.is_none()) {
            telemetry::utterance(&raw, "out_of_usage", None);
            push_transcript(&mut transcript, text.clone());
            ui.warning(line.clone());
            let _ = speak.send(line);
            continue;
        }
        ui.status("Thinking…");

        let recent: Vec<String> = transcript.lines();
        fragments.retain(|(at, _)| at.elapsed() < FRAGMENT_WINDOW);
        let unfinished: Vec<String> = fragments.iter().map(|(_, s)| s.clone()).collect();
        // The last task goes with this only while it's recent and open, or when asked to carry on.
        let previous = last_task
            .lock()
            .ok()
            .and_then(|g| crate::closed_tasks::carried(g.as_ref(), &text, Instant::now()));
        // A plain command ("open Chrome") goes straight to the agent; only ambiguous speech, or
        // speech that may continue earlier pieces, waits for the router's network call.
        // While a task or automation runs, even a plain command goes to the router: it may be a
        // step the task already covers, or a video's audio, and shouldn't replace the task.
        let busy = current.as_ref().is_some_and(|t| !t.handle.is_finished());
        let fast = if unfinished.is_empty() && !busy {
            router::obvious_command(&text)
        } else {
            None
        };
        let obvious = fast.is_some();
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
        let follow_up = fast.is_some() && !obvious;
        // A command the router on this computer is sure of skips the network router (local_router.rs).
        // Only where the router only gates: the small model on this computer answers talk itself.
        let local_at = Instant::now();
        let sure = (fast.is_none() && replayed.is_none() && router::gates(&settings))
            .then(|| crate::local_router::sure_command(&text, &recent, &unfinished, busy, previous.is_some()))
            .flatten();
        let local_took = local_at.elapsed();
        let fast = fast.or_else(|| sure.map(|_| text.clone()));
        // How the utterance was understood, for (opt-in) usage data.
        let route = match (obvious, follow_up, sure.is_some()) {
            (true, _, _) => "fast",
            (false, true, _) => "follow_up",
            (false, false, true) => "local",
            (false, false, false) => "command",
        };
        // Not counted as something new while the router decides: it may not be for Pano.
        ASKED.store(asked_before, Ordering::Relaxed);
        let routed = Instant::now();
        let mut new_topic = false;
        // The router decides (not a plain command, follow-up or a control phrase going round).
        let by_router = fast.is_none() && replayed.is_none();
        let intent = match fast {
            // The router's phrase for one of Pano's controls that nothing here took after all:
            // what the user said goes to the AI, as it would have without the phrase.
            _ if replayed.is_some() => Ok(Intent::Command(replayed.clone().unwrap_or_default(), false)),
            // The router on this computer said how much work it is and whether the topic changes.
            Some(cmd) if sure.is_some() => {
                let s = sure.unwrap_or(crate::local_router::Sure { quick: true, new_topic: false, chance: 0.0 });
                new_topic = s.new_topic;
                Ok(Intent::Command(cmd, s.quick))
            }
            // Plain commands and short follow-ups are quick by definition.
            Some(cmd) => Ok(Intent::Command(cmd, true)),
            None => router::classify_routed(
                &settings,
                &recent,
                &unfinished,
                &text,
                current.as_ref().map(|t| t.request.as_str()),
                previous.as_ref(),
            )
            .map(|r| {
                new_topic = r.new_topic && !matches!(r.intent, Intent::Ignore | Intent::Stop);
                r.intent
            }),
        };
        crate::latency::routed();
        if let Some(s) = sure {
            ui.trace(format!(
                "decided on this computer in {:.0} ms ({:.0}% sure){}",
                local_took.as_secs_f64() * 1000.0,
                s.chance * 100.0,
                if new_topic { ", a new topic" } else { "" }
            ));
        } else if !obvious && route != "follow_up" {
            ui.trace(format!("router decided in {:.2}s{}", routed.elapsed().as_secs_f32(), if new_topic { ", a new topic" } else { "" }));
        }
        // The first thing said after Pano's own question goes to Pano even when the router would
        // drop it: very likely the answer.
        let intent = match (intent, &answer) {
            (Ok(Intent::Ignore), Some(_)) => {
                ui.log(format!("Taken as the answer to Pano's question: \"{text}\""));
                Ok(Intent::Command(text.clone(), true))
            }
            (i, _) => i,
        };
        // How far the conversation carries is judged by topic (conversation.rs): a new one leaves
        // what came before behind for questions and tasks. Plain commands and follow-ups, which
        // skip the router, carry on the topic.
        if new_topic {
            transcript.new_topic();
        }
        // The conversation on this topic before this utterance, for a question's answer.
        let earlier = transcript.thread();
        push_transcript(&mut transcript, text.clone());

        // Back to what was showing before this utterance, when it didn't start anything new.
        let settle = |ui: &UiHandle, current: &Option<Task>| {
            ui.clear_caption();
            if current.as_ref().is_none_or(|t| t.handle.is_finished()) {
                ui.status("Listening");
            }
        };
        let intent = match intent {
            Ok(i) => i,
            // Projord asked to agree to its updated pages first: asked now; said again after.
            Err(e) if crate::account::is_agreement_needed(&e) => {
                settle(&ui, &current);
                if let Some(a) = crate::account::agreement_needed() {
                    let say = |t: &str| {
                        let _ = speak.send(t.to_string());
                    };
                    if let Agreed::Yes = agree_again_by_voice(&ui, &utt_rx, &say, &running, a, None) {
                        let _ = speak.send("Now, what would you like?".to_string());
                    }
                }
                continue;
            }
            Err(e) if crate::projord::is_out(&e) => {
                telemetry::utterance(&raw, "out_of_usage", None);
                settle(&ui, &current);
                let line = e.to_string();
                ui.warning(line.clone());
                let _ = speak.send(line);
                continue;
            }
            Err(e) => {
                ui.error(format!("Router error: {e:#}"));
                telemetry::utterance(&raw, "router_error", Some(&format!("{e:#}")));
                settle(&ui, &current);
                continue;
            }
        };
        drop(routing);
        // Who decided, for the Training Program's record of what was said (tester/said.rs).
        let router_by = crate::llm::simple_answered_by();
        if by_router {
            crate::tester::said::router(&text, &intent, new_topic, router_by.as_deref());
        }
        if !matches!(intent, Intent::Ignore | Intent::Pano(_)) {
            ASKED.store(asked_before + 1, Ordering::Relaxed);
        }
        let asked_now = ASKED.load(Ordering::Relaxed);

        // The router heard a stop in other words: a ring stops too.
        if matches!(intent, Intent::Stop) && crate::chime::stop_ring() {
            ui.log("Stopped the ring.");
        }

        // A request with one exact answer the computer knows (the time, a date, a sum, a unit,
        // a timer, the battery): answered here with no AI call, but only when the whole request
        // is understood (exact/). Anything more goes on to the AI as before.
        let exact = match &intent {
            Intent::Command(request, _) if replayed.is_none() => Some(request.as_str()),
            Intent::Question(q) if replayed.is_none() => Some(q.text.as_str()),
            _ => None,
        };
        let pano_last = recent.last().and_then(|l| l.strip_prefix(crate::conversation::PANO));
        if let Some((ask, answer)) = exact.and_then(|rewritten| crate::exact::try_answer(&text, Some(rewritten), pano_last)) {
            telemetry::utterance(&raw, "exact", Some(ask.kind()));
            let said_id = crate::tester::said::last();
            fragments.clear();
            settle(&ui, &current);
            if let crate::exact::Then::StartTimer(total) = answer.then {
                crate::clock::timer::start(total, crate::lang::current().code, None);
            }
            crate::tester::said::reply(said_id, &answer.text, Some(crate::actor::RULE));
            ui.message(answer.text.clone());
            transcript.pano(&answer.text);
            let _ = speak.send(voice::reply(answer.text));
            continue;
        }

        match intent {
            Intent::Ignore => {
                ui.log(format!("Not for me (yet): \"{text}\""));
                // Heard but not for Pano: it doesn't keep the conversation going (conversation.rs).
                transcript.aside_last();
                telemetry::utterance(&raw, "ignore", None);
                settle(&ui, &current);
                fragments.push_back((Instant::now(), text.clone()));
                while fragments.len() > MAX_FRAGMENTS {
                    fragments.pop_front();
                }
            }
            Intent::Chat(reply) => {
                // Said to Pano, not a task: answer, and leave whatever is running alone.
                let reply = match crate::projord::take_switch_line() {
                    Some(line) => format!("{line} {reply}"),
                    None => reply,
                };
                telemetry::utterance(&raw, "chat", None);
                let said_id = crate::tester::said::last();
                fragments.clear();
                settle(&ui, &current);
                // They spoke again while this was worked out (asked again, or something else):
                // that gets the answer, and this one is neither shown nor said.
                if stale(asked_now, ASKED.load(Ordering::Relaxed), !utt_rx.is_empty()) {
                    ui.log("Skipped a reply: you said something newer while it was worked out.");
                    continue;
                }
                crate::tester::said::reply(said_id, &reply, router_by.as_deref());
                ui.message(reply.clone());
                push_transcript(&mut transcript, format!("(Pano replied) {reply}"));
                let _ = speak.send(voice::reply(reply));
            }
            Intent::Question(mut q) => {
                // Answered in the background like a chat reply: a running task carries on.
                telemetry::utterance(&raw, "question", None);
                let said_id = crate::tester::said::last();
                fragments.clear();
                settle(&ui, &current);
                // What was said just before, so a follow-up ("what type?") is about it.
                q.context = crate::conversation::for_answer(&earlier);
                let (ui, speak, settings) = (ui.clone(), speak.clone(), settings.clone());
                let said = transcript.clone();
                let _ = std::thread::Builder::new().name("question".into()).spawn(move || {
                    let _busy = ui.busy();
                    if q.web && settings.provider != crate::config::Provider::Local {
                        ui.caption("Searching the web");
                    }
                    match crate::ask::answer_with_sources(&settings, &q) {
                        // Something newer was asked while this was looked up: that's answered instead.
                        Ok(_) if stale(asked_now, ASKED.load(Ordering::Relaxed), false) => {
                            ui.log("Skipped an answer: you asked something newer while it was looked up.");
                        }
                        Ok((a, sources, links)) => {
                            // The first time it moved from their own key to Projord's AI: said once, first.
                            let a = match crate::projord::take_switch_line() {
                                Some(line) => format!("{line} {a}"),
                                None => a,
                            };
                            // A searched answer starts with its sites' icons (part P).
                            ui.message_from_linked(a.clone(), sources, links);
                            // Only the answer shown goes into the conversation.
                            said.pano(&a);
                            crate::tester::said::reply(said_id, &a, crate::tester::said::sure_answerer(&settings).as_deref());
                            let _ = speak.send(voice::reply(a));
                        }
                        Err(e) if crate::projord::is_out(&e) => {
                            let line = crate::projord::out_now().unwrap_or_else(|| crate::projord::out_line(None));
                            ui.warning(line.clone());
                            let _ = speak.send(line);
                        }
                        Err(e) => ui.error(format!("Couldn't answer that: {e:#}")),
                    }
                });
            }
            // One of Pano's own controls in other words ("could you quit talking out loud"): the
            // router's phrase for it goes back through the phrases above, next time round.
            Intent::Pano(phrase) => {
                ui.log(format!("Understood as \"{phrase}\"."));
                settle(&ui, &current);
                replay = Some(text.clone());
                handed_back = Some(ears::Heard::said_now(phrase));
            }
            Intent::Name(n, part) => {
                telemetry::utterance("(about the user's name)", "name", None);
                settle(&ui, &current);
                change_name(&ui, &speak, n, part);
            }
            Intent::Training(what) => {
                use crate::training_voice as tv;
                telemetry::utterance(&raw, "training", None);
                settle(&ui, &current);
                let member = crate::tester::joined();
                let said = match what.as_str() {
                    "start" if member && crate::tester::terms_current() => crate::training_voice::ALREADY.to_string(),
                    "start" if crate::tester::unsupported().is_some() => crate::tester::unsupported().unwrap_or_default().to_string(),
                    "start" if !tv::open_here() => tv::NOT_HERE.to_string(),
                    "start" => {
                        let say = |text: &str| {
                            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                        };
                        handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
                        continue;
                    }
                    "stop" if member => tv::LEAVE_QUESTION.to_string(),
                    "stop" => tv::NOT_JOINED.to_string(),
                    _ => tv::status(),
                };
                ui.message(said.clone());
                if said == tv::LEAVE_QUESTION {
                    pending_leave = waiting_for_yes(&ui);
                }
                let _ = speak.send(said.replace('\u{2022}', ""));
            }
            Intent::Stop => {
                telemetry::utterance(&raw, "stop", None);
                settle(&ui, &current);
                let clicks = crate::connectors::metronome::stop();
                if clicks || current.as_ref().is_some_and(|t| !t.handle.is_finished()) {
                    crate::chime::play(crate::chime::Sound::Stopped);
                }
                if let Some(t) = &current {
                    t.cancel.store(true, Ordering::Relaxed);
                    ui.log("Stopping the task.");
                }
            }
            // The router read this as a closed task (stopped or replaced) starting again, but
            // the person didn't ask for it: dropped. A click heard as "Click." restarted a
            // stopped task twice (Dec 23, 2026).
            Intent::Command(request, _)
                if replayed.is_none()
                    && closed.lock().ok().and_then(|c| c.restarts(&request, &text)).is_some() =>
            {
                ui.log(format!("Not starting a stopped task again: \"{text}\" didn't ask for it (understood as \"{request}\")."));
                telemetry::utterance(&raw, "closed_task", Some(&request));
                settle(&ui, &current);
                transcript.aside_last();
            }
            Intent::Command(mut request, quick) => {
                // With the free model chosen, only questions and one-step commands stay on it;
                // the rest goes to a stronger model, or Pano says it can't yet (free_split.rs).
                let cfg = crate::config::Config::load();
                let free = cfg.free_model_chosen() && settings.provider == crate::config::Provider::Local && !settings.projord;
                let key = cfg.task_key().filter(|_| free);
                let doer = crate::free_split::decide(free, key.is_some(), crate::account::is_signed_in(), crate::free_split::simple(&request));
                let task_settings = match doer {
                    crate::free_split::Doer::Here => settings.clone(),
                    crate::free_split::Doer::OwnKey => key.unwrap_or_else(|| settings.clone()),
                    crate::free_split::Doer::Projord => crate::projord::fallback_settings(&settings),
                    crate::free_split::Doer::NotOnFree => {
                        telemetry::utterance(&raw, "free_limit", Some(&request));
                        fragments.clear();
                        settle(&ui, &current);
                        let line = crate::free_split::NOT_ON_FREE.to_string();
                        ui.log(format!("Not on the free model: {request}"));
                        ui.message(line.clone());
                        push_transcript(&mut transcript, format!("(Pano replied) {line}"));
                        let _ = speak.send(line);
                        continue;
                    }
                };
                if doer != crate::free_split::Doer::Here {
                    ui.trace(format!("free model: this goes to {}", if doer == crate::free_split::Doer::OwnKey { "the AI key" } else { "Projord's AI" }));
                }
                // Busy until this task finishes (the guard moves into its thread).
                let task_busy = ui.busy();
                // A task starting closes Pano's open question (answering.rs).
                crate::answering::close();
                // What the person asked, as said (recordings keep it with the steps: actor.rs).
                let asked_for = request.clone();
                telemetry::utterance(&raw, route, Some(&request));
                let said_id = crate::tester::said::last();
                // Asked to play something (in their words or the router's): the bar's player shows it once
                // it starts (media.rs).
                crate::media::show_when_it_plays(&format!("{raw} {asked_for}"));
                fragments.clear();
                last_command_at = Some(Instant::now());
                // You talked over Panoram with a new request: stop speaking and get to it.
                echo.hush();
                // A new command while busy is a correction or a change of plan: stop the old task.
                if let Some(old) = current.take() {
                    if !old.handle.is_finished() {
                        old.interrupted.store(true, Ordering::Relaxed);
                        old.cancel.store(true, Ordering::Relaxed);
                        request = format!(
                            "{request}\n(This interrupts the task you were doing: \"{}\". Check the screen for where it was left.)",
                            old.request
                        );
                        // Its typing, held keys, drawing and screen waits stop at once (hands.rs),
                        // and the new task starts only once the old one has let go of the mouse
                        // and keyboard, so their steps never interleave. A task stuck past 10 s
                        // (an AI call that won't end) can no longer act, so the new one goes ahead.
                        crate::hands::stop_input();
                        let deadline = Instant::now() + Duration::from_secs(10);
                        while !old.handle.is_finished() && Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        if !old.handle.is_finished() {
                            ui.log("The task before this one hadn't finished stopping after 10 s; its input is stopped.");
                        }
                    }
                }
                ui.log(format!("On it: {request}"));

                let cancel = Arc::new(AtomicBool::new(false));
                if let Ok(mut c) = current_cancel.lock() {
                    *c = Some(cancel.clone());
                }
                // Your own key press or click stops it (you're taking over).
                crate::takeover::task_started(&cancel);
                let ctx = AgentCtx {
                    free_limits: free && doer == crate::free_split::Doer::Here,
                    settings: task_settings,
                    eyes: eyes.clone(),
                    cancel: cancel.clone(),
                    ui: ui.clone(),
                    speak: speak.clone(),
                    pointer: pointer.clone(),
                };
                let handoff = Handoff {
                    source: TriggerSource::AudioCommand,
                    request: request.clone(),
                    quick,
                    transcript: transcript.thread(),
                    // A new topic doesn't follow on from the last task either, nor does anything
                    // once that task is old or closed (closed_tasks.rs `carried`).
                    previous_task: previous.filter(|_| !new_topic),
                };
                // The task's reply joins the conversation, so what's said next can follow on from it.
                let said = transcript.clone();
                let last = last_task.clone();
                let closed2 = closed.clone();
                let ui2 = ui.clone();
                let req2 = request.clone();
                let interrupted = Arc::new(AtomicBool::new(false));
                let interrupted2 = interrupted.clone();
                let handle = std::thread::Builder::new()
                    .name("task".into())
                    .spawn(move || {
                        let _busy = task_busy;
                        let started = Instant::now();
                        let task_id = crate::actor::task_begin(&asked_for, None);
                        crate::tester::said::task(said_id, task_id);
                        let mut report = agent::run_task(&ctx, handoff);
                        let took_over = crate::takeover::task_ended(&ctx.cancel);
                        let outcome = if took_over {
                            "taken_over"
                        } else if interrupted2.load(Ordering::Relaxed) {
                            "interrupted"
                        } else {
                            report.outcome
                        };
                        crate::actor::task_end(task_id, outcome);
                        if took_over {
                            // Said so, and noted for a later "keep going".
                            report.summary = format!(
                                "{} (Stopped because the user pressed a key or clicked, taking over the keyboard and mouse; they may have changed things since.)",
                                report.summary
                            );
                            ui2.log("You took over: the task stopped.");
                            ui2.message("Stopped: you took over. I can pick up where I left off whenever you like.");
                            ui2.status("Listening");
                        }
                        // A long task's end, after its reply (or alone, with spoken replies off):
                        // the person may have looked away.
                        if outcome == "done" && report.actions > 0 && (started.elapsed() >= LONG_TASK || !voice::enabled()) {
                            crate::chime::after_speech(crate::chime::Sound::TaskFinished, voice::enabled());
                        }
                        if matches!(outcome, "done" | "repeated") && report.actions > 0 {
                            TASKS_DONE.fetch_add(1, Ordering::Relaxed);
                            if let Ok(mut l) = LAST_DONE.lock() {
                                *l = Some(Instant::now());
                            }
                        }
                        telemetry::task(
                            &req2,
                            outcome,
                            &report.summary,
                            started.elapsed(),
                            report.actions,
                            report.failed_actions,
                        );
                        crate::tester::said::task_steps(said_id, report.actions, report.failed_actions);
                        if matches!(outcome, "done" | "repeated" | "autoplayed" | "too_many_steps" | "free_limit") {
                            said.pano(&report.summary);
                            crate::tester::said::task_reply(said_id, &report.summary);
                        }
                        // Stopped by the person (voice, Esc, a click or a key) or replaced by a newer
                        // request: closed, in the conversation too.
                        let was_closed = took_over || ctx.cancel.load(Ordering::Relaxed);
                        if was_closed {
                            if let Ok(mut c) = closed2.lock() {
                                c.push(&req2);
                            }
                            said.stopped(&req2);
                        }
                        if let Ok(mut l) = last.lock() {
                            *l = Some(crate::closed_tasks::LastTask {
                                request: req2,
                                summary: report.summary,
                                ended: Instant::now(),
                                closed: was_closed,
                            });
                        }
                        if !ctx.cancel.load(Ordering::Relaxed) {
                            ui2.status("Listening");
                        }
                    })
                    .expect("spawn task");
                current = Some(Task {
                    handle,
                    cancel,
                    interrupted,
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

/// A task that took this long gets the "done" chime after its reply.
const LONG_TASK: Duration = Duration::from_secs(10);

/// Counts what the user asks. An answer worked out in the background (a question) is shown and
/// said only if nothing newer was asked meanwhile, so only the newest answer is heard.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// Whether a reply worked out while the user went on talking should be dropped: they asked
/// something newer (`now` isn't what it was when this was asked) or are already waiting to be
/// heard again (`waiting`).
fn stale(asked: u64, now: u64, waiting: bool) -> bool {
    asked != now || waiting
}

/// A question waiting for a spoken yes, and how many lines Pano had shown when it asked
/// (ui_state.rs `said_count`).
#[derive(Clone, Copy)]
struct Asked(u64);

/// Marks the question just shown as waiting for its answer.
fn waiting_for_yes(ui: &UiHandle) -> Option<Asked> {
    Some(Asked(ui.said_count()))
}

/// Whether a waiting question is still the last thing Pano said, so what was just heard answers
/// it. No clock: it stays open until the next thing said, or until Pano says something else.
fn still_open(q: Option<Asked>, ui: &UiHandle) -> bool {
    q.is_some_and(|q| q.0 == ui.said_count())
}

/// The conversation goes on in `lang`, the language the latest sentence was said in: Pano's
/// voice in it is fetched the first time (a moment's download) and loaded. When it can't be had,
/// the conversation stays in its language.
fn follow_language(lang: &'static crate::lang::Language, ui: &UiHandle) {
    if lang.code == crate::lang::current().code {
        crate::lang::heard(lang);
        return;
    }
    if lang.code != "en" {
        let status = |s: String| ui.caption(s);
        let ready = crate::voices::ensure_pack(lang.code, &status)
            .map_err(|e| format!("{e:#}"))
            .and_then(|_| voice::model(&status).and_then(|m| m.add_language(lang.code).map(|_| ()).map_err(|e| format!("{e:#}"))));
        if let Err(e) = ready {
            ui.log(format!("Heard {}, but its voice couldn't be had, so I'm staying in {}: {e}", lang.english_name, crate::lang::current().english_name));
            crate::lang::heard(crate::lang::current());
            return;
        }
    }
    ui.log(format!("Heard {}: answering in it.", lang.english_name));
    crate::lang::heard(lang);
}

fn push_transcript(t: &mut crate::conversation::Recent, text: String) {
    t.push(text);
}

/// Pano's own controls, which work in every step, with or without an AI connected: moving or
/// clearing the bar, spoken replies on or off, its voices and the old computer voice, and
/// questions about Panoram itself. True when `text` was one of them (done and answered here).
fn base_command(ui: &UiHandle, text: &str, say: &dyn Fn(&str)) -> bool {
    use crate::ui_state::BarCommand;
    let reply = |line: &str| {
        ui.message(line.to_string());
        say(line);
    };
    if let Some(cmd) = router::bar_command(text, true) {
        ui.user(text.to_string());
        let cmd = match cmd {
            BarCommand::OutOfTheWay => away_from_what_is_in_front().unwrap_or(BarCommand::OutOfTheWay),
            c => c,
        };
        ui.captions().command(cmd);
        ui.log(format!("Bar: {cmd:?}"));
        return true;
    }
    if let Some(on) = router::voice_toggle(text) {
        ui.user(text.to_string());
        voice::set_enabled(on);
        ui.log(if on { "Voice replies turned on by voice." } else { "Voice replies turned off by voice." });
        if on {
            reply("Voice replies are on.");
        } else {
            ui.message("Voice replies off");
        }
        return true;
    }
    if let Some(v) = crate::voices::asks_switch(text) {
        ui.user(text.to_string());
        voice::set_voice(v.id);
        voice::set_old_computer(false);
        ui.log(format!("Voice changed by voice to {}.", v.id));
        reply(&format!("Okay. This is {}, {}.", v.name, v.who));
        return true;
    }
    if let Some(on) = crate::daisy::asks_old_voice(text) {
        ui.user(text.to_string());
        voice::set_old_computer(on);
        reply(crate::daisy::old_voice_line(text, on));
        return true;
    }
    if let Some(answer) = crate::about::instant(text) {
        ui.user(text.to_string());
        reply(&answer);
        return true;
    }
    false
}

/// The bar's move out of the way of the window in front and the pointer, in the bar's pixels.
/// None when neither can be read.
fn away_from_what_is_in_front() -> Option<crate::ui_state::BarCommand> {
    if !crate::input_gate::allowed() {
        return None;
    }
    use enigo::Mouse;
    let ipp = crate::screen::input_per_pixel();
    let px = |v: i32| (v as f64 / ipp).round() as i32;
    // xcap's window places are in input units on a Mac (points) and pixels elsewhere.
    let avoid = crate::desktop::front_rect().map(|r| if cfg!(target_os = "macos") { r.map(px) } else { r });
    let pointer = enigo::Enigo::new(&enigo::Settings::default()).ok().and_then(|e| e.location().ok()).map(|(x, y)| (px(x), px(y)));
    (avoid.is_some() || pointer.is_some()).then_some(crate::ui_state::BarCommand::Away { avoid, pointer })
}

#[cfg(test)]
mod tests {
    use super::stale;

    /// Owner's log, Dec 23, 2026: "I agree" said 2:01 after the Training Program question was
    /// queued was dropped, because the two minutes ran from the queueing, not from when Pano's
    /// voice had finished the half-minute question. The wait now starts when the voice is quiet.
    #[test]
    fn the_wait_for_an_answer_starts_when_pano_is_quiet() {
        use std::time::Duration;
        let mut w = super::AnswerWait::new();
        assert!(!w.over(Duration::from_secs(120)), "just asked");
        std::thread::sleep(Duration::from_millis(30));
        assert!(w.over(Duration::from_millis(20)), "quiet for longer than the limit");
        assert!(!super::AnswerWait::new().over(Duration::from_millis(20)), "a new question starts over");
    }

    /// The owner's log: five minutes of a conversation in the room during setup, each bit answered
    /// with the same line. Now: answered once, then quiet, then Pano turns off.
    #[test]
    fn talk_not_to_pano_is_answered_once_then_turns_it_off() {
        use super::{Chatter, ChatterCount};
        let mut c = ChatterCount::new(true);
        assert_eq!(c.heard(false), Chatter::Answer);
        for _ in 0..3 {
            assert_eq!(c.heard(false), Chatter::Quiet);
        }
        assert_eq!(c.heard(false), Chatter::TurnOff);
        // A real answer in between starts it over.
        let mut c = ChatterCount::new(true);
        for _ in 0..4 {
            c.heard(false);
        }
        assert_eq!(c.heard(true), Chatter::Answer);
        assert_eq!(c.heard(false), Chatter::Answer);
        // Waiting for the sign-in, it never turns off.
        let mut s = ChatterCount::new(false);
        for _ in 0..20 {
            assert_ne!(s.heard(false), Chatter::TurnOff);
        }
    }

    /// "How's it going?" said again while the first was still being answered: the first answer
    /// is dropped, so only the newest is shown and said.
    #[test]
    fn newer_requests_drop_older_answers() {
        // Nothing new since it was asked: shown and said.
        assert!(!stale(4, 4, false));
        // Asked again (still waiting to be routed), or something newer already handled.
        assert!(stale(4, 4, true));
        assert!(stale(4, 5, false));
    }
}
