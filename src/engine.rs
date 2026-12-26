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
use setup::{agree_again_by_voice, agree_by_voice, agreement_unasked, name_by_voice, offer_training, rename_by_voice, sign_in_by_voice, voice_print_by_voice, AgreeUnasked, Agreed, SignedIn, NOTHING_TO_AGREE};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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
    crate::llm::set_endpoint(&crate::projord::relay_url(settings.provider, &settings.agent_model));
    // Projord's AI costs the person nothing (it's counted as Projord usage instead).
    crate::usage::set_free(settings.projord);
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
    // When Pano last said the account isn't ready: said at most once a minute.
    let mut said_no_account: Option<Instant> = None;
    let mut pending_leave: Option<Asked> = None;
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
            crate::tester::said::decided(&raw, "sleep", None);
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
            crate::tester::said::decided("(about the voice print)", "voiceprint", None);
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
            crate::tester::said::decided(&raw, "voice_toggle", None);
            push_transcript(&mut transcript, raw);
            continue;
        }

        // Another language, asked for in any of Pano's languages (lang/mod.rs; the router hands
        // other wordings back as "speak LANGUAGE"): its voice is fetched now, then the engine
        // starts again on its speech model (main.rs), which says so in the new language.
        if let Some(l) = crate::lang::asks_switch(&raw) {
            ui.user(raw.clone());
            crate::tester::said::decided(&raw, "language", None);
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
            crate::tester::said::decided(&raw, "voices", None);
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
            crate::tester::said::decided(&raw, "voice_try", None);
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
            crate::tester::said::decided(&raw, "voice_switch", None);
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
            crate::tester::said::decided(&raw, "song", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        if let Some(on) = crate::daisy::asks_old_voice(&raw) {
            ui.user(raw.clone());
            voice::set_old_computer(on);
            let text = crate::daisy::old_voice_line(&raw, on);
            ui.message(text);
            let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
            crate::tester::said::decided(&raw, "old_voice", None);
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
            crate::tester::said::decided(&raw, "rename", None);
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
                    crate::tester::said::decided("(about the user's name)", "name", None);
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
            crate::tester::said::decided("(about the user's name)", "name", None);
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
                    crate::tester::said::decided(&raw, "training", None);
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
            crate::tester::said::decided(&raw, "training", None);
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
            crate::tester::said::decided(&raw, "connectors", None);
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
                crate::tester::said::decided(&raw, "media", None);
                push_transcript(&mut transcript, raw);
                continue;
            }
        }
        // "How much usage do I have left?", "what plans are there?", "how much is Pro?", "show
        // me the plans" (projord.rs), answered by Projord's connector with the list widget (connectors/
        // builtin.rs). Fetched live, so answered in the background.
        if let Some(asked) = crate::projord::ask(&raw) {
            ui.user(raw.clone());
            crate::tester::said::decided(&raw, "plans", None);
            push_transcript(&mut transcript, raw);
            let (ui, speak, heard) = (ui.clone(), speak.clone(), transcript.clone());
            let _ = std::thread::Builder::new().name("plans".into()).spawn(move || {
                let _busy = ui.busy();
                let (said, shown, items) = crate::connectors::builtin::plans_by_voice(&asked);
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
                Ask::Spending => crate::projord::usage_answer(),
                // Deleting the Projord account: the door asks, on a thread of its own so the answer
                // can be heard here, and the account is deleted only on the spoken yes.
                Ask::DeleteAccount => {
                    crate::tester::said::decided(&raw, "care", None);
                    push_transcript(&mut transcript, raw);
                    let (ui, speak) = (ui.clone(), speak.clone());
                    let _ = std::thread::Builder::new().name("delete-account".into()).spawn(move || {
                        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                        let said = crate::care::delete_account(&ui, &speak, &cancel);
                        if !said.is_empty() {
                            ui.message(said.clone());
                            let _ = speak.send(said);
                        }
                    });
                    continue;
                }
                Ask::KeepAccount => {
                    crate::tester::said::decided(&raw, "care", None);
                    push_transcript(&mut transcript, raw);
                    let (ui, speak) = (ui.clone(), speak.clone());
                    let _ = std::thread::Builder::new().name("keep-account".into()).spawn(move || {
                        let said = {
                            let _busy = ui.busy();
                            crate::care::keep_account()
                        };
                        ui.message(said.clone());
                        let _ = speak.send(said);
                    });
                    continue;
                }
            };
            ui.message(said.clone());
            if asked == Ask::DeleteData {
                pending_delete = waiting_for_yes(&ui);
            }
            let _ = speak.send(said);
            if asked != Ask::DeleteData {
                crate::tester::said::decided(&raw, "care", None);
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
            crate::tester::said::decided(&raw, "chat", None);
            continue;
        }

        // "What are my settings?" / "turn off spoken replies" / "use OpenAI": settings by voice
        // (settings.rs), handled here with no network. The window saves and applies changes.
        if crate::settings::wants_list(&raw) || crate::settings::wants_advanced(&raw) {
            ui.user(raw.clone());
            let text = if crate::settings::wants_advanced(&raw) { crate::settings::advanced() } else { crate::settings::list() };
            ui.message(text.clone());
            let _ = speak.send(text.replace('\u{2022}', ""));
            crate::tester::said::decided(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        // "Use my account": this computer moves to a Projord account the person already has,
        // approved on Projord's page, here in the bar.
        if crate::connect::wants_projord_sign_in(&raw) {
            ui.user(raw.clone());
            crate::tester::said::decided(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            let say = |text: &str| {
                let _ = speak.send(text.to_string());
            };
            if let SignedIn::Yes = sign_in_by_voice(&ui, &utt_rx, &say, &running) {
                ui.success(crate::connect::ACCOUNT_SWITCHED);
                say(crate::connect::ACCOUNT_SWITCHED);
            }
            continue;
        }
        // "What models are there?": how Projord picks them.
        if crate::settings::wants_models(&raw) {
            ui.user(raw.clone());
            let text = crate::settings::models_text();
            ui.message(text.clone());
            let _ = speak.send(text.replace('\u{2022}', ""));
            crate::tester::said::decided(&raw, "settings", None);
            push_transcript(&mut transcript, raw);
            continue;
        }
        if let Some(change) = crate::settings::change(&raw) {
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
            crate::tester::said::decided(&raw, "settings", None);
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
                crate::tester::said::decided(&raw, "reopen", None);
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
            crate::tester::said::decided(&raw, "bar", None);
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
            crate::tester::said::decided(&raw, "record", None);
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
                        crate::tester::said::decided(&raw, "stop", Some("snooze"));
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
                        crate::tester::said::decided(&raw, "stop", Some("timer_ring"));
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
            crate::tester::said::decided(&raw, "stop", None);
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
            crate::tester::said::decided(&raw, "what_i_did", None);
            ui.message(answer.clone());
            push_transcript(&mut transcript, format!("(Pano replied) {answer}"));
            let _ = speak.send(answer);
            continue;
        }
        // About Panoram itself ("what version are you?"): answered here, with no network call.
        if let Some(answer) = crate::about::instant(&text) {
            crate::tester::said::decided(&raw, "about", None);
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
        // Projord's AI with its usage used up (the day's or the month's): one line instead of a
        // request that would be refused. Anything already running carries on.
        if let Some(line) = settings.projord.then(crate::projord::out_now).flatten() {
            crate::tester::said::decided(&raw, "out_of_usage", None);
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
        let local_at = Instant::now();
        let sure = (fast.is_none() && replayed.is_none())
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
                crate::tester::said::decided(&raw, "out_of_usage", None);
                settle(&ui, &current);
                let line = e.to_string();
                ui.warning(line.clone());
                let _ = speak.send(line);
                continue;
            }
            Err(e) => {
                ui.error(format!("Router error: {e:#}"));
                crate::tester::said::decided(&raw, "router_error", Some(&format!("{e:#}")));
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
            crate::tester::said::decided(&raw, "exact", Some(ask.kind()));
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
        if no_account {
            settle(&ui, &current);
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
            settle(&ui, &current);
            match agreement_unasked() {
                AgreeUnasked::AskAgain => {
                    ui.log("\"I agree\" after the Training Program question lapsed: asking it again.");
                    let say = |text: &str| {
                        let _ = speak.send(format!("{}{}", voice::ALWAYS, text));
                    };
                    handed_back = offer_training(&ui, &utt_rx, &say, &running, crate::skill::front_program(), None, true);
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
                settle(&ui, &current);
                fragments.push_back((Instant::now(), text.clone()));
                while fragments.len() > MAX_FRAGMENTS {
                    fragments.pop_front();
                }
            }
            Intent::Chat(reply) => {
                // Said to Pano, not a task: answer, and leave whatever is running alone.
                crate::tester::said::decided(&raw, "chat", None);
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
                crate::tester::said::decided(&raw, "question", None);
                let said_id = crate::tester::said::last();
                fragments.clear();
                settle(&ui, &current);
                // What was said just before, so a follow-up ("what type?") is about it.
                q.context = crate::conversation::for_answer(&earlier);
                let (ui, speak, settings) = (ui.clone(), speak.clone(), settings.clone());
                let said = transcript.clone();
                let _ = std::thread::Builder::new().name("question".into()).spawn(move || {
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
                crate::tester::said::decided("(about the user's name)", "name", None);
                settle(&ui, &current);
                change_name(&ui, &speak, n, part);
            }
            Intent::Training(what) => {
                use crate::training_voice as tv;
                crate::tester::said::decided(&raw, "training", None);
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
                crate::tester::said::decided(&raw, "stop", None);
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
                crate::tester::said::decided(&raw, "closed_task", Some(&request));
                settle(&ui, &current);
                transcript.aside_last();
            }
            Intent::Command(mut request, quick) => {
                let task_settings = settings.clone();
                // Busy until this task finishes (the guard moves into its thread).
                let task_busy = ui.busy();
                // A task starting closes Pano's open question (answering.rs).
                crate::answering::close();
                // What the person asked, as said (recordings keep it with the steps: actor.rs).
                let asked_for = request.clone();
                crate::tester::said::decided(&raw, route, Some(&request));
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
