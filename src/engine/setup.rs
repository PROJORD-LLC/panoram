//! Pano's spoken questions: the setup steps (the terms, the account, what to call the user,
//! signing in, agreeing again to Projord's updated pages) and the questions asked while awake
//! (renaming Pano, the Training Program, a voice print). Each listens through [`next_answer`].

use super::{base_command, CANT_REACH_TRAINING, OFFERED, SLEEP_ASKED};
use crate::meter::VoiceMeter;
use crate::router;
use crate::ui_state::{Tone, UiHandle};
use crate::{ears, voice};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The next thing heard in one of Pano's questions.
pub(super) enum Next {
    /// Something said, for the question to take as its answer (or not).
    Heard(ears::Heard),
    /// A turn-off phrase: the question decides whether Panoram sleeps or hands it back.
    Off(ears::Heard),
    /// Nothing within the wait asked for.
    Idle,
    /// Panoram stopped (Esc, the tray icon, or the microphone did): the question ends.
    Gone,
}

/// How one question listens.
#[derive(Clone, Copy)]
pub(super) struct Listen<'a> {
    pub rx: &'a Receiver<ears::Heard>,
    pub ui: &'a UiHandle,
    pub running: &'a AtomicBool,
    /// A setup step: no other program is being talked about, so a bare "close", "quit" or "exit"
    /// turns Pano off too (router.rs `is_turn_off_in_setup`). Questions asked while awake use the
    /// conversation's check, which needs Pano's name for those.
    pub setup: bool,
    /// Words that stopped Pano by talking over it count. Off where Pano's voice is read whole
    /// (an agreement, interrupt.rs `hold`), so its own "I agree" over it never counts.
    pub talked_over: bool,
    /// Sounds Whisper wasn't sure were words come through, marked doubtful (only the terms take
    /// them, and only to read the terms again).
    pub doubtful: bool,
}

