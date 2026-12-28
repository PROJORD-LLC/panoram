//! What the controller handles on this computer before the router: going to sleep, Pano's own
//! controls and settings, answers to its yes-or-no questions, and requests with set phrases
//! (voices, names, training, connectors, media, plans, care, the chat, the bar, recording, a
//! ringing timer, stop). Each is a handler in [`HANDLERS`], tried in order; the first that takes
//! what was said ends the turn. Anything none of them takes goes on to the router.

use super::{offer_training, rename_by_voice, sign_in_by_voice, voice_print_by_voice, Asked, SignedIn};
use super::setup::{ai_by_voice, AiStart};
use super::{away_from_what_is_in_front, change_name, learn_name_sound, waiting_for_yes};
use crate::router;
use crate::ui_state::UiHandle;
use crate::{ears, voice};
use crossbeam_channel::Receiver;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the controller keeps between turns for these handlers.
#[derive(Default)]
pub(super) struct State {
    /// Something to handle next instead of listening: said while one of Pano's questions was up
    /// and not an answer, the router's phrase for one of Pano's controls, or what was asked with
    /// Pano's name while asleep.
    pub handed_back: Option<ears::Heard>,
    /// When the voices were last listed: a bare name right after picks one.
    pub voices_offered: Option<Instant>,
    /// Questions waiting for a spoken yes: "Delete it?" (delete my data), "Forget them?" (forget
    /// what you've learned, care.rs) and "Leave?" (the Training Program). Each is answered by the
    /// next thing said, and stays open until then unless Pano says something else first.
    pub pending_delete: Option<Asked>,
    pub pending_forget: Option<Asked>,
    pub pending_leave: Option<Asked>,
    /// The chat page last shown by voice, and when: "earlier" goes back from it.
    pub chat_page: Option<(usize, Instant)>,
    /// When Pano asked where to move its bar: the next answer can be just a place.
    pub asked_where: Option<Instant>,
}

/// What the handlers work with for one turn.
pub(super) struct Local<'a> {
    pub ui: &'a UiHandle,
    pub speak: &'a voice::Speak,
    pub echo: &'a Arc<voice::Echo>,
    pub running: &'a Arc<AtomicBool>,
    pub rx: &'a Receiver<ears::Heard>,
    pub asleep: &'a AtomicBool,
    pub off_reason: &'a Mutex<String>,
    /// Whether any task is running (lanes.rs).
    pub busy: bool,
    pub transcript: &'a crate::conversation::Recent,
    pub state: &'a mut State,
}

/// What was said this turn.
pub(super) struct Said<'a> {
    pub raw: &'a str,
    /// The sound of it, for learning how a name is said (phones/).
    pub audio: &'a [f32],
    /// Whisper was sure these were words, and the user's own voice.
    pub sure: bool,
    /// `raw` is the router's phrase for one of Pano's controls, not the user's words.
    pub replayed: bool,
    /// This answers the question waiting for a yes of the same name.
    pub answers_delete: bool,
    pub answers_forget: bool,
    pub answers_leave: bool,
}

/// What the controller does once a handler took what was said.
#[derive(Debug, PartialEq)]
pub(super) enum Flow {
    /// Listen for the next thing said.
    Next,
    /// Stop: Panoram goes to sleep.
    Stop,
}

/// None: not this handler's, so the next one is tried.
type Handler = fn(&mut Local, &Said) -> Option<Flow>;

/// In the order they're tried: earlier ones win when two would take the same words.
const HANDLERS: &[Handler] = &[
    sleep,
    guard_answer,
    voice_print,
    voice_toggle,
    language,
    voices_list,
    voice_try,
    voice_switch,
    song,
    old_voice,
    delete_answer,
    forget_answer,
    leave_answer,
    rename,
    name,
    training,
    connectors,
    media,
    plans,
    care,
    chat,
    settings_list,
    projord_sign_in,
    own_ai_switch,
    settings_models,
    settings_change,
    reopen,
    bar,
    record,
    ring,
    stop,
];

/// Runs the handlers in order until one takes what was said.
pub(super) fn handle(l: &mut Local, s: &Said) -> Option<Flow> {
    HANDLERS.iter().find_map(|h| h(l, s))
}

const DONE: Option<Flow> = Some(Flow::Next);

impl Local<'_> {
    /// Says `text` even with spoken replies off: an answer to something asked by voice.
    fn say_always(&self, text: &str) {
        let _ = self.speak.send(format!("{}{}", voice::ALWAYS, text));
    }

    /// Shows and says `text` as a reply.
    fn reply(&self, text: String) {
        self.ui.message(text.clone());
        let _ = self.speak.send(text);
    }

    /// Keeps what was said in the conversation.
    fn keep(&self, raw: &str) {
        self.transcript.push(raw.to_string());
    }

    fn decided(&self, text: &str, route: &str, detail: Option<&str>) {
        crate::tester::said::decided(text, route, detail);
    }
}

