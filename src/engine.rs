//! Orchestrator: starts the three tiers, routes each utterance, and runs each task in a lane of
//! its own beside the others (plan AA, lanes.rs), where only one lane at a time holds the mouse
//! and keyboard.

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
use setup::{agree_again_by_voice, agree_by_voice, agreement_unasked, learn_name_sound, name_by_voice, offer_training, sign_in_by_voice, voice_print_by_voice, AgreeUnasked, Agreed, SignedIn, NOTHING_TO_AGREE};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

mod local;
mod setup;

/// Set when one of Pano's questions (renaming, agreeing again) heard a turn-off phrase: Panoram
/// goes to sleep, as it does from the conversation ([`Engine::went_to_sleep`]). Cleared at each start.
static SLEEP_ASKED: AtomicBool = AtomicBool::new(false);

/// How long an ignored, possibly unfinished utterance can still be joined to what's said next.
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
    /// Why it turned itself off: "Escape pressed", or the words that turned it off.
    off_reason: Arc<Mutex<String>>,
    /// It stopped because "go to sleep" was said (part K, sleep.rs), not to turn off.
    asleep: Arc<AtomicBool>,
}

/// A running task: one lane (lanes.rs). Its cancel switch lives in the lane list, where "stop",
/// Esc and `task_stop` reach it.
struct Task {
    handle: JoinHandle<()>,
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
        let engine = Engine {
            meter: voice_meter.clone(),
            handing_over: AtomicBool::new(false),
            _overlay: overlay.clone(),
            pointer: pointer.clone(),
            running: running.clone(),
            off_reason: Arc::new(Mutex::new("turned off".into())),
            asleep: Arc::new(AtomicBool::new(false)),
        };
        let off_reason = engine.off_reason.clone();
        let asleep = engine.asleep.clone();

        // Escape, pressed anywhere while Pano is acting, stops every task mid-action, as "stop"
        // does (hotkey.rs); Panoram stays on.
        {
            let ui = ui.clone();
            crate::hotkey::watch_escape(running.clone(), move || {
                if crate::lanes::stop_all() > 0 {
                    crate::chime::play(crate::chime::Sound::Stopped);
                }
                ui.log("Escape pressed: stopping every task.");
                // The metronome stops with it, as with "stop".
                crate::connectors::metronome::stop();
            });
        }

        std::thread::Builder::new()
            .name("controller".into())
            .spawn(move || controller(settings, ui, running, voice_meter, pointer, off_reason, greeting, first, asleep))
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
        // What waits for a line to be said, or for a task, ends now (engine/setup.rs, eyes.rs).
        crate::voice::SPEECH.notify();
        crate::actor::TASKS_CHANGED.notify();
        crate::lanes::stop_all();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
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

/// Whether a Training Program member has new Training Terms to be asked about: once each launch
/// until they answer yes or no ("not now" asks again next launch; owner, Dec 30, 2026).
fn renewal_due() -> bool {
    crate::tester::unsupported().is_none()
        && crate::tester::joined()
        && !crate::tester::terms_current()
        && !OFFERED.load(Ordering::Relaxed)
}

/// Pano's hello when Panoram opens, new each time, once the intro has settled. The line is asked
/// for while the intro plays, and the bubble stays up until it's said: before, the bubble shrank
/// away after the intro and came back a second later with the hello (owner, Dec 25, 2026).
fn hello(ui: &UiHandle, speak: &voice::Speak, settings: &RunSettings) {
    let (ui, speak, settings) = (ui.clone(), speak.clone(), settings.clone());
    let _ = std::thread::Builder::new().name("greet".into()).spawn(move || {
        let asked = std::thread::Builder::new().name("greet-line".into()).spawn(move || crate::greet::line(&settings));
        crate::overlay::wait_for_intro();
        let _up = ui.busy();
        match asked.ok().and_then(|a| a.join().ok()).flatten() {
            Some(g) => {
                ui.message(g.clone());
                let _ = speak.send(format!("{}{}", voice::ALWAYS, g));
            }
            None => ui.log("No hello this time: the AI didn't give a usable line."),
        }
    });
}

fn controller(
    settings: RunSettings,
    ui: UiHandle,
    running: Arc<AtomicBool>,
    voice_meter: Arc<VoiceMeter>,
    pointer: Arc<Pointer>,
    off_reason: Arc<Mutex<String>>,
    greeting: Option<String>,
    mut first: Option<ears::Heard>,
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
    match &settings.own {
        // The person's own AI (own_ai.rs): Projord's relay isn't used, and nothing counts against
        // the account's usage.
        Some(own) => {
            ui.log(format!("Started · own AI: {} ({}) · router: this computer's, then that AI", own.kind.name(), settings.model));
            if own.kind == crate::own_ai::Kind::Local {
                // Ollama or LM Studio started again if Panoram started it before (local.rs).
                if let Some(p) = crate::config::Config::load().local_ai {
                    let _ = std::thread::Builder::new().name("local model".into()).spawn(move || crate::local::ensure_started(&p));
                }
            } else {
                crate::llm::set_endpoint(&format!("{}/models", own.base));
            }
        }
        None => {
            ui.log(format!("Started · Projord AI ({}) · router: this computer's, then Projord AI", settings.model));
            crate::llm::set_endpoint(&crate::projord::relay_url());
        }
    }
    // An account this computer made before the person signed in to their own joins it.
    std::thread::spawn(|| {
        crate::one_account::at_start();
        crate::account::join_this_computer();
    });
    // Projord's server keeps its card up while this conversation is open; going to sleep or being
    // turned off ends this function and tells it the conversation closed (projord/route.rs).
    let _conversation = crate::projord::ConversationGuard::new("Pano stopped listening");
    if settings.projord {
        crate::projord::warm_if_cold("Panoram started listening");
    }
    // Projord's AI: the ring shows what's left of the usage, asked for once now so it's right
    // from the start; each answer updates it after.
    crate::projord::set_active(settings.projord, Some(ui.clone()));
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
    // Safe listening for other apps' sound (safe_listening/apps.rs): what it lowered goes back
    // when this stops.
    crate::safe_listening::apps::watch(running.clone());
    crate::usage_notice::set_voice(&ui, &speak);
    crate::keys::set_voice(&ui, &speak);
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
    // Never asked what to call them (set up before this was asked): ask now, once.
    if !crate::profile::name_asked() && crate::agreement::accepted() {
        let say = |text: &str| {
            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
        };
        name_by_voice(&ui, &utt_rx, &say, &running);
    } else if let Some(g) = greeting {
        // Just after agreeing to the terms: new Training Terms come first, then the friendly
        // hand-off, said aloud like the notice was (owner, Dec 30, 2026: the hand-off ended on
        // "What can I help with?" and the Training Terms followed it).
        if renewal_due() && first.is_none() {
            let say = |text: &str| {
                let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
            };
            first = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, false);
        }
        if first.is_none() {
            ui.message(g.clone());
            let _ = speak.send(format!("{}{}", voice::ALWAYS, g));
        }
    } else if crate::greet::take_on_open() {
        if renewal_due() && first.is_none() {
            // Panoram just opened with new Training Terms to agree to: the question comes first,
            // and the hello only once it's answered, so nothing is said over the time to answer
            // (owner, Dec 30, 2026: legal questions come before anything else Pano says).
            // Something else said instead of an answer is handled as usual, with no hello.
            crate::overlay::wait_for_intro();
            let say = |text: &str| {
                let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
            };
            first = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, false);
            if first.is_none() {
                hello(&ui, &speak, &settings);
            }
        } else {
            hello(&ui, &speak, &settings);
        }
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
    // What the phrases handled on this computer keep between turns (engine/local.rs). Woken by
    // name with a request ("Pano, open Chrome", part K): handled first.
    let mut state = local::State { handed_back: first, ..Default::default() };
    // What was actually said, when `handed_back` is the router's phrase for one of Pano's own
    // controls (router.rs "pano"). If no phrase here takes it, those words go to the AI as a task.
    let mut replay: Option<String> = None;
    // Woken by name with a request: that request named Pano, so it's said to Pano whatever the
    // routers make of it, and it stops a ring (`attention`).
    let mut by_name = state.handed_back.is_some();