/// Waits for the next thing said that counts, up to `wait` (None: until something is said or
/// Panoram stops). What's said over Pano's voice, and doubtful sounds, are passed over.
///
/// Nothing is checked on a timer: the ears hold the only sender and drop it once Panoram stops
/// (ears.rs), which wakes this at once; `running` is checked again after each wake, so nothing
/// heard after Panoram stopped is taken.
pub(super) fn next_answer(l: &Listen, wait: Option<Duration>) -> Next {
    let until = wait.map(|w| Instant::now() + w);
    loop {
        if !l.running.load(Ordering::Relaxed) {
            return Next::Gone;
        }
        let got = match until {
            Some(t) => l.rx.recv_deadline(t),
            None => l.rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let heard = match got {
            Ok(h) => h,
            Err(RecvTimeoutError::Timeout) => return Next::Idle,
            Err(RecvTimeoutError::Disconnected) => return Next::Gone,
        };
        if !l.running.load(Ordering::Relaxed) {
            return Next::Gone;
        }
        if heard.over_pano && !(l.talked_over && heard.talked_over) {
            // The ears log what was said over Pano without stopping it; this was said over it
            // and did stop it, but this question doesn't take it.
            if heard.talked_over {
                l.ui.log(format!("Heard \"{}\" while Pano was speaking: not taken as an answer.", heard.text));
            }
            l.ui.clear_caption();
            continue;
        }
        // Never an answer that changes anything, a turn-off included.
        if heard.doubtful {
            if l.doubtful {
                return Next::Heard(heard);
            }
            l.ui.clear_caption();
            continue;
        }
        let off = if l.setup { router::is_turn_off_in_setup(&heard.text) } else { router::is_turn_off(&heard.text) };
        return if off { Next::Off(heard) } else { Next::Heard(heard) };
    }
}

/// Turned off by voice in a question: Panoram goes to sleep, as it does from the conversation
/// (main.rs plays the sleep chime), and listens for its name.
fn sleep_by_voice(running: &AtomicBool) {
    SLEEP_ASKED.store(true, Ordering::Relaxed);
    running.store(false, Ordering::Relaxed);
    crate::voice::SPEECH.notify();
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
pub(super) fn agree_by_voice(install_id: &str, ui: &UiHandle, running: &Arc<AtomicBool>, voice_meter: Arc<VoiceMeter>, connected: bool) {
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
    // Pano's voice starting or stopping, or Pano turned off, wakes these waits (voice::SPEECH).
    let speech = &crate::voice::SPEECH;
    let off = || !running.load(Ordering::Relaxed);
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
                speech.wait_timeout_until(Duration::from_millis(1500), || off() || echo.speaking());
                speech.wait_timeout_until(Duration::from_secs(30).saturating_sub(started.elapsed()), || off() || !echo.speaking());
                break;
            }
            say(&step);
            let words = step.split_whitespace().count() as u64;
            let started = Instant::now();
            let read = Duration::from_millis(1200 + words * 260);
            // Wait for the voice to start (it may be busy with the previous line), then to finish,
            // and for the line's reading time.
            speech.wait_timeout_until(Duration::from_millis(1500), || off() || echo.speaking());
            speech.wait_timeout_until((read * 3).saturating_sub(started.elapsed()), || off() || !echo.speaking());
            speech.wait_timeout_until(read.min(Duration::from_millis(1500 + words * 120)).saturating_sub(started.elapsed()), off);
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

    // Already agreed, with no Projord account yet: it's made, then the name if not asked yet.
    if agreement::accepted() {
        ears::take_doubtful(false);
        account_by_voice(ui, &say);
        choose_ai(ui, &rx, &say, running);
        if !crate::profile::name_asked() && running.load(Ordering::Relaxed) {
            name_by_voice(ui, &rx, &say, running);
        }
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
    // Said over Pano's own voice never counts: it may be Pano saying "I agree" in the notice.
    let listen = Listen { rx: &rx, ui, running, setup: true, talked_over: false, doubtful: true };
    loop {
        let heard = match next_answer(&listen, None) {
            Next::Heard(h) => h,
            Next::Idle => continue,
            Next::Gone => break,
            Next::Off(_) => {
                // Turned off by voice while the terms wait: Pano goes to sleep, as it does
                // anywhere else, and asks again when woken. Stopping outright left the terms up
                // with nothing listening, and no way to agree (Dec 22, 2026).
                sleep_by_voice(running);
                break;
            }
        };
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
            // Leave the line up for its reading time, make the account, then ask what to call
            // them. Then hand over: Pano starts and asks what to do (main.rs), in the same bar.
            std::thread::sleep(Duration::from_millis(3500));
            ears::take_doubtful(false);
            if !connected {
                account_by_voice(ui, &say);
            }
            while rx.try_recv().is_ok() {}
            choose_ai(ui, &rx, &say, running);
            if !crate::profile::name_asked() && running.load(Ordering::Relaxed) {
                name_by_voice(ui, &rx, &say, running);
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

/// Setup's AI step, after the account step, asked once ([`ai_by_voice`]): the choice is said
/// here and kept by the window.
fn choose_ai(ui: &UiHandle, rx: &Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>) {
    if crate::config::Config::load().ai_asked || !running.load(Ordering::Relaxed) {
        return;
    }
    let Some(choice) = ai_by_voice(ui, rx, say, running, true, AiStart::Ask) else { return };
    let line = crate::own_ai::chosen_line(&choice);
    ui.success(line.clone());
    say(&line);
    crate::own_ai::deliver(choice, None);
    std::thread::sleep(Duration::from_millis(1500 + line.split_whitespace().count() as u64 * 300));
    while rx.try_recv().is_ok() {}
}

/// Asked right after the terms: what to call the user (profile.rs). Signed in with a Projord
/// account that has a name, Pano offers that name instead. The name is checked back before it's
/// kept (worded differently each time), and the question can be skipped. Signed in, a name of
/// their own goes on the Projord account too; otherwise it stays on this computer.
pub(super) fn name_by_voice(ui: &UiHandle, rx: &Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>) {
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
        // Turning Pano off ends it at once (voice::SPEECH).
        crate::voice::SPEECH.wait_timeout_until(Duration::from_millis(1500 + words * 350), || !running.load(Ordering::Relaxed));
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
    let listen = Listen { rx, ui, running, setup: true, talked_over: true, doubtful: false };
    loop {
        let heard = match next_answer(&listen, Some(Duration::from_secs(120).saturating_sub(last.elapsed()))) {
            Next::Heard(h) => h,
            // Two minutes without an answer: go on without a name, and don't ask again.
            Next::Idle => {
                profile::skip_name();
                ui.close_notice();
                return;
            }
            Next::Off(_) => {
                sleep_by_voice(running);
                return;
            }
            Next::Gone => return,
        };
        last = Instant::now();
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
        // An account they already have, instead of the one just made: used, then the name again
        // (the account's own, if it has one).
        if crate::connect::wants_projord_sign_in(&heard.text) {
            match sign_in_by_voice(ui, rx, say, running) {
                SignedIn::Off => return,
                SignedIn::Yes => {
                    ui.success(crate::connect::ACCOUNT_SWITCHED.to_string());
                    say(crate::connect::ACCOUNT_SWITCHED);
                    let account_name = crate::account::profile_name().ok().flatten().and_then(|n| profile::first_name(&n));
                    if let Some(n) = account_name {
                        expect(true);
                        ask(&format!("Should I call you {n}?"));
                        checking = Some((n, true));
                        last = Instant::now();
                        continue;
                    }
                }
                SignedIn::No | SignedIn::Cancelled => {}
            }
            match &checking {
                Some((n, _)) => ask(&format!("Should I call you {n}?")),
                None => ask(profile::WHAT_NAME),
            }
            last = Instant::now();
            continue;
        }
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
        // Only a pick the model is sure of is used: an unsure one is asked about again ("was that
        // a yes or a no"), never taken (Dec 25, 2026: an unsure yes saved the name).
        let ai = crate::setup_ai::understand(&crate::setup_ai::Step::Name(checking.as_ref().map(|(n, _)| n.clone())), &heard.text).filter(|m| {
            use crate::setup_ai::Tool;
            // A name given in so many words ("I said call me Muhammad") isn't overruled as off
            // topic or a question; Pano's own controls still come first.
            let cued = profile::named_explicitly(&heard.text);
            // The router model's read is taken as it is: its guards are in setup_ai.rs.
            m.decides || (m.sure && (missed || matches!(m.tool, Tool::Control(_)) || (!cued && matches!(m.tool, Tool::OffTopic | Tool::Answer(_)))))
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
                        sleep_by_voice(running);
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
                // The router model wasn't sure enough to save, skip or take a name: ask again.
                Tool::Unclear if checking.is_some() => picked = Some(Confirm::Unclear),
                Tool::Unclear => {
                    crate::orb::unclear();
                    ask("Sorry, I didn't catch that. What should I call you? You can spell it if that's easier.");
                    continue;
                }
            }
        }
        // "It's pronounced Muhammad" about the name being checked: Pano learns how it sounds and
        // checks that; kept, it's a yes to the name too.
        let picked = match (&checking, picked) {
            (Some((n, _)), None) if profile::corrects_sound(&heard.text, n) => {
                match learn_name_sound(ui, rx, say, running, n, heard.audio.clone(), &heard.text) {
                    Learned::Kept => Some(Confirm::Yes),
                    Learned::Off => return,
                    Learned::NotKept => Some(Confirm::Unclear),
                }
            }
            (_, p) => p,
        };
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
                    // Handled above; reached only through the setup model's own pick.
                    Confirm::Sound | Confirm::Unclear => {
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

/// Said once how the user says their name is kept (own_words.rs).
pub(super) const SOUND_KEPT: &str = "Got it. I'll say it that way from now on.";

#[derive(PartialEq, Eq, Debug)]
pub(super) enum Learned {
    /// They said yes to the name said their way: kept.
    Kept,
    /// Not kept: they gave up, went quiet, or the name couldn't be heard.
    NotKept,
    /// Panoram was turned off meanwhile.
    Off,
}

/// Learns how the user says their name from what they just said (`audio`, `text`), with the phone
/// recognizer (phones/), says the name back that way and asks if it's right. A yes keeps it; a no
/// asks them to say it again. The spelling never changes.
pub(super) fn learn_name_sound(ui: &UiHandle, rx: &Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>, name: &str, audio: Vec<f32>, text: &str) -> Learned {
    use crate::profile::{confirm, Confirm};
    let ask = |line: &str| {
        let line = crate::lang::tr(line).into_owned();
        ui.notice(line.clone(), Tone::Normal, &[]);
        say(&line);
    };
    let listen = Listen { rx, ui, running, setup: false, talked_over: true, doubtful: false };
    // The next answer, or how this ends without one.
    let next = || -> Result<ears::Heard, Learned> {
        loop {
            match next_answer(&listen, Some(Duration::from_secs(60))) {
                Next::Heard(h) => {
                    if base_command(ui, &h.text, say) {
                        continue;
                    }
                    ui.user(h.text.clone());
                    if router::is_stop_phrase(&h.text) || crate::name::is_cancel(&h.text) {
                        ui.close_notice();
                        return Err(Learned::NotKept);
                    }
                    return Ok(h);
                }
                Next::Idle => {
                    ui.close_notice();
                    return Err(Learned::NotKept);
                }
                Next::Off(_) => {
                    sleep_by_voice(running);
                    return Err(Learned::Off);
                }
                Next::Gone => return Err(Learned::Off),
            }
        }
    };
    let (mut audio, mut text) = (audio, text.to_string());
    let (mut misses, mut unclear) = (0usize, 0usize);
    loop {
        // The name as the speech model spelled it this time ("Mohammed" for "Muhammad").
        let spelled = crate::profile::heard_name(&text).filter(|h| crate::profile::close_name(h, name)).unwrap_or_else(|| name.to_string());
        let learned = {
            let _busy = ui.working("Listening to how you say your name");
            crate::phones::learn(&audio, &text, &spelled)
        };
        let sounds = match learned {
            Ok(Some(sounds)) => sounds,
            Ok(None) if misses < 2 => {
                misses += 1;
                crate::orb::unclear();
                ask("Sorry, I didn't catch your name. Could you say just your name?");
                match next() {
                    Ok(h) => (audio, text) = (h.audio, h.text),
                    Err(end) => return end,
                }
                continue;
            }
            Ok(None) => {
                ask("Sorry, I couldn't hear it well enough. I'll keep saying it the way I did.");
                return Learned::NotKept;
            }
            Err(e) => {
                ui.log(format!("Couldn't learn how the name sounds: {e:#}"));
                ask("Sorry, I can't learn how names sound right now.");
                return Learned::NotKept;
            }
        };
        ui.log(format!("Heard how the name is said ({} sounds).", sounds.chars().count()));
        crate::own_words::trial(name, &sounds);
        ask(&format!("{name}. Did I say it right?"));
        // The answer to the name said that way.
        loop {
            let heard = match next() {
                Ok(h) => h,
                Err(end) => {
                    crate::own_words::end_trial();
                    return end;
                }
            };
            match confirm(&heard.text, name) {
                Confirm::Yes => {
                    crate::own_words::end_trial();
                    crate::own_words::set(name, &sounds, true);
                    ui.log("Kept how the name is said, on this computer.");
                    return Learned::Kept;
                }
                // Said again, their way: heard anew.
                Confirm::Sound => {
                    crate::own_words::end_trial();
                    (audio, text) = (heard.audio, heard.text);
                    break;
                }
                Confirm::No | Confirm::Instead(_) => {
                    crate::own_words::end_trial();
                    ask("Okay, could you say your name once more?");
                    match next() {
                        Ok(h) => (audio, text) = (h.audio, h.text),
                        Err(end) => return end,
                    }
                    break;
                }
                Confirm::Unclear => {
                    unclear += 1;
                    crate::orb::unclear();
                    if unclear > 2 {
                        crate::own_words::end_trial();
                        ui.close_notice();
                        return Learned::NotKept;
                    }
                    ask(&format!("Sorry, was that a yes or a no for {name}?"));
                }
            }
        }
    }
}

/// Renaming Pano (name.rs): asks for the name when it wasn't given, checks it back, and keeps
/// it once the person says yes. "Never mind", or a minute without an answer, leaves the name.
pub(super) fn rename_by_voice(ui: &UiHandle, rx: &Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>, asked: crate::name::Rename) {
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
    // Asked while awake, with other programs about: a bare "close" may be about one of them.
    let listen = Listen { rx, ui, running, setup: false, talked_over: true, doubtful: false };
    loop {
        let heard = match next_answer(&listen, Some(Duration::from_secs(60).saturating_sub(last.elapsed()))) {
            Next::Heard(h) => h,
            Next::Idle => {
                ui.close_notice();
                return;
            }
            Next::Off(_) => {
                sleep_by_voice(running);
                return;
            }
            Next::Gone => return,
        };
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
                // Pano's own name said again: checked back the same way.
                Confirm::Sound => {
                    ask(&check_back(&n, &heard.text, checks));
                    checks += 1;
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
    asked: Instant,
}

impl AnswerWait {
    fn new() -> Self {
        AnswerWait { asked: Instant::now() }
    }

    /// How much of `limit` is left: counted from when Pano's voice last went quiet (or from the
    /// question, if it hasn't spoken since). While it speaks, all of it: waiting that long and
    /// asking again then counts from when the voice actually stopped, with no checking between.
    fn left(&self, limit: Duration) -> Duration {
        if crate::voice::speaking_now() {
            return limit;
        }
        let since = crate::voice::went_quiet_at().map_or(self.asked, |q| q.max(self.asked));
        limit.saturating_sub(since.elapsed())
    }

    /// True once Pano has been quiet for `limit`.
    fn over(&self, limit: Duration) -> bool {
        self.left(limit).is_zero()
    }
}

/// When the Training Program question was last left unanswered: an "I agree" heard within
/// [`LAPSED_FOR`] asks it again, so the agreement goes through its own recorded path. A late "I
/// agree" was sent to the AI as a task, which typed it into the program in front (Dec 25, 2026).
static TRAINING_LAPSED: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
const LAPSED_FOR: Duration = Duration::from_secs(30 * 60);

/// What an "I agree" with no question open does: the lapsed Training Program question asked again,
/// or nothing to agree to. Never a task for the AI.
pub(super) fn agreement_unasked() -> AgreeUnasked {
    let lapsed = TRAINING_LAPSED.lock().unwrap_or_else(|e| e.into_inner()).take();
    if lapsed.is_some_and(|t| t.elapsed() < LAPSED_FOR) && !(crate::tester::joined() && crate::tester::terms_current()) {
        AgreeUnasked::AskAgain
    } else {
        AgreeUnasked::Nothing
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AgreeUnasked {
    AskAgain,
    Nothing,
}

/// Said when "I agree" comes with nothing waiting for an agreement.
pub const NOTHING_TO_AGREE: &str = "There's nothing waiting for your agreement right now.";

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
pub(super) fn offer_training(
    ui: &UiHandle,
    rx: &Receiver<ears::Heard>,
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
    // Asked while awake: the conversation's turn-off check, handed back to go to sleep there.
    // Pano saying "I agree" in the question never counts.
    let listen = Listen { rx, ui, running, setup: false, talked_over: false, doubtful: false };
    const LIMIT: Duration = Duration::from_secs(120);
    let heard = loop {
        let heard = match next_answer(&listen, Some(wait.left(LIMIT))) {
            Next::Heard(h) => h,
            // No answer two minutes after the question was said: left unanswered (it stays
            // off), and the notice comes down.
            Next::Idle if wait.over(LIMIT) => {
                ui.log("No answer to the Training Program question.");
                *TRAINING_LAPSED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                ui.close_notice();
                return None;
            }
            Next::Idle => continue,
            Next::Off(h) => {
                ui.close_notice();
                return Some(h);
            }
            Next::Gone => {
                ui.close_notice();
                return None;
            }
        };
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
pub(super) fn voice_print_by_voice(
    ui: &UiHandle,
    rx: &Receiver<ears::Heard>,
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
    // Asked while awake: a turn-off is handed back, to go to sleep in the conversation.
    let listen = Listen { rx, ui, running, setup: false, talked_over: false, doubtful: false };
    // The next thing said, or Idle when nothing came for `limit` after Pano's voice went quiet.
    let next = |limit: Duration| -> Next {
        let quiet = AnswerWait::new();
        loop {
            match next_answer(&listen, Some(quiet.left(limit))) {
                Next::Idle if !quiet.over(limit) => continue,
                n => return n,
            }
        }
    };
    let agreed = {
        let _hear = crate::whisper::hint_english("I agree.");
        let mut asked_again = false;
        loop {
            let h = match next(Duration::from_secs(120)) {
                Next::Heard(h) => h,
                Next::Off(h) => {
                    ui.close_notice();
                    return Some(h);
                }
                // No answer: the notice comes down, as its "I agree" isn't listened for now.
                Next::Idle | Next::Gone => {
                    ui.close_notice();
                    return None;
                }
            };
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
            let h = match next(Duration::from_secs(60)) {
                Next::Heard(h) => h,
                Next::Off(h) => return Some(h),
                Next::Idle | Next::Gone => {
                    ui.clear_caption();
                    if running.load(Ordering::Relaxed) {
                        ui.message(vp::FAILED);
                        say(vp::FAILED);
                    }
                    return None;
                }
            };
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

/// What to do with something heard during setup that wasn't an answer.
#[derive(Debug, PartialEq)]
enum Chatter {
    Answer,
    Quiet,
    TurnOff,
}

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

/// Setup's account step, right after "I agree": this computer's free Projord account is made, or
/// signed in to again, by itself, with nothing to say or type (account.rs `computer_account`).
/// Pano says it's ready, and that an account the person already has can be used instead (asked
/// for in the name step, or any time later). A download made while signed in brings that account
/// instead, and Pano says whose it is (one_account.rs). With no connection, setup carries on and the account
/// is made by the first request that needs it.
fn account_by_voice(ui: &UiHandle, say: &dyn Fn(&str)) {
    use crate::account::Ready;
    use crate::connect;
    // Their own AI was removed by this version (keys.rs): said with the account, once.
    let own_removed = crate::config::Config::load().old_ai_notice;
    let ready = {
        let _busy = ui.working("Setting up your Projord account");
        crate::account::computer_account()
    };
    ui.log(format!("This computer's Projord account: {ready:?}"));
    let yours;
    let line = match ready {
        // Whose it is, so a wrong one is noticed.
        Ready::Yours(user) => {
            yours = crate::one_account::yours_line(&crate::one_account::whose(&user));
            yours.as_str()
        }
        Ready::Made if own_removed => crate::keys::MADE,
        Ready::Made => connect::ACCOUNT_READY,
        Ready::SignedIn if own_removed => crate::keys::SIGNED_IN,
        Ready::SignedIn | Ready::NotAgreed => return,
        Ready::Offline => connect::ACCOUNT_LATER,
        Ready::TooMany => connect::ACCOUNT_LIMIT,
        Ready::Failed(_) => connect::ACCOUNT_TRY_LATER,
        Ready::Deleting => connect::ACCOUNT_SET_TO_DELETE,
    };
    if own_removed && crate::account::is_signed_in() {
        crate::keys::told();
    }
    ui.success(line.to_string());
    say(line);
    let words = line.split_whitespace().count() as u64;
    std::thread::sleep(Duration::from_millis(1500 + words * 300));
}

pub(super) enum Agreed {
    Yes,
    /// Said no (the line about what's left was said).
    No,
    /// Panoram was turned off (by voice or Esc).
    Off,
}

/// Agreeing again, by voice, to Projord's updated Terms or Privacy Policy (account.rs, "Agreeing
/// again"), the way the terms step works: the pages are links in the bar, only a clear "I agree"
/// counts, and a clear "no" leaves Projord's AI unused. Esc and "turn off" stop it as everywhere.
pub(super) fn agree_again_by_voice(
    ui: &UiHandle,
    rx: &Receiver<ears::Heard>,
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
    // An agreement: nothing said over Pano's voice counts.
    let listen = Listen { rx, ui, running, setup: true, talked_over: false, doubtful: false };
    loop {
        let heard = match next_answer(&listen, None) {
            Next::Heard(h) => h,
            Next::Idle => continue,
            Next::Off(_) => {
                // Asleep, as anywhere else; before agreeing there's nothing to wake to, so main.rs
                // turns Panoram off instead.
                sleep_by_voice(running);
                return Agreed::Off;
            }
            Next::Gone => return Agreed::Off,
        };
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
}

pub(super) enum SignedIn {
    Yes,
    /// Not signed in: turned down, timed out or Projord out of reach (already said).
    No,
    /// "Never mind" (already said).
    Cancelled,
    /// Panoram was turned off (by voice or Esc).
    Off,
}

/// Using a Projord account the person already has, by voice: links this computer to it
/// (account.rs `link_start`, or the browser sign-in `device_start` where the service doesn't
/// offer the link), opens the page where it's approved, says the code the page shows, and waits
/// for the account to come back, listening the whole time. The account replaces the one on this
/// computer. Esc and "turn off" stop it as everywhere; "never mind" goes back.
pub(super) fn sign_in_by_voice(
    ui: &UiHandle,
    rx: &Receiver<ears::Heard>,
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
    let started = {
        let _busy = ui.working("Opening Projord's sign-in page");
        account::link_start().or_else(|e| {
            ui.log(format!("Couldn't start linking this computer, signing in instead: {e:#}"));
            account::device_start()
        })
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
    let listen = Listen { rx, ui, running, setup: true, talked_over: true, doubtful: false };
    loop {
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
                // Projord won't join them (an account being deleted): it says why.
                Err(e) if e.downcast_ref::<account::ApiError>().is_some_and(|a| a.status == 409) => {
                    warn(&e.to_string());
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
        // Listened to until Projord is asked again (the sign-in's own interval) or it expires.
        let wait = next.min(until);
        let heard = match next_answer(&listen, Some(wait.saturating_duration_since(Instant::now()))) {
            Next::Heard(h) => h,
            Next::Idle => continue,
            Next::Off(_) => {
                sleep_by_voice(running);
                return SignedIn::Off;
            }
            Next::Gone => return SignedIn::Off,
        };
        if base_command(ui, &heard.text, say) {
            continue;
        }
        ui.user(heard.text.clone());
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
}

/// Where [`ai_by_voice`] starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum AiStart {
    /// Setup's question: Projord's AI or your own.
    Ask,
    /// Their own: which one, or the service named.
    Own(Option<crate::own_ai::Kind>),
    /// Another model on this computer than the one paired.
    OtherLocal,
}

/// Which AI Pano uses, by voice (own_ai.rs): Projord's, a key of the person's own, or a model on
/// this computer. In setup (`setup`), right after the account step; while awake, when asked for.
///
/// - A key is taken from the clipboard once they say they've copied it: never said, shown or
///   given to the AI. The service is asked whether it works, then it goes into the system's
///   credential store and comes off the clipboard.
/// - Models on this computer are found with no screen control (local.rs `discover`), best first,
///   and each is asked about by name through the door (door.rs `ask_to_pair`). A no moves on to
///   the next; with none left, Pano says so, and a key or Projord's AI can still be picked.
///
/// The choice is returned, not kept: the window keeps it (own_ai.rs `deliver`). None when it was
/// left as it was (cancelled, or Panoram stopped). In setup, nothing said for two minutes keeps
/// Projord's AI, which can be changed any time.
pub(super) fn ai_by_voice(ui: &UiHandle, rx: &Receiver<ears::Heard>, say: &dyn Fn(&str), running: &Arc<AtomicBool>, setup: bool, start: AiStart) -> Option<crate::own_ai::Choice> {
    use crate::own_ai::{self as own, Choice, Heard, Kind};
    let _hear = crate::whisper::hint_english(own::HEAR);
    let tell = |line: &str, tone: Tone| {
        ui.notice(line.to_string(), tone, &[]);
        say(line);
    };
    let listen = Listen { rx, ui, running, setup, talked_over: true, doubtful: false };
    // The next thing said that isn't one of Pano's controls; None ends the flow (Panoram stopped,
    // turned off by voice, or nothing said within `wait`).
    let next = |wait: Option<Duration>| -> Option<Result<String, ()>> {
        loop {
            match next_answer(&listen, wait) {
                Next::Heard(h) => {
                    if base_command(ui, &h.text, say) {
                        continue;
                    }
                    return Some(Ok(h.text));
                }
                Next::Idle => return Some(Err(())),
                Next::Off(_) => {
                    sleep_by_voice(running);
                    return None;
                }
                Next::Gone => return None,
            }
        }
    };
    const QUIET: Duration = Duration::from_secs(120);
    // Said nothing in setup: Projord's AI, quietly. While awake: left as it is.
    let quiet = || if setup { Some(Choice::Projord) } else { None };
    let cancelled = || {
        if setup {
            Some(Choice::Projord)
        } else {
            tell(own::CANCELLED, Tone::Normal);
            None
        }
    };

    #[derive(Clone, Copy)]
    enum Step {
        Ask,
        /// Which of their own; `asked`: the question was said already.
        Which { asked: bool },
        Key(Kind),
        Local { other: bool },
    }
    let mut step = match start {
        AiStart::Ask => Step::Ask,
        AiStart::Own(None) => Step::Which { asked: false },
        AiStart::Own(Some(Kind::Local)) => Step::Local { other: false },
        AiStart::Own(Some(k)) => Step::Key(k),
        AiStart::OtherLocal => Step::Local { other: true },
    };
    loop {
        if !running.load(Ordering::Relaxed) {
            return None;
        }
        step = match step {
            Step::Ask => {
                tell(own::ASK, Tone::Normal);
                loop {
                    let text = match next(Some(QUIET))? {
                        Ok(t) => t,
                        Err(()) => return quiet(),
                    };
                    ui.user(text.clone());
                    if own::is_cancel(&text) {
                        return cancelled();
                    }
                    match own::heard(&text) {
                        Some(Heard::Projord) => return Some(Choice::Projord),
                        Some(Heard::Own) => break Step::Which { asked: false },
                        Some(Heard::Kind(Kind::Local)) => break Step::Local { other: false },
                        Some(Heard::Kind(k)) => break Step::Key(k),
                        _ => {
                            crate::orb::unclear();
                            tell(own::UNCLEAR, Tone::Warning);
                        }
                    }
                }
            }
            Step::Which { asked } => {
                if !asked {
                    tell(own::OWN, Tone::Normal);
                }
                loop {
                    let text = match next(Some(QUIET))? {
                        Ok(t) => t,
                        Err(()) => return quiet(),
                    };
                    ui.user(text.clone());
                    if own::is_cancel(&text) {
                        return cancelled();
                    }
                    match own::heard(&text) {
                        Some(Heard::Projord) => return Some(Choice::Projord),
                        Some(Heard::Kind(Kind::Local)) => break Step::Local { other: false },
                        Some(Heard::Kind(k)) => break Step::Key(k),
                        _ => {
                            crate::orb::unclear();
                            tell(own::UNCLEAR_OWN, Tone::Warning);
                        }
                    }
                }
            }
            Step::Key(k) => {
                // A key kept here already (chosen before): checked when it was added.
                if crate::config::Config::load().has_key(k) {
                    return Some(Choice::Key(k));
                }
                if !crate::vault::available() {
                    tell(own::NO_STORE, Tone::Warning);
                    if !setup {
                        return None;
                    }
                    Step::Ask
                } else {
                    if crate::connect::open_page(k.key_page()) {
                        tell(own::key_page_line(k), Tone::Normal);
                    } else {
                        let line = own::no_browser_line(k);
                        ui.notice(line.clone(), Tone::Normal, own::key_page_link(k));
                        say(&line);
                    }
                    // Making a key takes a while on the service's page: no limit here.
                    let mut chosen = None;
                    while chosen.is_none() {
                        let text = match next(None)? {
                            Ok(t) => t,
                            Err(()) => continue,
                        };
                        ui.user(text.clone());
                        if own::is_cancel(&text) {
                            return cancelled();
                        }
                        match own::heard(&text) {
                            Some(Heard::Projord) => return Some(Choice::Projord),
                            Some(Heard::Kind(Kind::Local)) => chosen = Some(Step::Local { other: false }),
                            Some(Heard::Kind(other)) if other != k => chosen = Some(Step::Key(other)),
                            Some(Heard::Copied) => match take_copied_key(ui, k) {
                                Ok(()) => return Some(Choice::Key(k)),
                                Err(line) => tell(&line, Tone::Warning),
                            },
                            _ => tell(own::KEY_WAITING, Tone::Normal),
                        }
                    }
                    chosen.expect("set above")
                }
            }
            Step::Local { other } => {
                let paired = crate::config::Config::load().local_ai;
                let found = {
                    let _busy = ui.working(own::LOOKING);
                    crate::local::discover()
                };
                // Pairing a different one: the one paired now isn't offered again.
                let is_paired = |c: &crate::local::Candidate| {
                    other && paired.as_ref().is_some_and(|p| c.name == p.name || c.model.as_deref().is_some_and(|m| !m.is_empty() && m == p.model))
                };
                let (models, empty): (Vec<_>, Vec<_>) = found.into_iter().filter(|c| !is_paired(c)).partition(|c| !c.empty);
                let mut asked_any = other;
                for c in &models {
                    asked_any = true;
                    let mut heard = || match next(Some(QUIET)) {
                        Some(Ok(t)) => Some(t),
                        _ => None,
                    };
                    match crate::door::ask_to_pair(ui, say, &crate::local::pair_question(c), &mut heard) {
                        Some(true) => {}
                        Some(false) => continue,
                        None if !running.load(Ordering::Relaxed) => return None,
                        None => return quiet(),
                    }
                    if let Some(line) = crate::local::starting_line(c) {
                        tell(&line, Tone::Normal);
                    }
                    let r = {
                        let _busy = ui.working(&format!("Pairing {}", c.name));
                        crate::local::pair(c)
                    };
                    match r {
                        Ok(p) => {
                            if p.sees == Some(false) {
                                tell(&crate::local::text_only_line(&p.name), Tone::Normal);
                            }
                            return Some(Choice::Local(p));
                        }
                        Err(e) => {
                            ui.log(format!("Couldn't pair {}: {e:#}", c.name));
                            tell(&crate::local::problem_line(c, &e), Tone::Warning);
                        }
                    }
                }
                if let Some(c) = empty.first().filter(|_| models.is_empty()) {
                    tell(&crate::local::problem_line(c, &crate::local::Problem::NoModels(c.program()).into()), Tone::Normal);
                }
                tell(if asked_any { own::NO_OTHER } else { own::NONE_FOUND }, Tone::Normal);
                Step::Which { asked: true }
            }
        };
    }
}

/// The key they copied: read from the clipboard, checked with the service, kept in the credential
/// store and taken off the clipboard. Never shown, said or logged. Err: the line to say.
fn take_copied_key(ui: &UiHandle, k: crate::own_ai::Kind) -> Result<(), String> {
    use crate::own_ai::{self as own, KeyCheck};
    let Some(key) = crate::connect::clipboard_text().map(|t| t.trim().to_string()).filter(|t| k.looks_like_key(t)) else {
        return Err(own::not_a_key_line(k));
    };
    let check = {
        let _busy = ui.working(&format!("Checking the key with {}", k.name()));
        own::check_key(k, &key)
    };
    ui.log(format!("{} key check: {check:?}", k.name()));
    match check {
        KeyCheck::Works => match own::keep_key(k, &key) {
            Ok(()) => {
                own::forget_copied_key(&key);
                Ok(())
            }
            Err(e) => {
                ui.log(format!("Couldn't keep the key: {e:#}"));
                Err(own::NO_STORE.to_string())
            }
        },
        KeyCheck::Refused => Err(own::refused_line(k)),
        KeyCheck::Unreachable => Err(own::unreachable_line(k)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Owner's log, Dec 23, 2026: "I agree" said 2:01 after the Training Program question was
    /// queued was dropped, because the two minutes ran from the queueing, not from when Pano's
    /// voice had finished the half-minute question. The wait now starts when the voice is quiet.
    #[test]
    fn the_wait_for_an_answer_starts_when_pano_is_quiet() {
        use std::time::Duration;
        let w = AnswerWait::new();
        assert!(!w.over(Duration::from_secs(120)), "just asked");
        std::thread::sleep(Duration::from_millis(30));
        assert!(w.over(Duration::from_millis(20)), "quiet for longer than the limit");
        assert!(!AnswerWait::new().over(Duration::from_millis(20)), "a new question starts over");
    }

    /// The owner's log: five minutes of a conversation in the room during setup, each bit answered
    /// with the same line. Now: answered once, then quiet, then Pano turns off.
    #[test]
    fn talk_not_to_pano_is_answered_once_then_turns_it_off() {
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

    fn heard(text: &str) -> ears::Heard {
        ears::Heard::said_now(text.to_string())
    }

    /// One listener for every question: what's said over Pano, doubtful sounds and turn-offs are
    /// sorted the same way everywhere, and a bare "close" turns Pano off only in setup.
    #[test]
    fn questions_listen_the_same_way() {
        let ui = UiHandle::new(eframe::egui::Context::default());
        let running = AtomicBool::new(true);
        let (tx, rx) = crossbeam_channel::unbounded();
        let setup = Listen { rx: &rx, ui: &ui, running: &running, setup: true, talked_over: false, doubtful: false };
        let awake = Listen { setup: false, talked_over: true, ..setup };

        let mut over = heard("I agree");
        over.over_pano = true;
        over.talked_over = true;
        tx.send(over).unwrap();
        let mut unsure = heard("I agree");
        unsure.doubtful = true;
        tx.send(unsure).unwrap();
        tx.send(heard("yes")).unwrap();
        assert!(matches!(next_answer(&setup, None), Next::Heard(h) if h.text == "yes"), "over Pano and doubtful are passed over");

        let mut over = heard("stop");
        over.over_pano = true;
        over.talked_over = true;
        tx.send(over).unwrap();
        assert!(matches!(next_answer(&awake, None), Next::Heard(h) if h.text == "stop"), "talking over Pano counts where it may");

        tx.send(heard("close")).unwrap();
        assert!(matches!(next_answer(&setup, None), Next::Off(_)));
        tx.send(heard("close")).unwrap();
        assert!(matches!(next_answer(&awake, None), Next::Heard(_)), "awake, a bare close may be about another program");

        assert!(matches!(next_answer(&setup, Some(Duration::from_millis(10))), Next::Idle));
        running.store(false, Ordering::Relaxed);
        tx.send(heard("yes")).unwrap();
        assert!(matches!(next_answer(&setup, None), Next::Gone), "nothing heard after Panoram stopped is taken");
    }

    /// Panoram stopping drops the ears' sender, which wakes a question waiting with no timeout.
    #[test]
    fn a_question_ends_when_the_ears_stop() {
        let ui = UiHandle::new(eframe::egui::Context::default());
        let running = AtomicBool::new(true);
        let (tx, rx) = crossbeam_channel::unbounded::<ears::Heard>();
        let listen = Listen { rx: &rx, ui: &ui, running: &running, setup: true, talked_over: true, doubtful: false };
        let ears = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            drop(tx);
        });
        assert!(matches!(next_answer(&listen, None), Next::Gone));
        ears.join().unwrap();
    }
}