/// "Pano, go to sleep", "turn off", "shut down", "stop listening" (part K; all the same since
/// December 22, 2026): the bar closes and Panoram listens for its name only (sleep.rs, main.rs),
/// so it keeps running and wakes only when called. Checked first, before the router, so it works
/// even while a task is running and never waits on the network. Only Quit Panoram, from its icon
/// by the clock, turns it fully off.
fn sleep(l: &mut Local, s: &Said) -> Option<Flow> {
    let raw = s.raw;
    if !(crate::sleep::asks_sleep(raw) || router::is_turn_off(raw)) {
        return None;
    }
    l.ui.user(raw.to_string());
    l.echo.hush();
    crate::lanes::stop_all();
    l.asleep.store(true, Ordering::Relaxed);
    if let Ok(mut r) = l.off_reason.lock() {
        *r = "asleep".into();
    }
    l.ui.log("Going to sleep by voice: listening for Pano's name only.");
    l.ui.clear_caption();
    l.decided(raw, "sleep", None);
    l.running.store(false, Ordering::Relaxed);
    l.ui.status("Asleep");
    Some(Flow::Stop)
}

/// The answer to a click or key press Pano held to ask about (screen_guard.rs): a yes lets it go
/// ahead; anything else cancels it, and what isn't a plain yes or no is handled after.
fn guard_answer(l: &mut Local, s: &Said) -> Option<Flow> {
    // The router's phrase for something said (engine.rs replay) is an AI's words, not the user's:
    // it never answers the door's question (docs/ACTIONS.md: only the user's spoken yes grants it).
    if s.replayed {
        return None;
    }
    if crate::screen_guard::hear(s.raw, s.sure) != crate::screen_guard::Heard::Answered {
        return None;
    }
    crate::tester::said::decided(s.raw, "guard_answer", None);
    l.ui.user(s.raw.to_string());
    l.keep(s.raw);
    DONE
}

/// "Only answer my voice" / "forget my voice" / "is voice print on?" (voiceprint.rs): asked for
/// only by the person, never prompted. The Training Program's record gets only that it was asked.
fn voice_print(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::voiceprint::{self as vp, Ask};
    let asked = vp::ask(s.raw)?;
    // Deleting the voice print weakens the door's yes: only the user's own words, never the router's phrase.
    if s.replayed && matches!(asked, Ask::Off) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    l.echo.hush();
    l.decided("(about the voice print)", "voiceprint", None);
    let said = match asked {
        Ask::Off => {
            if vp::forget() {
                l.ui.log("Voice print deleted by voice.");
                vp::OFF
            } else {
                vp::OFF_NONE
            }
        }
        Ask::Status if vp::on() => vp::STATUS_ON,
        Ask::Status => vp::STATUS_OFF,
        Ask::On if vp::on() => vp::ALREADY,
        Ask::On => {
            let say = |text: &str| l.say_always(text);
            l.state.handed_back = voice_print_by_voice(l.ui, l.rx, &say, l.running);
            return DONE;
        }
    };
    l.reply(said.to_string());
    DONE
}

/// "Turn on voice replies" / "be quiet": a setting, handled here (before "stop talking" could be
/// taken as a stop). The settings checkbox follows it.
fn voice_toggle(l: &mut Local, s: &Said) -> Option<Flow> {
    let on = router::voice_toggle(s.raw)?;
    l.ui.user(s.raw.to_string());
    voice::set_enabled(on);
    if on {
        l.reply("Voice replies are on.".into());
    } else {
        l.echo.hush();
        l.ui.message("Voice replies off");
    }
    l.ui.log(if on { "Voice replies turned on by voice." } else { "Voice replies turned off by voice." });
    l.decided(s.raw, "voice_toggle", None);
    l.keep(s.raw);
    DONE
}

/// Another language, asked for in any of Pano's languages (lang/mod.rs; the router hands other
/// wordings back as "speak LANGUAGE"): its voice is fetched now, then the engine starts again on
/// its speech model (main.rs), which says so in the new language.
fn language(l: &mut Local, s: &Said) -> Option<Flow> {
    let lang = crate::lang::asks_switch(s.raw)?;
    let ui = l.ui;
    ui.user(s.raw.to_string());
    l.decided(s.raw, "language", None);
    l.keep(s.raw);
    // It sets the default too, so "speak Spanish" in a Spanish conversation still counts.
    if lang.code == crate::lang::current().code && lang.code == crate::lang::default().code {
        ui.message(format!("I'm already speaking {}.", lang.own_name));
        return DONE;
    }
    if lang.code != "en" {
        ui.message(format!("Getting my {} voice ready\u{2026}", lang.own_name));
        let status = |s: String| ui.caption(s);
        let ready = crate::voices::ensure_pack(lang.code, &status)
            .map_err(|e| format!("{e:#}"))
            .and_then(|_| voice::model(&status).and_then(|m| m.add_language(lang.code).map(|_| ()).map_err(|e| format!("{e:#}"))));
        if let Err(e) = ready {
            ui.error(format!("Couldn't get the {} voice: {e}", lang.english_name));
            ui.warning("I couldn't download that voice. Check the internet connection and ask me again.");
            return DONE;
        }
    }
    crate::settings::ask(crate::settings::Change::Language(lang.code));
    ui.log(format!("Language changed by voice to {}.", lang.english_name));
    DONE
}