    // The recent conversation (conversation.rs), for the router and question answers. It ends
    // with this loop: when Panoram stops or goes to sleep.
    let mut transcript = crate::conversation::Recent::default();
    crate::conversation::set_current(&transcript);
    // Saved tasks' triggers start listening, once (saved.rs).
    crate::saved::start(ui.clone(), speak.clone());
    // The audio of the last thing said, for learning how a name sounds from it (own_words.rs).
    let mut last_audio: Vec<f32> = vec![];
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
    // The tasks running side by side, one lane each (plan AA), oldest first.
    let mut tasks: Vec<Task> = Vec::new();
    // The last request that started an answer or a task, while the person may still carry it on
    // (plan AC, give_way.rs).
    let mut open: Option<crate::give_way::Open> = None;
    // The last piece taken as not for Pano, which the next piece may carry on (give_way.rs).
    let mut held: Option<crate::give_way::Open> = None;
    // When the last command was given, for short follow-ups like "a little more".
    let mut last_command_at: Option<Instant> = None;
    // When Pano last said the account isn't ready: said at most once a minute.
    let mut said_no_account: Option<Instant> = None;
    // For the router on this computer's signals (local_router.rs `Signals`): when another voice
    // was last heard, and how loud the person usually speaks to Pano (dB, a running average).
    let mut other_voice_at: Option<Instant> = None;
    let mut usual_db: Option<f32> = None;
    // The person's usual pitch, from their own voice (plan Z): the pitch signal compares against it.
    let mut usual_pitch = crate::local_router::UsualPitch::default();
    // From here each sentence is answered in the language it was said in (lang/mod.rs).
    crate::lang::follow(true);
    while running.load(Ordering::Relaxed) {
        let (next, replayed) = match state.handed_back.take() {
            Some(h) => (Ok(h), replay.take()),
            None => (utt_rx.recv_timeout(Duration::from_millis(200)), None),
        };
        let woke_named = std::mem::take(&mut by_name);
        // The router's phrase isn't what the user said: the chat keeps their own words.
        ui.skip_next_user(replayed.is_some());
        // Something new was said: an earlier router decision belongs to nothing (tester/said.rs).
        if replayed.is_none() {
            crate::tester::said::forget_routed();
        }
        // Whisper was sure these were words, and they didn't start while Pano was talking: the
        // user's own voice, which alone can answer "Should I place the order?" (screen_guard.rs).
        let (raw, sure, heard_sig, unclear, spoke_until, heard_mine, rang) = match next {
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
                if h.mine == Some(false) {
                    other_voice_at = Some(Instant::now());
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
                // Agreeing never counts over Pano's voice (ears.rs talked_over; screen_guard::hear's `sure`).
                let sure = !h.doubtful && h.mine != Some(false) && !h.over_pano;
                // Pano answers in the language this was said in (lang/mod.rs).
                if let Some(l) = h.lang {
                    follow_language(l, &ui);
                }
                // What the router on this computer reads beside the words (plan Z), from this
                // computer only. Only the person's own voice keeps the usual loudness up to date.
                let (loudness, db) = crate::local_router::loudness(&h.audio, usual_db);
                let (pitch, st) = crate::local_router::pitch(&h.audio, &usual_pitch);
                if h.mine != Some(false) && !h.over_pano {
                    if let Some(db) = db {
                        usual_db = Some(usual_db.map_or(db, |u| u * 0.9 + db * 0.1));
                    }
                    if let Some(st) = st {
                        usual_pitch.add(st);
                    }
                }
                let since_pano = [echo.quiet_for(), last_command_at.map(|t| t.elapsed())].into_iter().flatten().min();
                // One of Pano's timers or alarms ringing as this was said: both routers read it,
                // and it stops once what was said is taken as said to Pano (`attention`).
                let rang = crate::clock::ringing();
                let sig = crate::local_router::Signals {
                    voice: h.mine,
                    other_recent: other_voice_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) && h.mine != Some(false),
                    computer_sound: h.computer_sound,
                    since_pano_s: since_pano.map(|d| d.as_secs_f32()),
                    loudness,
                    ring: rang.as_ref().map(crate::local_router::Ring::of),
                    talked_over: h.talked_over,
                    pitch,
                };
                // How the person says their words, from their own clear voice (plan Y, step 1; phones/):
                // never over Pano, the computer's own sound or another voice. English, as the guide is.
                let english = h.lang.map_or(crate::lang::is_english(), |l| l.code == "en");
                if sure && h.mine != Some(false) && h.computer_sound != Some(true) && english && h.audio.len() <= crate::phones::MAX_SAMPLES {
                    crate::phones::learn_from(h.audio.clone(), h.text.clone());
                }
                last_audio = h.audio;
                // Kept with the sentence for members whose Training Terms list them (tester/said.rs).
                crate::tester::said::signals(&sig);
                // Its pause clips wait for its words (tester/turn_clips.rs).
                crate::tester::turn_clips::heard(h.timing.spoke_until, h.mine);
                let unclear = crate::ears::too_doubtful(h.unsure_lang, h.over_pano, h.doubtful);
                (h.text, sure, sig, unclear, h.timing.spoke_until, h.mine, rang)
            }
            Err(RecvTimeoutError::Timeout) => {
                let before = tasks.len();
                tasks.retain(|t| !t.handle.is_finished());
                if before > 0 && tasks.is_empty() {
                    ui.status("Listening");
                }
                // The main model asked to start joining the Training Program (its tool,
                // training_voice.rs): the notice, once its reply is done.
                if tasks.is_empty() && !echo.speaking() && crate::training_voice::take_join_request() {
                    let say = |text: &str| {
                        let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                    };
                    state.handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
                    last_heard = Instant::now();
                    continue;
                }
                // The training question: after a task or two went well (training_moment), quiet
                // for a while, nothing running, Pano not talking, and another program in front.
                let idle = tasks.is_empty() && last_heard.elapsed() > Duration::from_secs(8) && !echo.speaking();
                if idle && training_check.elapsed() > Duration::from_secs(2) {
                    training_check = Instant::now();
                    let member = crate::tester::joined();
                    // A member is asked again, once, when the Training Terms change.
                    let ask_now = if member {
                        renewal_due()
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
                            state.handed_back = offer_training(&ui, &utt_rx, &say, &running, Some(app), lead_in, false);
                            last_heard = Instant::now();
                        }
                    }
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        last_heard = Instant::now();
        // The piece before this one, if it was taken as not for Pano: only this one can carry it on.
        let held_piece = if replayed.is_none() { held.take() } else { None };
        // Something new was said: answers still being worked out for earlier ones give way. The
        // router says below whether it's for Pano at all.
        let mut asked_before = ASKED.fetch_add(1, Ordering::Relaxed);
        // Never let a {name} the user said reach the AI as if Pano wrote it (profile.rs).
        let raw = crate::profile::strip_marker(&raw);
        // Renamed (name.rs): the new name said to Pano reads as "Pano" from here on.
        // This is the next thing said: it answers a question waiting for a yes, or closes it.
        let answers_delete = still_open(state.pending_delete.take(), &ui);
        let answers_forget = still_open(state.pending_forget.take(), &ui);
        let answers_leave = still_open(state.pending_leave.take(), &ui);
        // Working on what was heard: keeps the bubble up and "Thinking…" showing while routing.
        let routing = ui.busy();

        tasks.retain(|t| !t.handle.is_finished());

        // Going to sleep, Pano's own controls, answers to its yes-or-no questions and requests
        // with set phrases, handled on this computer before the router (engine/local.rs).
        let said = local::Said { raw: &raw, audio: &last_audio, sure, replayed: replayed.is_some(), answers_delete, answers_forget, answers_leave };
        let mut here = local::Local {
            ui: &ui,
            speak: &speak,
            echo: &echo,
            running: &running,
            rx: &utt_rx,
            asleep: &asleep,
            off_reason: &off_reason,
            busy: !tasks.is_empty(),
            transcript: &transcript,
            state: &mut state,
        };
        let handled = local::handle(&mut here, &said);
        // Taken here, it was said to Pano: a ring has done its job. (A snooze, taken by the ring's
        // own handler, has already stopped it and set it to ring again.)
        if handled.is_some() {
            attention(&ui);
        }
        match handled {
            Some(local::Flow::Stop) => break,
            Some(local::Flow::Next) => continue,
            None => {}
        }
        // Heard too doubtfully to act on (ears.rs `too_doubtful`): Pano says it didn't catch that
        // and asks again, here, before anything reaches the AI. Before, "To our blow, I spin you."
        // (the owner's "tu hablo espanol", said over Pano) went to the AI as said (Dec 25, 2026).
        if unclear && replayed.is_none() {
            ui.log(format!("Heard too unclearly to act on: \"{raw}\"; asked again."));
            crate::orb::unclear();
            let line = crate::lang::tr(ASK_AGAIN).into_owned();
            ui.message(line.clone());
            transcript.pano(&line);
            let _ = speak.send(line);
            continue;
        }
        // Whether Pano was saying something as this came in (give_way.rs), before anything hushes it.
        let was_speaking = echo.speaking();
        // The same person carrying on what they just asked while its answer is still being worked
        // out or said (plan AC, give_way.rs): the answer gives way at once, with nothing said about
        // it, and all the words go on as one request. A stop phrase never gets here: the stop gate
        // above took it, and it stops every lane.
        // The piece just before, taken as not for Pano, is carried on the same way: "Close." then
        // "Yourself." is one utterance. It's newer than any open request, so it's asked first.
        let with_held = match (&held_piece, &replayed) {
            (Some(h), None) => crate::give_way::next_held(h, &raw, heard_mine, &echo),
            _ => crate::give_way::Next::Own,
        };
        let (joins, from_held) = match (with_held, &open, &replayed) {
            (j @ crate::give_way::Next::Join(_), _, _) => (j, true),
            (_, Some(o), None) => (crate::give_way::next(o, &raw, heard_mine, was_speaking, &echo), false),
            _ => (crate::give_way::Next::Own, false),
        };
        let joined = matches!(joins, crate::give_way::Next::Join(_));
        let raw = match joins {
            crate::give_way::Next::Join(all) => {
                if from_held {
                    if let Some(h) = &held_piece {
                        // Learned as a mid-thought pause; no task or answer to stop.
                        crate::turn_wait::continued(h.spoke_until);
                        transcript.withdraw(&h.said);
                        if let Some(i) = fragments.iter().rposition(|(_, s)| *s == h.said) {
                            fragments.remove(i);
                        }
                    }
                } else if let Some(o) = open.take() {
                    crate::give_way::give_way(&o, &echo);
                    transcript.withdraw(&o.said);
                }
                ui.log(format!("You carried on: \"{raw}\" goes with what you said before, as one request."));
                // Shown as said; the joined request isn't shown again.
                ui.user(raw.clone());
                ui.skip_next_user(true);
                // An answer still being worked out for the first part is dropped (`stale`).
                ASKED.fetch_add(1, Ordering::Relaxed);
                asked_before += 1;
                all
            }
            crate::give_way::Next::Own => raw,
        };
        // The joined words may be one of Pano's own commands that neither piece was alone
        // ("Close." + "Yourself."): checked on this computer again, as each piece was.
        if joined {
            let said = local::Said { raw: &raw, audio: &last_audio, sure, replayed: false, answers_delete: false, answers_forget: false, answers_leave: false };
            let mut here = local::Local {
                ui: &ui,
                speak: &speak,
                echo: &echo,
                running: &running,
                rx: &utt_rx,
                asleep: &asleep,
                off_reason: &off_reason,
                busy: !tasks.is_empty(),
                transcript: &transcript,
                state: &mut state,
            };
            match local::handle(&mut here, &said) {
                Some(local::Flow::Stop) => break,
                Some(local::Flow::Next) => {
                    attention(&ui);
                    continue;
                }
                None => {}
            }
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
            crate::tester::said::decided(&raw, "what_i_did", None);
            ui.message(answer.clone());
            transcript.pano(&answer);
            let _ = speak.send(answer);
            continue;
        }
        // About Panoram itself ("what version are you?"): answered here, with no network call.
        if let Some(answer) = crate::about::instant(&text) {
            crate::tester::said::decided(&raw, "about", None);
            ui.message(answer.clone());
            transcript.pano(&answer);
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
        // Projord's AI with its usage used up (the day's or the month's): one line instead of a
        // request that would be refused. Anything already running carries on.
        if let Some(line) = settings.projord.then(crate::projord::out_now).flatten() {
            crate::tester::said::decided(&raw, "out_of_usage", None);
            push_transcript(&mut transcript, text.clone());
            ui.warning(line.clone());
            let _ = speak.send(line);
            continue;
        }
        ui.status("Thinking");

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
        let busy = tasks.iter().any(|t| !t.handle.is_finished());
        // While a timer or alarm rings, what's said may be a reply to it: the routers decide, with
        // the ring in their requests, as they do for anything said while a task runs. In English
        // the router on this computer decides a plain command below, with the conversation (plan
        // AE); `obvious_command` speaks for Pano's other languages, which it doesn't read yet.
        let fast = if unfinished.is_empty() && !busy && rang.is_none() && !crate::lang::is_english() {
            router::obvious_command(&text)
        } else {
            None
        };
        let obvious = fast.is_some();
        // "A little more" / "again" right after a command means: do the last thing again.
        let last_request = tasks
            .last()
            .map(|t| t.request.clone())
            .or_else(|| previous.as_ref().map(|(r, _)| r.clone()));
        let fast = fast.or_else(|| {
            let recent_cmd = last_command_at.is_some_and(|t| t.elapsed() < FOLLOW_UP_WINDOW);
            match (recent_cmd && rang.is_none() && router::is_follow_up(&text), &last_request) {
                (true, Some(last)) => Some(format!(
                    "{text} (follow-up: repeat or continue the previous request, \"{last}\", a bit more)"
                )),
                _ => None,
            }
        });
        let follow_up = fast.is_some() && !obvious;
        // A command the router on this computer is sure of skips the network router (local_router.rs).
        // Its stepped answer (plan Z) also says what to do with what the router lets go.
        let local_at = Instant::now();
        let judged = crate::local_router::judge(&text, &recent, &unfinished, busy, previous.is_some(), &heard_sig);
        // One of Pano's own controls it's sure of (plan AE): its phrase goes to the control's
        // handler as the router's would, with no network call and no list of set phrases.
        let control = (fast.is_none() && replayed.is_none()).then(|| judged.and_then(|j| j.sure_control())).flatten();
        let sure = (fast.is_none() && replayed.is_none() && control.is_none()).then(|| judged.and_then(|j| j.sure())).flatten();
        let local_took = local_at.elapsed();
        let signals = heard_sig.describe();
        if !signals.is_empty() {
            ui.trace(format!("signals: {signals}"));
        }
        // What rang, for labels from use (projord-ai gate/mined.py reads it into the situation).
        if let Some(r) = &rang {
            ui.trace(format!("ringing: {}", r.describe()));
        }
        let fast = fast.or_else(|| sure.map(|_| text.clone()));
        // How the utterance was understood, for (opt-in) usage data.
        let route = match (obvious, follow_up, sure.is_some()) {
            _ if control.is_some() => "local_control",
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
        let mut by_router = fast.is_none() && replayed.is_none() && control.is_none();
        // Projord's router not back within router::DEADLINE: this computer's guess, and which.
        let mut guessed: Option<crate::local_router::Judged> = None;
        // Projord's router asked beside a task this computer's guess started (router::Gate).
        let mut gate: Option<router::Gate> = None;
        // Who decided, for the Training Program's record of what was said (tester/said.rs).
        let mut router_by = crate::llm::simple_answered_by();
        if (fast.is_some() || control.is_some()) && replayed.is_none() {
            crate::projord::count_local(crate::projord::Local::Router);
        }
        let intent = match fast {
            // The router's phrase for one of Pano's controls that nothing here took after all:
            // what the user said goes to the AI, as it would have without the phrase.
            _ if replayed.is_some() => Ok(Intent::Command(replayed.clone().unwrap_or_default(), false)),
            // The router on this computer is sure which of Pano's controls this is.
            _ if control.is_some() => Ok(Intent::Pano(control.unwrap_or_default().to_string())),
            // The router on this computer said how much work it is and whether the topic changes.
            Some(cmd) if sure.is_some() => {
                let s = sure.unwrap_or(crate::local_router::Sure { quick: true, new_topic: false, chance: 0.0 });
                new_topic = s.new_topic;
                Ok(Intent::Command(cmd, s.quick))
            }
            // Plain commands and short follow-ups are quick by definition.
            Some(cmd) => Ok(Intent::Command(cmd, true)),
            None => {
                let (s, rec, unf, said, running) =
                    (settings.clone(), recent.clone(), unfinished.clone(), text.clone(), tasks.last().map(|t| t.request.clone()));
                let (prev, relay) = (previous.clone(), crate::projord::thread_context());
                let ask = move || {
                    crate::projord::adopt(relay);
                    let r = router::classify_routed(&s, &rec, &unf, &said, running.as_deref(), prev.as_ref());
                    (r, crate::llm::simple_answered_by())
                };
                // A command guessed here starts at once, and Projord's router answers beside it:
                // its answer is read before the task does or says anything (router::Gate). Any
                // other guess gives Projord's router router::DEADLINE; without one (not English,
                // or no model), it's waited for.
                // An answer to Pano's own open question goes to Pano whatever Projord's router makes
                // of it (below), so a command guessed for it starts with no router beside it to
                // drop it: "Game.", the answer to "Where on the screen, a chest, the furnace, or
                // elsewhere?", was dropped that way (Dec 27, 2026).
                let guess = judged.and_then(|j| j.guess().map(|g| (j, g)));
                let back = match guess {
                    Some((j, crate::local_router::Guess::Command)) => {
                        if answer.is_none() {
                            let words = crate::local_router::word_count(&text);
                            let words_ok = crate::local_router::after_ignore(Some(&j), words, &heard_sig) == crate::local_router::Step::Light;
                            gate = Some(router::Gate::start(words_ok, move || ask().0.ok().map(|r| r.intent)));
                        }
                        None
                    }
                    Some(_) => router::within(router::DEADLINE, ask),
                    None => Some(ask()),
                };
                match (back, guess) {
                    (Some((r, by)), _) => {
                        crate::llm::set_simple_answered_by(by.clone());
                        router_by = by;
                        r.map(|r| {
                            new_topic = r.new_topic && !matches!(r.intent, Intent::Ignore | Intent::Stop);
                            r.intent
                        })
                    }
                    (None, Some((j, g))) => {
                        by_router = false;
                        guessed = Some(j);
                        router_by = None;
                        crate::projord::count_local(crate::projord::Local::Router);
                        new_topic = j.new_topic && g == crate::local_router::Guess::Command;
                        Ok(guessed_intent(g, &text, j.quick))
                    }
                    (None, None) => unreachable!("waited without a deadline"),
                }
            }
        };
        crate::latency::routed();
        if let Some(c) = control {
            ui.trace(format!("decided on this computer in {:.0} ms: Pano's control \"{c}\"", local_took.as_secs_f64() * 1000.0));
        } else if let Some(s) = sure {
            ui.trace(format!(
                "decided on this computer in {:.0} ms ({:.0}% sure){}",
                local_took.as_secs_f64() * 1000.0,
                s.chance * 100.0,
                if new_topic { ", a new topic" } else { "" }
            ));
        } else if let (Some(j), true) = (guessed, gate.is_some()) {
            ui.trace(format!(
                "went with this computer's guess at once ({}, {:.0}% sure){}; Projord's router answers beside it",
                guess_name(j.guess()),
                j.best.1 * 100.0,
                if new_topic { ", a new topic" } else { "" }
            ));
        } else if let (Some(j), Some(q)) = (guessed, &answer) {
            ui.trace(format!(
                "went with this computer's guess at once ({}, {:.0}% sure): the answer to \"{q}\"",
                guess_name(j.guess()),
                j.best.1 * 100.0
            ));
        } else if let Some(j) = guessed {
            ui.trace(format!(
                "router not back in {:.1}s: went with this computer's guess ({}, {:.0}% sure){}; its answer is dropped",
                router::DEADLINE.as_secs_f32(),
                guess_name(j.guess()),
                j.best.1 * 100.0,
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
        // Said over Pano's voice, stopping it: for Pano, whatever the router or the guess made of
        // the words, unless another signal clearly says otherwise (local_router.rs `said_over_pano`).
        let let_go = matches!(intent, Ok(Intent::Ignore));
        let intent = over_pano_gate(intent, &text, &heard_sig, replayed.is_none());
        if let_go && intent.is_ok() && !matches!(intent, Ok(Intent::Ignore)) {
            ui.log(format!("Said over my voice, so for me: \"{text}\""));
        }
        // What the router let go, stepped (plan Z): likely enough to be for Pano gets a reply in
        // words and no action (the main model's, as a question); less likely, the bubble shows
        // it's listening with nothing said; the rest is left alone.
        let step = match &intent {
            Ok(Intent::Ignore) if replayed.is_none() => crate::local_router::after_ignore(judged.as_ref(), crate::local_router::word_count(&text), &heard_sig),
            _ => crate::local_router::Step::Act,
        };
        let intent = match intent {
            // While a ring sounds, the main model gets it, told that the ring stopped because the
            // person spoke to Pano: a plain acknowledgment needs nothing more (agent.rs
            // `ringing_note`).
            Ok(Intent::Ignore) if step == crate::local_router::Step::Light && rang.is_some() => {
                ui.log(format!("Maybe for me, while it rings: \"{text}\" ({:.0}% likely); the main model answers.", judged.map_or(0.0, |j| j.for_pano) * 100.0));
                Ok(Intent::Command(text.clone(), true))
            }
            Ok(Intent::Ignore) if step == crate::local_router::Step::Light => {
                ui.log(format!("Maybe for me: \"{text}\" ({:.0}% likely); answering in words only.", judged.map_or(0.0, |j| j.for_pano) * 100.0));
                Ok(Intent::Question(crate::ask::Question { text: text.clone(), web: false, about_pano: false, context: Vec::new() }))
            }
            i => i,
        };
        // Said to Pano: a ring has got the person's attention, so it stops (owner, Dec 26, 2026).
        // The router's phrase for stopping or snoozing it is left to the ring's own handler, and
        // without the router's answer this computer's guess decides. Speech not for Pano leaves it
        // ringing. Running tasks carry on either way.
        let for_pano = match &intent {
            Ok(Intent::Ignore) => woke_named,
            Ok(Intent::Pano(p)) => crate::clock::ring_control(p).is_none(),
            Ok(_) => true,
            Err(_) => woke_named || judged.and_then(|j| j.guess()).is_some_and(|g| g != crate::local_router::Guess::Ignore),
        };
        let ring_stopped = if for_pano { attention(&ui) } else { None };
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
        let settle = |ui: &UiHandle, tasks: &Vec<Task>| {
            ui.clear_caption();
            if tasks.iter().all(|t| t.handle.is_finished()) {
                ui.status("Listening");
            }
        };
        // No Projord account (not made yet, or signed out): only what the computer answers itself.
        let mut no_account = false;
        let intent = match intent {
            Ok(i) => i,
            Err(_) if !crate::account::is_signed_in() => {
                no_account = true;
                Intent::Command(text.clone(), true)
            }
            // Projord asked to agree to its updated pages first: asked now; said again after.
            Err(e) if crate::account::is_agreement_needed(&e) => {
                settle(&ui, &tasks);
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
                crate::tester::said::decided(&raw, "out_of_usage", None);
                settle(&ui, &tasks);
                let line = e.to_string();
                ui.warning(line.clone());
                let _ = speak.send(line);
                continue;
            }
            Err(e) => {
                ui.error(format!("Router error: {e:#}"));
                crate::tester::said::decided(&raw, "router_error", Some(&format!("{e:#}")));
                settle(&ui, &tasks);
                continue;
            }
        };
        drop(routing);
        if by_router {
            // The router's own decision, also when the step after it answered in words.
            let decided = if step == crate::local_router::Step::Light { Intent::Ignore } else { intent.clone() };
            crate::tester::said::router(&text, &decided, new_topic, router_by.as_deref());
        }
        if !matches!(intent, Intent::Ignore | Intent::Pano(_)) {
            ASKED.store(asked_before + 1, Ordering::Relaxed);
        }
        let asked_now = ASKED.load(Ordering::Relaxed);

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
            crate::tester::said::decided(&raw, "exact", Some(ask.kind()));
            crate::projord::count_local(crate::projord::Local::Exact);
            let said_id = crate::tester::said::last();
            fragments.clear();
            settle(&ui, &tasks);
            if let crate::exact::Then::StartTimer(total) = answer.then {
                crate::clock::timer::start(total, crate::lang::current().code, None);
            }
            crate::tester::said::reply(said_id, &answer.text, Some(crate::actor::RULE));
            ui.message(answer.text.clone());
            transcript.pano(&answer.text);
            let _ = speak.send(voice::reply(answer.text));
            let answered = crate::give_way::Open::new(&text, spoke_until, heard_mine);
            answered.done.store(true, Ordering::Relaxed);
            crate::give_way::replace(&mut open, answered, was_speaking);
            continue;
        }
        if no_account {
            settle(&ui, &tasks);
            transcript.aside_last();
            crate::tester::said::decided(&raw, "no_account", None);
            if said_no_account.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                said_no_account = Some(Instant::now());
                let line = if crate::account::deletion_pending() {
                    crate::connect::ACCOUNT_DELETING
                } else if crate::account::signed_out_by_choice() {
                    crate::connect::ACCOUNT_SIGNED_OUT
                } else {
                    crate::connect::ACCOUNT_NOT_READY
                };
                ui.message(line);
                let _ = speak.send(line.to_string());
            }
            continue;
        }

        // "I agree" outside a question is never a task: the Training Program question it was
        // meant for is asked again, or there's nothing to agree to.
        if crate::voiceprint::is_agreement(&raw) && !matches!(intent, Intent::Ignore) {
            settle(&ui, &tasks);
            match agreement_unasked() {
                AgreeUnasked::AskAgain => {
                    ui.log("\"I agree\" after the Training Program question lapsed: asking it again.");
                    let say = |text: &str| {
                        let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                    };
                    state.handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
                }
                AgreeUnasked::Nothing => {
                    ui.log("\"I agree\" with nothing waiting for an agreement: not a task.");
                    let line = crate::lang::tr(NOTHING_TO_AGREE).into_owned();
                    ui.message(line.clone());
                    let _ = speak.send(line);
                }
            }
            continue;
        }

        match intent {
            Intent::Ignore => {
                ui.log(format!("Not for me (yet): \"{text}\""));
                // Heard but not for Pano: it doesn't keep the conversation going (conversation.rs).
                transcript.aside_last();
                crate::tester::said::decided(&raw, "ignore", None);
                settle(&ui, &tasks);
                // Maybe for Pano: the bubble shows it's listening, and says nothing.
                if step == crate::local_router::Step::Listen {
                    ui.trace("maybe for me: showing I'm listening");
                    ui.caption("Listening");
                }
                fragments.push_back((Instant::now(), text.clone()));
                // The next piece may carry this one on (give_way.rs `next_held`).
                held = Some(crate::give_way::Open::new(&text, spoke_until, heard_mine));
                while fragments.len() > MAX_FRAGMENTS {
                    fragments.pop_front();
                }
            }
            Intent::Chat(reply) => {
                // Said to Pano, not a task: answer, and leave whatever is running alone.
                crate::tester::said::decided(&raw, "chat", None);
                let said_id = crate::tester::said::last();
                let tone_turn = crate::tone::turn();
                fragments.clear();
                settle(&ui, &tasks);
                // They spoke again while this was worked out (asked again, or something else):
                // that gets the answer, and this one is neither shown nor said.
                if stale(asked_now, ASKED.load(Ordering::Relaxed), !utt_rx.is_empty()) {
                    ui.log("Skipped a reply: you said something newer while it was worked out.");
                    continue;
                }
                crate::tester::said::reply(said_id, &reply, router_by.as_deref());
                crate::tone::replied(tone_turn, &reply, router_by.as_deref());
                ui.message(reply.clone());
                transcript.pano(&reply);
                let _ = speak.send(voice::reply(reply));
                let answered = crate::give_way::Open::new(&text, spoke_until, heard_mine);
                answered.done.store(true, Ordering::Relaxed);
                crate::give_way::replace(&mut open, answered, was_speaking);
            }
            Intent::Question(mut q) => {
                // Answered in the background like a chat reply: a running task carries on.
                crate::tester::said::decided(&raw, "question", None);
                let said_id = crate::tester::said::last();
                let tone_turn = crate::tone::turn();
                fragments.clear();
                settle(&ui, &tasks);
                // What was said just before, so a follow-up ("what type?") is about it.
                q.context = crate::conversation::for_answer(&earlier);
                // While projord-game plays, the answer knows which game (game.rs).
                q.context.extend(crate::game::now_playing().map(|g| format!("Playing: {g}")));
                let asking = crate::give_way::Open::new(&text, spoke_until, heard_mine);
                let answered = asking.done.clone();
                crate::give_way::replace(&mut open, asking, was_speaking);
                let (ui, speak, settings) = (ui.clone(), speak.clone(), settings.clone());
                let said = transcript.clone();
                let _ = std::thread::Builder::new().name("question".into()).spawn(move || {
                    // However it ends, its answer is done being worked out (give_way.rs).
                    let _answered = SetOnDrop(answered);
                    let _busy = ui.busy();
                    if q.web {
                        ui.caption("Searching the web");
                    }
                    match crate::ask::answer_with_sources(&settings, &q) {
                        // Something newer was asked while this was looked up: that's answered instead.
                        Ok(_) if stale(asked_now, ASKED.load(Ordering::Relaxed), false) => {
                            ui.log("Skipped an answer: you asked something newer while it was looked up.");
                        }
                        Ok((a, sources, links)) => {
                            // A searched answer starts with its sites' icons (part P).
                            ui.message_from_linked(a.clone(), sources, links);
                            // Only the answer shown goes into the conversation.
                            said.pano(&a);
                            crate::tester::said::reply(said_id, &a, None);
                            crate::tone::replied(tone_turn, &a, None);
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
                settle(&ui, &tasks);
                replay = Some(text.clone());
                state.handed_back = Some(ears::Heard::said_now(phrase));
            }
            Intent::Name(n, part) => {
                crate::tester::said::decided("(about the user's name)", "name", None);
                settle(&ui, &tasks);
                change_name(&ui, &speak, n, part);
            }
            Intent::Training(what) => {
                use crate::training_voice as tv;
                crate::tester::said::decided(&raw, "training", None);
                settle(&ui, &tasks);
                let member = crate::tester::joined();
                let said = match what.as_str() {
                    "start" if member && crate::tester::terms_current() => crate::training_voice::ALREADY.to_string(),
                    "start" if crate::tester::unsupported().is_some() => crate::tester::unsupported().unwrap_or_default().to_string(),
                    "start" if !tv::open_here() => tv::NOT_HERE.to_string(),
                    "start" => {
                        let say = |text: &str| {
                            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                        };
                        state.handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
                        continue;
                    }
                    "stop" if member => tv::LEAVE_QUESTION.to_string(),
                    "stop" => tv::NOT_JOINED.to_string(),
                    _ => tv::status(),
                };
                ui.message(said.clone());
                if said == tv::LEAVE_QUESTION {
                    state.pending_leave = waiting_for_yes(&ui);
                }
                let _ = speak.send(said.replace('\u{2022}', ""));
            }
            Intent::Stop => {
                crate::tester::said::decided(&raw, "stop", None);
                // Nothing stopped is carried on.
                open = None;
                settle(&ui, &tasks);
                let clicks = crate::connectors::metronome::stop();
                if clicks || tasks.iter().any(|t| !t.handle.is_finished()) {
                    crate::chime::play(crate::chime::Sound::Stopped);
                }
                // A spoken stop stops every task (owner, Dec 26, 2026); one task by name goes to
                // the main model, which calls task_stop.
                if crate::lanes::stop_all() > 0 {
                    ui.log("Stopping every task.");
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
                crate::tester::said::decided(&raw, "closed_task", Some(&request));
                settle(&ui, &tasks);
                transcript.aside_last();
            }
            Intent::Command(request, quick) => {
                // Files the request names are found and read while the main model starts: read
                // only, on this computer (read_ahead.rs).
                crate::read_ahead::start(&request);
                let task_settings = settings.clone();
                // Busy until this task finishes (the guard moves into its thread).
                let task_busy = ui.busy();
                // A task starting closes Pano's open question (answering.rs).
                crate::answering::close();
                // What the person asked, as said (recordings keep it with the steps: actor.rs).
                let asked_for = request.clone();
                crate::tester::said::decided(&raw, route, Some(&request));
                let said_id = crate::tester::said::last();
                let tone_turn = crate::tone::turn();
                // Asked to play something (in their words or the router's): the bar's player shows it once
                // it starts (media.rs).
                crate::media::show_when_it_plays(&format!("{raw} {asked_for}"));
                fragments.clear();
                last_command_at = Some(Instant::now());
                // You talked over Panoram with a new request: stop speaking and get to it.
                echo.hush();
                // A new command starts a lane of its own beside any running (plan AA). The main
                // model sees the running tasks in its request and stops one (task_stop), hands it
                // words (task_tell) or waits for it (task_wait) when that's what was meant.
                ui.log(format!("On it: {request}"));

                let cancel = Arc::new(AtomicBool::new(false));
                let lane = crate::lanes::open(&request, cancel.clone());
                // Until it ends, the person may carry on what they said (give_way.rs): then this
                // task gives way to the whole request and isn't counted as a stopped one.
                let mut started = crate::give_way::Open::new(&text, spoke_until, heard_mine);
                started.lane = Some(lane);
                let (task_done, joined) = (started.done.clone(), started.joined.clone());
                crate::give_way::replace(&mut open, started, was_speaking);
                // Your own key press or click stops it (you're taking over), unless another task
                // has the keyboard and mouse: then it's that one your press stops, and this one
                // registers when it takes them (lanes.rs `claim`).
                if crate::lanes::holder(&crate::lanes::Thing::Keyboard).is_none() {
                    crate::takeover::task_started(&cancel);
                }
                // Its lines in the bubble and its words to the voice are this lane's: one line
                // per running task, and its speech queues behind the others' (ui_state.rs, voice.rs).
                let ctx = AgentCtx {
                    settings: task_settings,
                    eyes: eyes.clone(),
                    cancel: cancel.clone(),
                    ui: ui.for_lane(lane),
                    speak: speak.for_lane(lane),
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
                    ring_stopped: ring_stopped.as_ref().map(|r| r.describe()),
                    gate: gate.take(),
                };
                // The task's reply joins the conversation, so what's said next can follow on from it.
                let said = transcript.clone();
                let last = last_task.clone();
                let closed2 = closed.clone();
                let ui2 = ctx.ui.clone();
                let req2 = request.clone();
                let heard2 = text.clone();
                let handle = std::thread::Builder::new()
                    .name("task".into())
                    .spawn(move || {
                        // Ends the lane when the task ends, however it ends, freeing what it held.
                        let _lane = crate::lanes::enter(lane);
                        let _done = SetOnDrop(task_done);
                        let _busy = task_busy;
                        let started = Instant::now();
                        let task_id = crate::actor::task_begin(&asked_for, None);
                        crate::tester::said::task(said_id, task_id);
                        let mut report = agent::run_task(&ctx, handoff);
                        let took_over = crate::takeover::task_ended(&ctx.cancel);
                        let outcome = if took_over { "taken_over" } else { report.outcome };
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
                        crate::tester::said::task_steps(said_id, report.actions, report.failed_actions);
                        if matches!(outcome, "done" | "repeated" | "autoplayed" | "too_many_steps" | "free_limit") {
                            said.pano(&report.summary);
                            crate::tester::said::task_reply(said_id, &report.summary);
                            crate::tone::replied(tone_turn, &report.summary, None);
                        }
                        // Stopped by the person (voice, Esc, a click or a key) or replaced by a newer
                        // request: closed, in the conversation too.
                        // Given way to the person carrying on (give_way.rs): the whole request runs
                        // instead, so this one isn't a stopped task or the last task.
                        let gave_way = joined.load(Ordering::Relaxed);
                        // Projord's router found it wasn't for Pano before anything was done or
                        // said (router::Gate): it's left as an aside, not a task.
                        let not_for_pano = outcome == agent::NOT_FOR_PANO;
                        if not_for_pano {
                            said.aside(&heard2);
                        }
                        let was_closed = (took_over || ctx.cancel.load(Ordering::Relaxed)) && !gave_way;
                        if was_closed {
                            // Whatever it still had waiting to be said goes unsaid (voice.rs).
                            voice::close_turn(lane);
                            if let Ok(mut c) = closed2.lock() {
                                c.push(&req2);
                            }
                            said.stopped(&req2);
                        }
                        if let Some(mut l) = last.lock().ok().filter(|_| !gave_way && !not_for_pano) {
                            *l = Some(crate::closed_tasks::LastTask {
                                request: req2,
                                summary: report.summary,
                                ended: Instant::now(),
                                closed: was_closed,
                            });
                        }
                        // Its line leaves the bubble; the other tasks' lines stay.
                        ui2.lane_ended();
                        // The last task running: back to listening. Its own line leaves the
                        // bubble as its lane ends.
                        if !ctx.cancel.load(Ordering::Relaxed) && crate::lanes::count() <= 1 {
                            ui2.status("Listening");
                        }
                    })
                    .expect("spawn task");
                tasks.push(Task { handle, request });
            }
        }
    }

    crate::lanes::stop_all();
    drop(tasks);
    ui.log("Stopped.");
    ui.status("Idle");
}

/// Sets its flag when dropped: a task's or an answer's end, however it ends (give_way.rs).
struct SetOnDrop(Arc<AtomicBool>);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A task that took this long gets the "done" chime after its reply.
const LONG_TASK: Duration = Duration::from_secs(10);

/// Counts what the user asks. An answer worked out in the background (a question) is shown and
/// said only if nothing newer was asked meanwhile, so only the newest answer is heard.
static ASKED: AtomicU64 = AtomicU64::new(0);

/// Something was said to Pano: one of its timers or alarms ringing has got the person's attention,
/// so the ring stops. Returns what was ringing, for the main model's request (agent.rs
/// `ringing_note`), or None when nothing rang.
fn attention(ui: &UiHandle) -> Option<crate::clock::Ringing> {
    let rang = crate::clock::ringing()?;
    crate::chime::stop_ring().then(|| {
        ui.log("Stopped the ring: you spoke to me.");
        rang
    })
}

/// Whether a reply worked out while the user went on talking should be dropped: they asked
/// something newer (`now` isn't what it was when this was asked) or are already waiting to be
/// heard again (`waiting`).
/// Words said over Pano's voice that stopped it, let go as not for Pano by the router or this
/// computer's guess: taken as for Pano (a command, so the main model answers them with the whole
/// conversation), unless another signal clearly says otherwise (local_router.rs `said_over_pano`).
/// The owner's log, Dec 26, 2026: "I'm not asking." stopped Pano and was then dropped as "Not for me
/// (yet)". Not for a phrase going round again (`fresh` false).
fn over_pano_gate(intent: anyhow::Result<Intent>, text: &str, sig: &crate::local_router::Signals, fresh: bool) -> anyhow::Result<Intent> {
    match intent {
        Ok(Intent::Ignore) if fresh && crate::local_router::said_over_pano(sig) => Ok(Intent::Command(text.to_string(), true)),
        i => i,
    }
}

/// The intent this computer's guess stands for when Projord's router is late: a command goes to
/// the main model, which decides whether to answer in words or act, as a router's command does.
fn guessed_intent(g: crate::local_router::Guess, text: &str, quick: bool) -> Intent {
    match g {
        crate::local_router::Guess::Command => Intent::Command(text.to_string(), quick),
        crate::local_router::Guess::Stop => Intent::Stop,
        crate::local_router::Guess::Ignore => Intent::Ignore,
    }
}

fn guess_name(g: Option<crate::local_router::Guess>) -> &'static str {
    match g {
        Some(crate::local_router::Guess::Command) => "for Pano",
        Some(crate::local_router::Guess::Stop) => "a stop",
        Some(crate::local_router::Guess::Ignore) => "not for Pano",
        None => "none",
    }
}

/// Said when what was heard is too doubtful to act on.
const ASK_AGAIN: &str = "Sorry, I didn't catch that. Could you say it again?";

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
        let ready = crate::voices::ensure_pack(lang.code)
            .map_err(|e| format!("{e:#}"))
            .and_then(|_| voice::model().and_then(|m| m.add_language(lang.code).map(|_| ()).map_err(|e| format!("{e:#}"))));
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
        crate::truth::moved_self();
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
    /// Anything said to Pano stops a ring (owner, Dec 26, 2026), and says what rang for the main
    /// model; with nothing ringing it does nothing.
    #[test]
    fn speaking_to_pano_stops_the_ring() {
        let _one = crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        let ui = crate::ui_state::UiHandle::new(eframe::egui::Context::default());
        crate::chime::stop_ring();
        assert!(super::attention(&ui).is_none());
        crate::chime::ring();
        let r = super::attention(&ui).expect("it rang");
        assert!(r.describe().contains("ringing for"), "{}", r.describe());
        assert!(!crate::chime::ringing());
    }

    /// The owner's log, Dec 26, 2026: words said over Pano's voice stopped it, then "I'm not asking."
    /// was dropped as "Not for me (yet)" on this computer's guess. Said over Pano, each of the log's
    /// sentences is for Pano whatever the router or the guess made of it; the same words not said
    /// over Pano, or in a voice the voice print says isn't the person's, are left to the router.
    #[test]
    fn words_said_over_pano_are_for_pano() {
        use super::over_pano_gate;
        use crate::local_router::{judge, Signals};
        use crate::router::{Intent, TALKED_OVER_CASES};
        // As the log had them: Pano's voice was the computer's sound, a second after it spoke.
        let over = Signals { computer_sound: Some(true), since_pano_s: Some(1.0), loudness: Some(0), talked_over: true, ..Default::default() };
        for (recent, said, want) in TALKED_OVER_CASES {
            assert_eq!(*want, "for_pano");
            let recent: Vec<String> = recent.iter().map(|r| r.to_string()).collect();
            // Whatever the guess, it's for Pano once the gate has it.
            let guess = judge(said, &recent, &[], true, false, &over).and_then(|j| j.guess());
            let from_guess = match guess {
                Some(crate::local_router::Guess::Ignore) | None => Ok(Intent::Ignore),
                Some(crate::local_router::Guess::Stop) => Ok(Intent::Stop),
                Some(crate::local_router::Guess::Command) => Ok(Intent::Command(said.to_string(), true)),
            };
            assert!(!matches!(over_pano_gate(from_guess, said, &over, true), Ok(Intent::Ignore)), "{said}");
            assert!(matches!(over_pano_gate(Ok(Intent::Ignore), said, &over, true), Ok(Intent::Command(ref c, _)) if c == said), "{said}");
            // Not said over Pano: the router's word stands.
            let alone = Signals { talked_over: false, ..over };
            assert!(matches!(over_pano_gate(Ok(Intent::Ignore), said, &alone, true), Ok(Intent::Ignore)), "{said}");
            // Someone else's voice: the voice print says otherwise.
            let other = Signals { voice: Some(false), ..over };
            assert!(matches!(over_pano_gate(Ok(Intent::Ignore), said, &other, true), Ok(Intent::Ignore)), "{said}");
            // A phrase going round again isn't fresh words.
            assert!(matches!(over_pano_gate(Ok(Intent::Ignore), said, &over, false), Ok(Intent::Ignore)), "{said}");
            // A stop said over Pano stays a stop.
            assert!(matches!(over_pano_gate(Ok(Intent::Stop), said, &over, true), Ok(Intent::Stop)));
        }
    }

    use super::stale;

    /// A late router's stand-in (router::DEADLINE): a command goes to the main model with the
    /// words as said; a stop stops; not for Pano is left to the steps after the router.
    #[test]
    fn a_guess_stands_for_the_routers_answer() {
        use super::{guessed_intent, Intent};
        use crate::local_router::Guess;
        assert!(matches!(guessed_intent(Guess::Command, "Can you speak Arabic?", true), Intent::Command(t, true) if t == "Can you speak Arabic?"));
        assert!(matches!(guessed_intent(Guess::Stop, "stop", true), Intent::Stop));
        assert!(matches!(guessed_intent(Guess::Ignore, "uh huh", false), Intent::Ignore));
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