/// Pano's voices (voices.rs): "what voices are there?", each saying hello in its own voice.
fn voices_list(l: &mut Local, s: &Said) -> Option<Flow> {
    if !crate::voices::asks_list(s.raw) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    l.echo.hush();
    let lines = crate::voices::list_lines(&voice::voice());
    l.ui.message(lines.iter().map(|(_, l)| l.as_str()).collect::<Vec<_>>().join("\n"));
    let _ = l.speak.send(voice::in_voices(&lines));
    l.state.voices_offered = Some(Instant::now());
    l.decided(s.raw, "voices", None);
    l.keep(s.raw);
    DONE
}

/// "Let me hear Fenrir": a sample, no switch.
fn voice_try(l: &mut Local, s: &Said) -> Option<Flow> {
    let v = crate::voices::asks_try(s.raw)?;
    l.ui.user(s.raw.to_string());
    l.echo.hush();
    let line = crate::voices::sample_line(v);
    l.ui.message(line.clone());
    let _ = l.speak.send(voice::in_voices(&[(v.id, line)]));
    l.state.voices_offered = Some(Instant::now());
    l.decided(s.raw, "voice_try", None);
    l.keep(s.raw);
    DONE
}

/// "Switch to the British man's voice", or a bare name just after the voices were listed.
fn voice_switch(l: &mut Local, s: &Said) -> Option<Flow> {
    let offered = l.state.voices_offered.filter(|t| t.elapsed() < Duration::from_secs(60));
    let v = crate::voices::asks_switch(s.raw).or_else(|| offered.and_then(|_| crate::voices::named(s.raw)))?;
    l.state.voices_offered = None;
    l.ui.user(s.raw.to_string());
    l.echo.hush();
    voice::set_voice(v.id);
    voice::set_old_computer(false);
    let text = format!("Okay. This is {}, {}.", v.name, v.who);
    l.ui.message(text.clone());
    // Answered in the new voice, even with spoken replies off: that's what was asked.
    l.say_always(&text);
    l.ui.log(format!("Voice changed by voice to {}.", v.id));
    l.decided(s.raw, "voice_switch", None);
    l.keep(s.raw);
    DONE
}

/// The easter egg (daisy.rs): a song.
fn song(l: &mut Local, s: &Said) -> Option<Flow> {
    if !crate::daisy::asks_song(s.raw) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    l.echo.hush();
    let (song, starts) = crate::daisy::sing();
    if voice::play(l.echo, &song, &crate::daisy::LYRICS.join(" ")) {
        let (ui, echo) = (l.ui.clone(), l.echo.clone());
        let _ = std::thread::Builder::new().name("song".into()).spawn(move || {
            let t0 = Instant::now();
            for (line, at) in crate::daisy::LYRICS.iter().zip(&starts) {
                let wait = Duration::from_secs_f32(*at).saturating_sub(t0.elapsed());
                std::thread::sleep(wait);
                if echo.cut_or_hushed() {
                    return;
                }
                ui.message(line.to_string());
            }
            std::thread::sleep(Duration::from_secs_f32((song.len() as f32 / 24_000.0 - t0.elapsed().as_secs_f32()).max(0.0)));
            echo.done_playing();
        });
    } else {
        l.ui.message(crate::daisy::LYRICS.join("\n"));
    }
    l.decided(s.raw, "song", None);
    l.keep(s.raw);
    DONE
}

/// The old computer voice (daisy.rs), on or off.
fn old_voice(l: &mut Local, s: &Said) -> Option<Flow> {
    let on = crate::daisy::asks_old_voice(s.raw)?;
    l.ui.user(s.raw.to_string());
    voice::set_old_computer(on);
    let text = crate::daisy::old_voice_line(s.raw, on);
    l.ui.message(text);
    l.say_always(text);
    l.decided(s.raw, "old_voice", None);
    l.keep(s.raw);
    DONE
}

/// The answer to "Delete it?": only a clear yes deletes; anything else cancels.
fn delete_answer(l: &mut Local, s: &Said) -> Option<Flow> {
    if !s.answers_delete {
        return None;
    }
    l.ui.user(s.raw.to_string());
    let said = if crate::care::confirms_delete(s.raw) {
        crate::care::queue(crate::care::Request::DeleteData);
        "Deleting your data\u{2026}"
    } else {
        crate::care::DELETE_CANCELLED
    };
    l.reply(said.to_string());
    l.keep(s.raw);
    DONE
}

/// The answer to "Forget them?": only a clear yes forgets; anything else keeps them.
fn forget_answer(l: &mut Local, s: &Said) -> Option<Flow> {
    if !s.answers_forget {
        return None;
    }
    l.ui.user(s.raw.to_string());
    let said = if crate::care::confirms_forget(s.raw) {
        crate::care::forget_learned()
    } else {
        crate::care::FORGET_CANCELLED.to_string()
    };
    l.reply(said);
    l.keep(s.raw);
    DONE
}

/// The answer to "Should I stop?" about training: only a yes stops it.
fn leave_answer(l: &mut Local, s: &Said) -> Option<Flow> {
    if !s.answers_leave {
        return None;
    }
    l.ui.user(s.raw.to_string());
    if crate::training_voice::confirms_leave(s.raw) {
        l.ui.status("Stopping training");
        let (ui, speak) = (l.ui.clone(), l.speak.clone());
        std::thread::spawn(move || {
            let _busy = ui.busy();
            let (said, ok) = crate::training_voice::leave();
            if ok {
                ui.success(said.clone());
            } else {
                ui.warning(said.clone());
            }
            let _ = speak.send(said);
        });
    } else {
        l.reply(crate::training_voice::LEAVE_CANCELLED.to_string());
    }
    l.keep(s.raw);
    DONE
}

/// "Can I rename you?" / "I'll call you Max" / "go back to Pano" (name.rs). Pano never offers it;
/// asked, it takes the new name, checks it back and keeps it on this computer.
fn rename(l: &mut Local, s: &Said) -> Option<Flow> {
    let asked = crate::name::rename(s.raw)?;
    l.ui.user(s.raw.to_string());
    l.decided(s.raw, "rename", None);
    l.keep(s.raw);
    let say = |text: &str| {
        let _ = l.speak.send(text.to_string());
    };
    rename_by_voice(l.ui, l.rx, &say, l.running, asked);
    DONE
}

/// "Call me Sam" / "what's my name?" / "forget my name" (profile.rs): on this computer only.
fn name(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::profile::Ask;
    let asked = crate::profile::ask(s.raw)?;
    l.ui.user(s.raw.to_string());
    let said = match asked {
        Ask::Set(n, part) => {
            change_name(l.ui, l.speak, n, part);
            l.decided("(about the user's name)", "name", None);
            return DONE;
        }
        Ask::What => match crate::profile::name() {
            Some(n) => format!("I call you {n}. If you'd like something else, just tell me."),
            None => "You haven't told me your name. If you'd like me to use it, just tell me what to call you.".to_string(),
        },
        Ask::Forget => {
            crate::profile::forget_name();
            "Okay, I've forgotten your name.".to_string()
        }
        // "It's pronounced Muhammad": how the name sounds, from how they just said it.
        Ask::Sound(n) => {
            l.decided("(about the user's name)", "name", None);
            l.keep(s.raw);
            let say = |text: &str| {
                let _ = l.speak.send(text.to_string());
            };
            if learn_name_sound(l.ui, l.rx, &say, l.running, &n, s.audio.to_vec(), s.raw) == super::setup::Learned::Kept {
                let done = crate::lang::tr(super::setup::SOUND_KEPT).into_owned();
                l.ui.success(done.clone());
                say(&done);
            }
            return DONE;
        }
    };
    l.reply(said);
    l.decided("(about the user's name)", "name", None);
    DONE
}

/// Training by voice (training_voice.rs).
fn training(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::training_voice::{self as tv, Ask};
    let member = crate::tester::joined();
    let asked = tv::ask(s.raw).filter(|a| member || !a.members_only())?;
    l.ui.user(s.raw.to_string());
    let said = match asked {
        Ask::Status => tv::status(),
        Ask::Join if member && crate::tester::terms_current() => tv::ALREADY.to_string(),
        Ask::Join if crate::tester::unsupported().is_some() => crate::tester::unsupported().unwrap_or_default().to_string(),
        Ask::Join if !tv::open_here() => tv::NOT_HERE.to_string(),
        Ask::Join => {
            l.decided(s.raw, "training", None);
            l.keep(s.raw);
            crate::lanes::stop_all();
            let say = |text: &str| l.say_always(text);
            l.state.handed_back = offer_training(l.ui, l.rx, &say, l.running, crate::skill::front_program(), None, true);
            return DONE;
        }
        _ if !member => tv::NOT_JOINED.to_string(),
        Ask::Leave => tv::LEAVE_QUESTION.to_string(),
        Ask::Block(name) => tv::block(&name),
        Ask::Unblock(name) => tv::unblock(&name),
        Ask::DeleteLast => tv::delete_last(),
    };
    l.ui.message(said.clone());
    if said == tv::LEAVE_QUESTION {
        l.state.pending_leave = waiting_for_yes(l.ui);
    }
    let _ = l.speak.send(said.replace('\u{2022}', ""));
    l.decided(s.raw, "training", None);
    l.keep(s.raw);
    DONE
}

/// Connecting, disconnecting and listing services in the usual words; other wordings go to the
/// AI, which has the same as tools. So does connecting a service with a sign-in of its own: the AI
/// can click through it for the person. Signed out of Projord there's no AI, so it connects here.
fn connectors(l: &mut Local, s: &Said) -> Option<Flow> {
    let asked = crate::connectors::ask(s.raw).filter(|a| !(crate::account::is_signed_in() && crate::connectors::has_sign_in(a)))?;
    l.ui.user(s.raw.to_string());
    let said = crate::connectors::handle(asked, l.ui, l.speak);
    // Empty when the door asks its own question (an unchecked server's warning).
    if !said.is_empty() {
        l.reply(said);
    }
    l.decided(s.raw, "connectors", None);
    l.keep(s.raw);
    DONE
}

/// "Pause", "skip", "what's playing?" for whatever is playing (media.rs). With nothing playing,
/// it goes to the AI as usual.
fn media(l: &mut Local, s: &Said) -> Option<Flow> {
    let asked = crate::media::ask(s.raw)?;
    if asked == crate::media::Ask::Close && crate::widgets::checkout::close() {
        l.ui.user(s.raw.to_string());
        l.ui.message("Okay, the checkout's closed.");
        l.keep(s.raw);
        return DONE;
    }
    let said = crate::media::answer(asked)?;
    // Done by rule, with no model (actor.rs).
    crate::actor::rule_step(s.raw, "done");
    l.ui.user(s.raw.to_string());
    if !said.is_empty() {
        l.reply(said);
    }
    l.decided(s.raw, "media", None);
    l.keep(s.raw);
    DONE
}

/// "How much usage do I have left?", "what plans are there?", "how much is Pro?", "show me the
/// plans" (projord.rs), answered by Projord's connector with the list widget (connectors/
/// builtin.rs). Fetched live, so answered in the background.
fn plans(l: &mut Local, s: &Said) -> Option<Flow> {
    let asked = crate::projord::ask(s.raw)?;
    l.ui.user(s.raw.to_string());
    l.decided(s.raw, "plans", None);
    l.keep(s.raw);
    let (ui, speak, heard) = (l.ui.clone(), l.speak.clone(), l.transcript.clone());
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
    DONE
}

/// "Delete my data", "show my lessons", "how much have I spent?" (care.rs).
fn care(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::care::Ask;
    let asked = crate::care::ask(s.raw)?;
    l.ui.user(s.raw.to_string());
    let said = match asked {
        Ask::DeleteData => crate::care::DELETE_QUESTION.to_string(),
        Ask::Lessons => crate::care::open_lessons(),
        Ask::ForgetLast => crate::care::forget_last(),
        // A question before something destructive: red, and up until it's answered.
        Ask::Forget => match crate::care::forget_question() {
            Some(q) => {
                l.ui.confirm(q.clone());
                l.state.pending_forget = waiting_for_yes(l.ui);
                let _ = l.speak.send(q);
                l.keep(s.raw);
                return DONE;
            }
            None => crate::care::NOTHING_LEARNED.to_string(),
        },
        // On Projord's AI nothing is spent: what's left of Projord usage instead.
        Ask::Spending => crate::projord::usage_answer(),
        // Deleting the Projord account: the door asks, on a thread of its own so the answer can
        // be heard here, and the account is deleted only on the spoken yes.
        Ask::DeleteAccount => {
            l.decided(s.raw, "care", None);
            l.keep(s.raw);
            let (ui, speak) = (l.ui.clone(), l.speak.clone());
            let _ = std::thread::Builder::new().name("delete-account".into()).spawn(move || {
                let cancel = Arc::new(AtomicBool::new(false));
                let said = crate::care::delete_account(&ui, &speak, &cancel);
                if !said.is_empty() {
                    ui.message(said.clone());
                    let _ = speak.send(said);
                }
            });
            return DONE;
        }
        // Off this thread: each asks Projord first, and adding a computer waits for the door's answer.
        Ask::AddEmail | Ask::AddPasskey | Ask::AddComputer => {
            l.decided(s.raw, "care", None);
            l.keep(s.raw);
            let (ui, speak) = (l.ui.clone(), l.speak.clone());
            let _ = std::thread::Builder::new().name("account-page".into()).spawn(move || {
                let said = match asked {
                    Ask::AddEmail => crate::care::open_account_page(crate::account::EMAILS_PAGE, crate::care::EMAIL_PAGE_OPEN), // gate: the browser opens it
                    Ask::AddPasskey => crate::care::open_account_page(crate::account::PASSKEYS_PAGE, crate::care::PASSKEY_PAGE_OPEN), // gate: the browser opens it
                    _ => crate::care::add_computer(&ui, &speak, &Arc::new(AtomicBool::new(false))),
                };
                if !said.is_empty() {
                    ui.message(said.clone());
                    let _ = speak.send(said);
                }
            });
            return DONE;
        }
        Ask::KeepAccount => {
            l.decided(s.raw, "care", None);
            l.keep(s.raw);
            let (ui, speak) = (l.ui.clone(), l.speak.clone());
            let _ = std::thread::Builder::new().name("keep-account".into()).spawn(move || {
                let said = {
                    let _busy = ui.busy();
                    crate::care::keep_account()
                };
                ui.message(said.clone());
                let _ = speak.send(said);
            });
            return DONE;
        }
    };
    l.ui.message(said.clone());
    if asked == Ask::DeleteData {
        l.state.pending_delete = waiting_for_yes(l.ui);
    }
    let _ = l.speak.send(said);
    if asked != Ask::DeleteData {
        l.decided(s.raw, "care", None);
    }
    l.keep(s.raw);
    DONE
}

/// "Show the chat" / "earlier": what was said this session, in the bar (history.rs). Not added to
/// the chat itself.
fn chat(l: &mut Local, s: &Said) -> Option<Flow> {
    let earlier = l.state.chat_page.filter(|(_, at)| at.elapsed() < Duration::from_secs(45)).is_some() && crate::history::wants_earlier(s.raw);
    if !(crate::history::wants_chat(s.raw) || earlier) {
        return None;
    }
    let n = if earlier { l.state.chat_page.map_or(0, |(n, _)| n + 1) } else { 0 };
    match crate::history::page(&l.ui.snapshot().log, n) {
        Some(text) => {
            l.ui.message(text);
            l.state.chat_page = Some((n, Instant::now()));
        }
        None => {
            l.ui.message("That's the start of the chat.");
            l.state.chat_page = None;
        }
    }
    l.decided(s.raw, "chat", None);
    DONE
}

/// "What are my settings?": settings by voice (settings.rs), handled here with no network.
fn settings_list(l: &mut Local, s: &Said) -> Option<Flow> {
    let advanced = crate::settings::wants_advanced(s.raw);
    if !(crate::settings::wants_list(s.raw) || advanced) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    let text = if advanced { crate::settings::advanced() } else { crate::settings::list() };
    l.ui.message(text.clone());
    let _ = l.speak.send(text.replace('\u{2022}', ""));
    l.decided(s.raw, "settings", None);
    l.keep(s.raw);
    DONE
}

/// "Use my account": this computer moves to a Projord account the person already has, approved
/// on Projord's page, here in the bar.
fn projord_sign_in(l: &mut Local, s: &Said) -> Option<Flow> {
    if !crate::connect::wants_projord_sign_in(s.raw) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    l.decided(s.raw, "settings", None);
    l.keep(s.raw);
    let say = |text: &str| {
        let _ = l.speak.send(text.to_string());
    };
    if let SignedIn::Yes = sign_in_by_voice(l.ui, l.rx, &say, l.running) {
        l.ui.success(crate::connect::ACCOUNT_SWITCHED);
        say(crate::connect::ACCOUNT_SWITCHED);
    }
    DONE
}

/// "Use my own AI", "use my OpenAI key", "use Projord's AI", "pair a different model": the AI
/// Pano uses (own_ai.rs). A key kept here already or Projord's AI switches at once; otherwise
/// Pano asks which, and finds a model on this computer or takes a new key ([`ai_by_voice`]). The
/// window keeps the choice and starts again with it, saying what it's connected to.
fn own_ai_switch(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::own_ai::{self as own, Choice, Kind, Switch};
    let asked = own::switch_request(s.raw)?;
    l.ui.user(s.raw.to_string());
    l.decided(s.raw, "settings", None);
    l.keep(s.raw);
    let cfg = crate::config::Config::load();
    // Handed to the window, which starts again with it; one in use already is only said.
    let hand = |c: Choice| {
        if own::apply(&mut cfg.clone(), &c) {
            let line = own::chosen_line(&c);
            own::deliver(c, Some(line));
        } else {
            l.reply(own::already_line(&c));
        }
    };
    let start = match asked {
        Switch::Projord => {
            hand(Choice::Projord);
            return DONE;
        }
        Switch::Own(Some(k)) if k != Kind::Local && cfg.has_key(k) => {
            hand(Choice::Key(k));
            return DONE;
        }
        Switch::Own(Some(Kind::Local)) if cfg.local_ai.is_some() => {
            hand(Choice::Local(cfg.local_ai.clone().expect("checked")));
            return DONE;
        }
        Switch::Own(k) => AiStart::Own(k),
        Switch::OtherLocal => AiStart::OtherLocal,
    };
    let say = |text: &str| l.say_always(text);
    if let Some(c) = ai_by_voice(l.ui, l.rx, &say, l.running, false, start) {
        hand(c);
    }
    DONE
}

/// "What models are there?": how Projord picks them.
fn settings_models(l: &mut Local, s: &Said) -> Option<Flow> {
    if !crate::settings::wants_models(s.raw) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    let text = crate::settings::models_text();
    l.ui.message(text.clone());
    let _ = l.speak.send(text.replace('\u{2022}', ""));
    l.decided(s.raw, "settings", None);
    l.keep(s.raw);
    DONE
}

/// "Turn off spoken replies" / "use OpenAI": the window saves and applies changes.
fn settings_change(l: &mut Local, s: &Said) -> Option<Flow> {
    let change = crate::settings::change(s.raw)?;
    l.ui.user(s.raw.to_string());
    let (said, done) = crate::settings::ask(change.clone());
    if let crate::settings::Change::SpeakReplies(on) = change {
        // At once, so this reply follows the new setting.
        voice::set_enabled(on);
        if !on {
            l.echo.hush();
        }
    }
    if done {
        l.ui.log(format!("Setting changed by voice: {change:?}"));
        if change.restarts() {
            // This engine stops for the new one, which says so (main.rs).
            l.keep(s.raw);
            return DONE;
        }
        l.ui.message(said.clone());
    } else {
        l.ui.warning(said.clone());
    }
    let _ = l.speak.send(said);
    l.decided(s.raw, "settings", None);
    l.keep(s.raw);
    DONE
}

/// Pano offered to open windows that closed during its task (truth.rs): a yes opens them.
fn reopen(l: &mut Local, s: &Said) -> Option<Flow> {
    if !crate::truth::offer_waiting() {
        return None;
    }
    let yes = crate::screen_guard::answer(s.raw)?;
    // A no answers the offer only when it leads ("No thanks.", "Don't."). "I'm not asking you to
    // do anything, I'm asking if I'm in the training program" is something else: the offer is
    // let go and what they said goes on as usual.
    if !yes && !crate::truth::leads_with_no(s.raw) {
        crate::truth::take_offer();
        return None;
    }
    l.ui.user(s.raw.to_string());
    let wins = crate::truth::take_offer();
    let said = if yes { crate::truth::reopen(&wins) } else { "Okay, I'll leave them closed.".to_string() };
    l.reply(said);
    l.decided(s.raw, "reopen", None);
    l.keep(s.raw);
    DONE
}

/// "Pano, clear" / "move to the bottom right": the island bar, handled here at once. A move the
/// router recognised but whose spot nothing here could read ("pano move to the …") is out of the
/// way: moving Pano is never a task for the AI.
fn bar(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::ui_state::BarCommand;
    let raw = s.raw;
    let where_answer = l
        .state
        .asked_where
        .take()
        .filter(|t| t.elapsed() < Duration::from_secs(30))
        .and_then(|_| router::bar_command(&format!("pano move {raw}"), true))
        .filter(|c| *c != BarCommand::OutOfTheWay);
    let cmd = router::bar_command(raw, l.ui.captions().spoke_recently())
        .or(where_answer)
        .or_else(|| (s.replayed && raw.to_lowercase().starts_with("pano move")).then_some(BarCommand::OutOfTheWay))?;
    l.ui.user(raw.to_string());
    l.decided(raw, "bar", None);
    let cmd = match cmd {
        BarCommand::OutOfTheWay => match away_from_what_is_in_front() {
            Some(c) => c,
            None => {
                // Nothing to go by (no window or pointer could be read): ask.
                l.state.asked_where = Some(Instant::now());
                l.reply("Where would you like me to go?".to_string());
                l.keep(raw);
                return DONE;
            }
        },
        c => c,
    };
    l.ui.captions().command(cmd);
    crate::truth::moved_self();
    l.ui.log(format!("Bar: {cmd:?}"));
    l.keep(raw);
    DONE
}

/// "Record me playing Minecraft" / "stop recording": training data, handled here without the AI.
fn record(l: &mut Local, s: &Said) -> Option<Flow> {
    use crate::recorder::Voice;
    let cmd = crate::recorder::voice(s.raw, &crate::recorder::titles())?;
    let ui = l.ui;
    ui.user(s.raw.to_string());
    let said = match cmd {
        Voice::Start { game } => match crate::recorder::start(&game) {
            Ok(()) => {
                let game = if game.is_empty() { "the game".to_string() } else { game };
                ui.log(format!("Recording training data: {game}."));
                format!("Recording. Switch to {game} and play, and tell me when you're done.")
            }
            Err(e) => format!("{e:#}"),
        },
        Voice::Stop => {
            if crate::recorder::is_active() {
                crate::recorder::stop();
                ui.log("Recording stopped.");
                "Recording stopped and saved.".to_string()
            } else {
                "Nothing is being recorded.".to_string()
            }
        }
        Voice::Pause | Voice::Resume if !crate::tester::joined() => {
            "Only the Training Program's recording can be paused, and you haven't joined it.".to_string()
        }
        Voice::Pause => {
            crate::tester::set_paused(true);
            ui.log("Tester recording paused.");
            "Recording paused. Let me know when you'd like me to go on.".to_string()
        }
        Voice::Resume => {
            crate::tester::set_paused(false);
            ui.log("Tester recording resumed.");
            "Recording again.".to_string()
        }
    };
    l.reply(said);
    l.decided(s.raw, "record", None);
    l.keep(s.raw);
    DONE
}

/// The router's phrase for a reply that only stops a ring or asks for it again later ("stop the
/// ring", "snooze the ring for 5 minutes"), handed back by the router or said as it is. Anything
/// else said to Pano stops the ring too (engine.rs `attention`); only a snooze rings it again.
/// Running tasks carry on either way.
fn ring(l: &mut Local, s: &Said) -> Option<Flow> {
    let control = crate::clock::ring_control(s.raw)?;
    let ringing = crate::chime::ringing();
    if !ringing && !s.replayed {
        return None;
    }
    l.ui.user(s.raw.to_string());
    l.keep(s.raw);
    if !ringing {
        // Stopped meanwhile (Esc, something else said): nothing left to do.
        l.ui.log("Nothing is ringing any more.");
        l.decided(s.raw, "stop", Some("timer_ring"));
        return DONE;
    }
    match control {
        crate::clock::RingControl::Snooze(after) => {
            let d = crate::clock::snooze(after)?;
            l.decided(s.raw, "stop", Some("snooze"));
            let line = crate::clock::say::snoozed(crate::lang::current().code, d);
            l.ui.message(line.clone());
            l.transcript.pano(&line);
            let _ = l.speak.send(voice::reply(line));
        }
        crate::clock::RingControl::Stop => {
            if crate::chime::stop_ring() {
                l.ui.log("Stopped the ring.");
            }
            l.decided(s.raw, "stop", Some("timer_ring"));
        }
    }
    DONE
}

/// Instant local interrupt: never wait on the network to stop the hands.
fn stop(l: &mut Local, s: &Said) -> Option<Flow> {
    if !router::is_stop_phrase(s.raw) {
        return None;
    }
    l.ui.user(s.raw.to_string());
    // Something was stopped (a task, Pano talking, the metronome): the stop chime says it was.
    let clicks = crate::connectors::metronome::stop();
    if l.busy || l.echo.speaking() || clicks {
        crate::chime::play(crate::chime::Sound::Stopped);
    }
    l.echo.hush();
    l.ui.clear_caption();
    // A ringing timer or alarm stops too, as everything else does.
    if crate::chime::stop_ring() {
        l.ui.log("Stopped the ring.");
    }
    // A spoken stop stops every task (owner, Dec 26, 2026).
    if crate::lanes::stop_all() > 0 {
        l.ui.log("Stopping every task.");
        l.ui.status("Listening");
    }
    l.decided(s.raw, "stop", None);
    l.keep(s.raw);
    DONE
}

#[cfg(test)]
mod door_answer_tests {
    /// Only the user's own words answer the door: the router's replayed phrase is turned away before
    /// `screen_guard::hear`, and before a voice print is deleted (docs/ACTIONS.md, rule 2).
    #[test]
    fn the_routers_phrase_never_answers_the_door() {
        let src = include_str!("local.rs");
        let body = |f: &str| {
            let at = src.find(&format!("fn {f}(")).expect(f);
            &src[at..at + 600.min(src.len() - at)]
        };
        let g = body("guard_answer");
        assert!(g.find("s.replayed").unwrap() < g.find("screen_guard::hear").unwrap());
        let v = body("voice_print");
        assert!(v.contains("s.replayed && matches!(asked, Ask::Off)"));
        let e = include_str!("../engine.rs");
        assert!(e.contains("let sure = !h.doubtful && h.mine != Some(false) && !h.over_pano;"));
    }
}
