//! Pano knows itself (plan part B): the fact sheet about this copy of Panoram that the answer model
//! gets for questions about Pano, and a few answers given on this computer with no network call.
//!
//! Every fact comes from the code, the build or the settings, never typed in as a value: the
//! version and commit from build.rs, the AI service from config.json, the tools from brain.rs.
//! What each tool lets Pano do is one sentence in [`CAPABILITIES`]; a test fails when a tool has
//! none, and the drift check ([`CHECKED_TOOLS`]) fails when a tool's description changes until
//! someone has re-read those sentences.

use crate::config::{Config, Provider};
use std::sync::Mutex;

/// What each of the action model's tools (brain.rs `tool_list`) lets Pano do, one sentence for one
/// or more tools. Every tool is in exactly one entry (tested).
const CAPABILITIES: &[(&[&str], &str)] = &[
    (
        &["computer", "focus_window", "wait_for_screen_change"],
        "Use the apps on the main screen the way a person would: look at the screen, click, type, scroll, drag, press shortcuts, switch windows, and wait for pages and downloads to finish. Before a click or key press that would place an order, buy, pay, subscribe, send, post, move money, delete, give access, close a window or quit an app, or close a tab it isn't sure the user asked to close (one with unsaved work, or one the user didn't name), Panoram itself stops and asks out loud, and goes ahead only when the user says yes; it asks before minimizing or maximizing a window too, unless the user asked for that. It switches only to windows it was shown, of the app it was asked about. Its reply says what it really did: a claim no step backs up is replaced by the steps it took. In a browser, mail, chat or shop window where it can't read what a button says, it asks before pressing it too. In a terminal, the Run box or a launcher, it asks before Enter runs anything that isn't clearly harmless, such as a command that deletes, installs, downloads or runs a program.",
    ),
    // For the open model to write (`python -m steer write fact start_game quit_game`); marked until then.
    (&["start_game", "quit_game"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact request_permission`); marked until then.
    (&["request_permission"], "(sentence not written yet)"),
    (&["draw"], "Draw freehand with the mouse, in a drawing app or on any canvas."),
    // For the open model to write (`python -m steer write fact flight_status`); marked until then.
    (&["flight_status"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact set_tone`); marked until then.
    (&["set_tone"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact timer alarm`); marked until then.
    (&["timer", "alarm"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact play_sound`); marked until then.
    (&["play_sound"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact installed_list installed_remove`);
    // marked until then.
    (&["installed_list", "installed_remove"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact safe_listening`); marked until then.
    (&["safe_listening"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact join_training`); marked until then.
    (&["join_training"], "(sentence not written yet)"),
    // For the open model to write (`python -m steer write fact interrupt_allow interrupt_revoke`);
    // marked until then.
    (&["interrupt_allow", "interrupt_revoke"], "(sentence not written yet)"),
    (
        &["remember"],
        "Learn from corrections and quicker ways: when the user corrects how something was done in an app, a step fails and another way works, or a quicker way does the same job, save a short lesson about that app on this computer and follow it next time.",
    ),
    (
        &["repeat"],
        "Repeat simple steps on a timer, such as going to the next video or scrolling a feed, by itself and with no AI cost, until the user says stop.",
    ),
    (
        &["keep_going"],
        "Keep at an ongoing task that needs looking and deciding each turn, such as a turn-based game, until the user says stop.",
    ),
    (
        &["play", "autoplay"],
        "Play real-time games: the AI coaches a fast player that reacts many times a second, or, for a game Projord has a learned model for, that model plays it by itself.",
    ),
    (
        &["look_up"],
        "Answer questions in words, searching the web for anything live or recent, such as news, weather, scores and prices.",
    ),
    // The owner writes this sentence (Pano's facts are model input Projord AI is trained on).
    (&["open_page"], "Open a web page in the default browser, by its URL. Returns a screenshot of the page after it loads."),
    (
        &["about_pano"],
        "Answer questions about itself and Panoram from this fact sheet.",
    ),
    (
        &["projord_account"],
        "Look up the user's own Projord account (username, emails, which Projord apps they use) when they're signed in to Panoram.",
    ),
    (
        &["find_files", "read_file", "inspect_sheet", "fill_preview", "fill_confirm", "undo_fill", "save_job", "run_job"],
        "Move data between files and spreadsheets: find and read data files (CSV, Excel and others), fill an Excel sheet or file from another file after showing a preview, undo the last fill, and save a fill as a job to run again on a newer file.",
    ),
    (
        &["claude_code", "claude_code_stop"],
        "Hand coding work to Claude Code on this computer (when it's installed and an Anthropic API key is connected): it works in the background in a project folder and Pano says when it's done. Before anything destructive or risky (deleting, running a program or a script it just wrote, sending data out, opening a page outside the project's own sites, changing files that run on their own), Pano asks out loud and Claude Code goes ahead only on the user's own spoken yes. A project's own Claude Code settings can't turn that check off.",
    ),
    (
        &["connector_tools", "connector_call", "connector_connect", "connector_disconnect", "connector_find"],
        "Use services connected to Panoram (connectors), such as Projord's own plans and usage, Stripe, Notion or Todoist: connect or disconnect one when the user asks, with the service's own sign-in in the browser, find ones that fit what the user wants, and read from or act in it. Before anything in a service that would delete, send, post, pay, refund, move money or give access, Panoram asks out loud and goes ahead only on the user's yes; a service's own connection from the public catalog of MCP servers connects at once, and one made by someone else, or given by its web address, gets a spoken warning first. Home, built in the same way, finds devices on the user's network when asked (Philips Hue, LIFX, WiZ, Shelly, Elgato, Nanoleaf, WLED, Roku and Sonos) and controls the ones the user connects: lights on, off, dimmed, coloured or warmer, switches, covers, a Sonos speaker's playback and volume, a Roku's remote buttons. A Hue bridge pairs with its button and Nanoleaf with its power button held. Anything named as a lock, door, garage, gate or alarm gets a spoken yes before every change. Google Cast, Apple Home accessories, Matter devices, Home Assistant, Android TV and printers are found but can't be controlled yet.",
    ),
];

/// What Panoram handles on this computer, without the AI, described the way Pano would tell
/// someone (never as words to say: any wording works, see router.rs `CONTROLS`). Each comes with
/// a phrase its matcher must recognise (tested), so a sentence can't outlive the command it
/// describes.
const VOICE: &[(&str, &str)] = &[
    ("Pano stops what it's doing as soon as it's asked to, and talking over Pano stops its voice at the end of the syllable it's on.", "stop"),
    ("Asked to go to sleep, turn off, shut down or stop listening, Pano goes to sleep: it closes its bar and listens only for its name, on this computer, and nothing else it hears does anything. Saying its name wakes it, and a request said with its name wakes it and does the task in one go. It never falls asleep on its own. Only Quit Panoram, in the menu of its icon by the clock, turns it fully off.", "go to sleep"),
    ("Pressing Esc while Pano is doing something on the computer stops it, as saying stop does, and Pano stays awake; the rest of the time Esc is left to the program in front, so it opens a game's menu as usual.", "stop"),
    ("Spoken replies start on, and Pano turns them off or back on when asked.", "stop talking"),
    ("In English, Pano has four voices, two American and two British, and in each of its other languages one or two. Asked what voices there are, each says hello in its own voice, and naming one picks it.", "what voices are there"),
    ("Pano speaks English, Spanish, French, Italian, Brazilian Portuguese, Hindi, Japanese and Mandarin Chinese: it hears, replies and speaks in the one picked, and switches when asked. At setup it offers the computer's language when it's one of these. The first switch away from English downloads a speech model for other languages and that language's voice.", "speak spanish"),
    ("Pano can play a voice to hear without switching, and switches when asked for one by name or by description, such as the British man's voice.", "let me hear fenrir"),
    ("Asked for a song, Pano sings Daisy Bell, and it can talk like an old computer until the conversation ends.", "talk like an old computer"),
    ("Told \"Daisy, Daisy\", Pano answers with the song's next line in the old computer voice, the voice of the first computer to sing it, and keeps that voice until the conversation ends.", "daisy daisy"),
    ("Pano hides its message when asked, and moves it, to a corner or out of the way: away from the window in front and the pointer, or it asks where when it can't tell.", "pano clear"),
    ("Asked what it just did, or why something closed, Pano says the steps of its last task and which windows closed, and offers to open them again (Chrome, Edge and Brave come back with their tabs).", "what did you just do"),
    ("Pano reads out its settings and changes any of them when asked.", "settings"),
    ("Pano connects another AI service when asked.", "connect another ai service"),
    ("Panoram starts with the computer, asleep, unless asked not to, and Pano changes that whenever asked.", "don't start with my computer"),
    ("Pano shows the chat so far in its bar, and goes further back when asked.", "show the chat"),
    ("Pano records a game being played when asked, and stops when told; those recordings stay on this computer. The Training Program's recordings, from members, go to Projord and teach its own models, game-playing ones included: what they learn reaches Pano in later updates, not while it watches.", "stop recording"),
    ("Pano says how the Training Program is going, and people can join or leave it by voice.", "how's training going"),
    ("On Projord's AI, Pano says what's left of today's usage and when it resets.", "how much usage do i have left"),
    ("Pano signs in to a Projord account when asked: Projord's sign-in page opens in the browser, and the account comes back to Panoram.", "sign in to projord"),
    ("Pano tells people about Projord's plans and prices, and opens the plans page when asked.", "what plans are there"),
    ("Pano connects a service by name, from Projord's checked list or the public catalog of MCP servers, or by its connector's web address, and disconnects one, when asked; each service's own sign-in opens in the browser. Asked what connectors there are for something, it names up to three that fit.", "connect stripe"),
    ("Ad Skipper, a connector made by Projord, is off until asked for. Once connected, Pano presses a video's own Skip button on an ad as soon as it shows up, by the button's own action, without moving the pointer, and never while doing a task in that window; it never blocks, hides or mutes ads, so an ad without a Skip button plays as usual. It stays on until disconnected, and nothing about it is recorded or sent anywhere.", "skip ads for me"),
    ("Pano pauses, resumes and skips what's playing in a music or video app, goes back or forward in it, and says what's playing.", "what's playing"),
    ("While music or a clip plays, Pano turns it down smoothly whenever someone is talking, without stopping it, and starting a new sound stops the one playing.", "pause the music"),
    ("Pano goes by another name when the user asks to rename it: it asks what they'd like, checks the name back, and from then on answers to it and calls itself by it. Pano still wakes to its own name too, and goes back to it when asked. It never suggests renaming itself.", "can i rename you"),
    ("Where the law allows it, Pano learns the user's voice when asked, from four sentences they read, and then answers only them; other voices need to say Pano's name. The voice print stays on this computer, is never sent anywhere, and is deleted at once when the user asks Pano to forget their voice.", "only answer my voice"),
    ("When Pano asks before placing an order, sending or deleting something, it goes ahead only when the user agrees, in any words, and a no or a minute of silence cancels it.", "yes"),
];

/// What Pano can't do. Each is a limit of the code as built: the speech model, the screenshots,
/// the chat kept in memory.
/// What the orb in the bar shows (orb.rs, part P), so Pano can explain it when asked. Replaced by
/// the open model's sentence about each look (looks.rs) once the owner approved every one.
const ORB: &str = "The orb in the bar: blue normally, orange for a warning, red only while asking before something that can't be undone, green for a moment when something lasting is done. It splits into six small orbs while a model or voice downloads, has one small orb circling it while searching the web, shows a ring of what's left when under half of the usage is left (green, then orange, then red), ripples with Pano's voice while speaking, shakes once when retrying, nods once when it didn't catch something, and dims slowly with no internet. An answer from a web search starts with the sites' icons, fetched through Projord so the sites don't learn what was asked.";

fn limits() -> Vec<String> {
    vec![
        "Talk in languages other than its eight, or agree to the terms in any language but English, which is the version that counts.".to_string(),
        "See more than the main screen: screenshots are of the primary display only.".to_string(),
        "Carry out commands without an AI service connected or a signed-in Projord account (only the voice commands above work without one).".to_string(),
        "Remember the chat after Panoram closes: it's kept in memory only while Panoram runs. Lessons about apps are kept.".to_string(),
        "Hear or act while turned off.".to_string(),
        "Do anything while asleep but listen for its name: what it hears then is checked on this computer and forgotten, never kept or sent.".to_string(),
    ]
}

/// The tools as checked: a hash of every tool's name and description when [`CAPABILITIES`] was
/// last re-read against them. See the `tools_checked` test.
#[cfg(test)]
const CHECKED_TOOLS: &str = "1cc693e5379cbea6";

/// Where speech recognition runs ("the graphics card (NVIDIA …)" or "the processor"), set by
/// whisper.rs once the model loads.
static SPEECH: Mutex<Option<String>> = Mutex::new(None);

/// The sentence for a CAPABILITIES entry: the open model's fact sentences once the owner approved
/// one for every tool in it (descriptions.rs), else the built-in one.
fn capability(names: &[&str], sentence: &str) -> String {
    let facts: Option<Vec<String>> = names.iter().map(|n| crate::descriptions::fact(n)).collect();
    facts.map(|f| f.join(" ")).unwrap_or_else(|| sentence.to_string())
}

/// Called by whisper.rs when the speech model has loaded.
pub fn set_speech(place: String) {
    if let Ok(mut s) = SPEECH.lock() {
        *s = Some(place);
    }
}

/// "Whisper base.en", from where the model is downloaded.
fn speech_model() -> String {
    if crate::whisper::hears_many() {
        return "OpenAI's Whisper base (multilingual)".to_string();
    }
    let name = crate::whisper::REPO.split('/').find(|s| s.starts_with("whisper-")).unwrap_or("whisper");
    format!("OpenAI's Whisper {}", name.trim_start_matches("whisper-"))
}

fn platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other => other,
    }
}

/// "2026-12-20" as "December 20, 2026"; anything else as it is.
fn spoken_date(iso: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ];
    let parts: Vec<&str> = iso.split('-').collect();
    match parts.as_slice() {
        [y, m, d] => match (m.parse::<usize>(), d.parse::<u32>()) {
            (Ok(m @ 1..=12), Ok(d)) => format!("{} {d}, {y}", MONTHS[m - 1]),
            _ => iso.to_string(),
        },
        _ => iso.to_string(),
    }
}

/// The fact sheet the answer model gets for questions about Panoram itself.
pub fn facts() -> String {
    let cfg = Config::load();
    let mut out = String::from("Facts about Pano and this copy of Panoram, from its code, build and settings:\n");
    let mut line = |s: String| {
        out.push_str("- ");
        out.push_str(&s);
        out.push('\n');
    };
    line("Pano is the assistant in Panoram, a desktop app that uses the computer for people when they ask by voice. Projord (PROJORD LLC) makes it.".into());
    line(format!(
        "This copy: Panoram {}, built on {} from commit {} ({}), running on {} ({}).",
        env!("CARGO_PKG_VERSION"),
        env!("PANORAM_BUILD_DATE"),
        env!("PANORAM_COMMIT"),
        env!("PANORAM_COMMIT_DATE"),
        platform(),
        std::env::consts::ARCH
    ));
    line(format!("Built in Rust, with {}.", env!("PANORAM_LIBS")));
    line("Sounds: the intro chime that plays the first time Panoram starts is a nod to \"Daisy Bell\" (Harry Dacre, 1892), the first song sung by a computer, at Bell Labs in 1961. Pano can sing its chorus in an old computer voice when asked for a song.".into());
    // Pano's approved sentences about each of its sounds (looks.rs).
    let sounds = crate::looks::sound_facts();
    if !sounds.is_empty() {
        line(sounds.join(" "));
    }
    let speech = SPEECH.lock().ok().and_then(|s| s.clone());
    line(match speech {
        Some(place) => format!("Speech recognition: {}, on this computer, on {place}.", speech_model()),
        None => format!("Speech recognition: {}, on this computer.", speech_model()),
    });
    line("Names it mishears: when Pano acts on a name it heard a little differently (\"antheropic\" for Anthropic) and the user doesn't say no, the pair is kept on this computer (heard-fixes.json) so the name is heard right next time. It learns only from the user's own choices, Panoram's rules and Projord's or this computer's own models, never from another company's model.".into());
    line(format!(
        "Setup: until an AI is connected, what's said is understood on this computer, so setup works offline and nothing said leaves the computer. Until then Pano does only setup: it answers questions about the choices, and anything else, such as opening a program, waits until an AI is connected. {}",
        if crate::setup_model::model().is_some() {
            "This copy has Pano's setup model for it: a small part of Projord AI built into Panoram, which knows only setup and is trained only on examples Projord writes, never on what people say."
        } else {
            "This copy uses set phrases and a small sorter for it."
        }
    ));
    if cfg.connected() {
        let s = cfg.run_settings();
        let model = |m: &str| if m.is_empty() { "the model the local server has loaded".to_string() } else { m.to_string() };
        let mut ai = if s.projord {
            projord_ai_fact(crate::descriptions::subject_fact(PROJORD_AI))
        } else {
            format!("AI service: {}. ", cfg.provider.label())
        };
        let task_key = cfg.task_key();
        match (&s.fast_model, &task_key) {
            (_, Some(k)) => ai.push_str(&format!(
                "Models: {} to understand what was said and answer questions, {} for tasks.",
                model(&s.router_model),
                model(&k.agent_model)
            )),
            (Some(fast), _) => ai.push_str(&format!(
                "Models: {} for quick commands, {} for longer tasks, {} to understand what was said.",
                model(fast),
                model(&s.agent_model),
                model(&s.router_model)
            )),
            (None, _) => ai.push_str(&format!(
                "Models: {} for commands, {} to understand what was said.",
                model(&s.agent_model),
                model(&s.router_model)
            )),
        }
        let behind = !s.projord && crate::account::is_signed_in();
        let key = task_key.map(|k| k.provider);
        if cfg.free_model_chosen() {
            ai.push(' ');
            ai.push_str(&free_split_fact(key, behind));
        }
        if cfg.provider == Provider::Local && !behind && key.is_none() {
            ai.push_str(" Everything sent to the AI stays on this computer.");
        }
        if behind {
            ai.push_str(&format!(
                " Requests go to {} first. If it's out of credit or not answering, Projord's AI takes over through the user's Projord account, counted against its daily usage, until {} works again or Panoram restarts.",
                if cfg.provider == Provider::Local { "the model on this computer".to_string() } else { cfg.provider.label().to_string() },
                if cfg.provider == Provider::Local { "it" } else { "the key" },
            ));
        }
        line(ai);
    } else {
        line("AI service: none connected yet.".into());
    }
    line(match crate::account::signed_in() {
        Some(_) => "Signed in to a Projord account.".into(),
        None => "Not signed in to a Projord account.".into(),
    });
    line(format!("Training Program: {}.", if crate::tester::joined() { "joined" } else { "not joined" }));
    // Pano's sentences about every look the bar shows (looks.rs), once the owner approved each.
    line(crate::looks::look_facts().map(|f| f.join(" ")).unwrap_or_else(|| ORB.into()));
    // The open model's sentence about widgets (widgets.rs `SUBJECT`), once it's in use.
    if let Some(f) = crate::descriptions::subject_fact(crate::widgets::SUBJECT) {
        line(f);
    }

    out.push_str("What Pano can do with the AI:\n");
    let tools: Vec<&'static str> = crate::brain::tool_list().into_iter().map(|(n, _)| n).collect();
    for (names, sentence) in CAPABILITIES {
        if names.iter().any(|n| tools.contains(n)) {
            out.push_str(&format!("- {}\n", capability(names, sentence)));
        }
    }
    out.push_str("Things Pano handles on this computer, with no AI, in whatever words people use:\n");
    for (sentence, example) in VOICE {
        out.push_str(&format!("- {}\n", voice_sentence(sentence, example)));
    }
    out.push_str("What Pano can't do:\n");
    for l in limits() {
        out.push_str(&format!("- {l}\n"));
    }
    out.push_str(&format!(
        "Legal pages: Terms of Use {}, Privacy Policy {}, Training Program Terms {}.\n",
        crate::config::TERMS_URL,
        crate::config::PRIVACY_URL,
        crate::tester::TERMS_URL
    ));
    out
}

/// VOICE sentences the open model writes as a subject (descriptions/subjects/<subject>.json), by
/// the entry's example: (example, subject).
const VOICE_SUBJECTS: &[(&str, &str)] = &[("speak spanish", "languages")];

/// A VOICE sentence: the open model's for its subject once it's in use (descriptions.rs
/// `subject_fact`), else the built-in one.
fn voice_sentence(sentence: &str, example: &str) -> String {
    VOICE_SUBJECTS
        .iter()
        .find(|(e, _)| *e == example)
        .and_then(|(_, subject)| crate::descriptions::subject_fact(subject))
        .unwrap_or_else(|| sentence.to_string())
}

/// The subject of Pano's sentence about Projord's AI (descriptions/subjects/projord_ai.json).
const PROJORD_AI: &str = "projord_ai";

/// Pano's sentence about Projord's AI: the open model's once it's in use (`fact`,
/// descriptions.rs `subject_fact`), else the built-in one.
fn projord_ai_fact(fact: Option<String>) -> String {
    match fact {
        Some(f) => format!("{f} "),
        None => "AI service: Projord's AI, with the user's Projord account. It picks a model for each request by how hard it is: the model on this computer for simple ones when one is installed, otherwise a model from Google, Anthropic or OpenAI through Projord, moving to another company's if one is down. Projord's models count against the account's daily usage, and Pano can say how much is left. The user's own AI key or a chosen model on this computer would be used instead.".to_string(),
    }
}

/// Which model does what with the free model chosen (free_split.rs): `key` is the service of the
/// person's own AI key, if they saved one.
fn free_split_fact(key: Option<Provider>, signed_in: bool) -> String {
    let free = "The free model on this computer understands what was said, answers questions, and does one-step commands such as opening an app, scrolling, pressing keys or pausing a video; from a connected service it only reads, once a request.";
    let rest = match (key, signed_in) {
        (Some(p), _) => format!(
            "Every task on the computer, one-step commands included, goes to {} with the user's own key, so screenshots for tasks go there; questions stay on the free model.",
            p.label()
        ),
        (None, true) => "Longer tasks on the computer, and changes in a connected service, go to Projord's AI through the user's Projord account, counted against its daily usage; so does a one-step command the free model doesn't finish.".to_string(),
        (None, false) => "Longer tasks on the computer, and changes in a connected service, need the user's own AI key or a Projord account: Pano says so instead of trying them on the free model.".to_string(),
    };
    format!("{free} {rest}")
}

/// Whether one of the phrases engine.rs checks before the router takes this, with `models` as
/// the service's models. For tests: the voice commands above and the router's controls
/// (router.rs `CONTROLS`) must all be handled here.
#[cfg(test)]
pub(crate) fn handled_here(p: &str, models: &[String]) -> bool {
    crate::router::is_stop_phrase(p)
        || crate::sleep::asks_sleep(p)
        || crate::router::is_turn_off(p)
        || crate::router::voice_toggle(p).is_some()
        || crate::voices::asks_list(p)
        || crate::voices::asks_switch(p).is_some()
        || crate::voices::asks_try(p).is_some()
        || crate::daisy::asks_song(p)
        || crate::daisy::asks_old_voice(p).is_some()
        || crate::router::bar_command(p, false).is_some()
        || crate::router::asks_what_pano_did(p)
        || crate::profile::ask(p).is_some()
        || crate::training_voice::ask(p).is_some()
        || crate::projord::ask(p).is_some()
        || crate::care::ask(p).is_some()
        || crate::history::wants_chat(p)
        || crate::settings::wants_list(p)
        || crate::settings::wants_advanced(p)
        || crate::connect::wants_projord_sign_in(p)
        || crate::settings::wants_connect(p).is_some()
        || crate::settings::wants_models(p)
        || crate::settings::change(p).is_some()
        || crate::settings::model_change(p, Some(models)).is_some()
        || crate::recorder::voice(p, &[]).is_some()
        || crate::screen_guard::answer(p).is_some()
        || crate::connectors::ask(p).is_some()
        || crate::media::ask(p).is_some()
        || crate::voiceprint::ask(p).is_some()
        || crate::lang::asks_switch(p).is_some()
        || crate::name::rename(p).is_some()
}

// ─────────────────────────────── Instant answers ───────────────────────────────

/// Kinds of question answered here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    Version,
    Maker,
    Name,
    Listening,
    Recording,
}

/// Words said around a question that don't change it ("hey Pano, …, please").
const LEADING: &[&str] = &["hey", "hi", "ok", "okay", "so", "um", "uh", "pano", "panno", "panoram", "panorama"];
const TRAILING: &[&str] = &["pano", "panno", "please", "now", "right"];
const NAMES: &[&str] = &["pano", "panno", "panoram", "panorama"];

/// Whole questions, after [`normalize`]. Only these exact phrasings count: anything more ("open
/// the version history", "what version of Chrome is this") is a command for the AI.
const QUESTIONS: &[(Asked, &[&str])] = &[
    (
        Asked::Version,
        &[
            "what version are you", "what version are you on", "which version are you", "which version are you on",
            "what version is this", "which version is this", "what is your version", "what is your version number",
            "what version number are you", "what version of panoram is this", "which version of panoram is this",
            "what version of panoram are you", "what version of panoram am i running", "what version of panoram am i using",
            "what version of panoram am i on", "what version am i running", "what version am i using",
            "what version am i on", "what version of panoram is running", "what version of you is this",
        ],
    ),
    (
        Asked::Maker,
        &[
            "who made you", "who built you", "who created you", "who designed you", "who developed you", "who makes you",
            "who made panoram", "who makes panoram", "who built panoram", "who created panoram", "who developed panoram",
            "what company made you", "which company made you", "what company makes you", "what company made panoram",
            "who is your maker", "who is your creator", "who is your developer", "who are you made by",
        ],
    ),
    (
        Asked::Name,
        &[
            "what is your name", "what are you called", "what should i call you", "what do i call you",
            "do you have a name", "who are you", "who am i talking to",
        ],
    ),
    (Asked::Listening, &["are you listening", "are you still listening", "are you listening to me", "are you still listening to me"]),
    (
        Asked::Recording,
        &[
            "are you recording", "are you recording me", "are you recording this", "are you recording my screen",
            "are you recording my voice", "are you recording what i say", "are you still recording", "is this being recorded",
            "am i being recorded", "is my screen being recorded", "is my voice being recorded",
        ],
    ),
];

/// Only when Pano is named ("Pano, can you hear me?"): said alone, these are usually meant for
/// someone on a call.
const NAMED_QUESTIONS: &[(Asked, &[&str])] =
    &[(Asked::Listening, &["can you hear me", "are you there", "are you on", "are you awake", "do you hear me"])];

/// Lowercase words with punctuation gone and contractions spelled out, without the leading and
/// trailing filler. Also says whether Pano was named.
fn normalize(heard: &str) -> (String, bool) {
    let lower = heard.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'");
    let mut words: Vec<String> = Vec::new();
    for w in lower.split(|c: char| !(c.is_alphanumeric() || c == '\'')) {
        let w = w.trim_matches('\'');
        let expanded: &[&str] = match w {
            "" => &[],
            "what's" | "whats" => &["what", "is"],
            "who's" | "whos" => &["who", "is"],
            "you're" | "youre" => &["you", "are"],
            "i'm" | "im" => &["i", "am"],
            _ => {
                words.push(w.to_string());
                continue;
            }
        };
        words.extend(expanded.iter().map(|s| s.to_string()));
    }
    let named = words.iter().any(|w| NAMES.contains(&w.as_str()));
    let start = words.iter().position(|w| !LEADING.contains(&w.as_str())).unwrap_or(words.len());
    let end = words.iter().rposition(|w| !TRAILING.contains(&w.as_str())).map_or(start, |i| i + 1).max(start);
    (words[start..end].join(" "), named)
}

fn asked(heard: &str) -> Option<Asked> {
    let (phrase, named) = normalize(heard);
    if phrase.is_empty() {
        return None;
    }
    let find = |table: &[(Asked, &[&str])]| table.iter().find(|(_, qs)| qs.contains(&phrase.as_str())).map(|(a, _)| *a);
    find(QUESTIONS).or_else(|| if named { find(NAMED_QUESTIONS) } else { None })
}

/// An answer given on this computer, with no network call ("what version are you?"), or None to
/// carry on as usual. Only for a few questions whose answer is certain here.
pub fn instant(heard: &str) -> Option<String> {
    Some(match asked(heard)? {
        Asked::Version => format!(
            "I'm Panoram version {}, built on {}.",
            env!("CARGO_PKG_VERSION"),
            spoken_date(env!("PANORAM_BUILD_DATE"))
        ),
        Asked::Maker => "I was made by Projord.".to_string(),
        Asked::Name => "I'm Pano, the voice of Panoram.".to_string(),
        Asked::Listening => "Yes, I'm listening. I turn what you say into text right here on this computer. Whenever you'd like me off, just tell me.".to_string(),
        Asked::Recording => recording_answer(),
    })
}

/// Whether anything is being recorded right now: a game the user asked to record (recorder.rs),
/// or the Training Program (tester.rs).
fn recording_answer() -> String {
    if let Some(s) = crate::recorder::status().filter(|s| s.active) {
        return if s.live {
            format!("Yes, I'm recording you playing {}. Tell me when you're done.", s.game)
        } else {
            format!(
                "I'm set to record {}, and I'll start once it's in front and something's happening. You can call it off anytime.",
                s.game
            )
        };
    }
    let training = crate::tester::joined() && crate::tester::terms_current() && !crate::tester::paused();
    if training {
        if let Some(p) = crate::tester::live().recording {
            return format!("Yes, I'm recording {p} to help train me. You can pause me anytime.");
        }
        return "Not this moment. You're helping train me, though, so I record the program you're using when I can. You can pause me anytime.".to_string();
    }
    "No, I'm not recording anything right now. I do turn what you say into text here on this computer, and keep a written log of it.".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which model does what, with the free model chosen, for each way it can be set up.
    #[test]
    fn free_model_facts() {
        let key = free_split_fact(Some(Provider::Anthropic), true);
        assert!(key.contains("Anthropic (Claude) with the user's own key") && key.contains("questions stay on the free model"), "{key}");
        let projord = free_split_fact(None, true);
        assert!(projord.contains("Projord's AI") && projord.contains("daily usage"), "{projord}");
        let alone = free_split_fact(None, false);
        assert!(alone.contains("instead of trying them"), "{alone}");
        for f in [key, projord, alone] {
            assert!(f.starts_with("The free model on this computer understands"), "{f}");
        }
        // Pano's line for it says what's possible, never words to say.
        assert!(!crate::free_split::NOT_ON_FREE.contains(['"', '\u{201c}']));
    }

    /// The open model's sentence about Projord's AI replaces the built-in one only when it's given.
    #[test]
    fn projord_ai_fact_in_use_replaces_the_built_in_one() {
        assert!(projord_ai_fact(None).starts_with("AI service: Projord's AI"));
        assert_eq!(projord_ai_fact(Some("A.".into())), "A. ");
    }

    #[test]
    fn answers_clear_questions() {
        for (heard, want) in [
            ("What version are you?", Asked::Version),
            ("Pano, what's your version?", Asked::Version),
            ("Hey Pano, which version of Panoram is this?", Asked::Version),
            ("what version am I running", Asked::Version),
            ("Who made you?", Asked::Maker),
            ("Who makes Panoram?", Asked::Maker),
            ("What's your name?", Asked::Name),
            ("Who are you?", Asked::Name),
            ("Are you listening?", Asked::Listening),
            ("Pano, can you hear me?", Asked::Listening),
            ("Are you recording me right now?", Asked::Recording),
            ("Is this being recorded?", Asked::Recording),
        ] {
            assert_eq!(asked(heard), Some(want), "{heard}");
        }
    }

    #[test]
    fn leaves_commands_alone() {
        for heard in [
            "open the version history",
            "what version of Chrome is this",
            "check which version of Python is installed",
            "update to the latest version",
            "version",
            "who made this website",
            "who made this video",
            "what's the name of this song",
            "rename this file",
            "can you hear me",
            "are you there",
            "is anyone there",
            "start recording",
            "record me playing Minecraft",
            "stop recording",
            "are you recording the meeting in Zoom",
            "listen to this",
            "who are you texting",
            "what version are you on in Chrome",
            "",
        ] {
            assert_eq!(asked(heard), None, "{heard}");
        }
    }

    /// The questions answered here aren't taken by the matchers that run before them in the engine.
    #[test]
    fn earlier_matchers_leave_the_questions() {
        for (_, qs) in QUESTIONS.iter().chain(NAMED_QUESTIONS) {
            for q in *qs {
                assert!(crate::recorder::voice(q, &[]).is_none(), "recorder takes \u{201c}{q}\u{201d}");
                assert!(crate::training_voice::ask(q).is_none(), "training takes \u{201c}{q}\u{201d}");
                assert!(!crate::router::is_stop_phrase(q) && !crate::router::is_turn_off(q), "stop takes \u{201c}{q}\u{201d}");
                assert!(crate::router::voice_toggle(q).is_none(), "voice toggle takes \u{201c}{q}\u{201d}");
                assert!(crate::router::bar_command(q, true).is_none(), "the bar takes \u{201c}{q}\u{201d}");
                assert!(!crate::settings::wants_list(q) && crate::settings::wants_connect(q).is_none(), "settings take \u{201c}{q}\u{201d}");
            }
        }
    }

    #[test]
    fn answers_are_spoken_sentences() {
        for q in ["what version are you", "who made you", "what is your name", "are you listening", "are you recording"] {
            let a = instant(q).unwrap();
            assert!(a.ends_with('.') && !a.contains('\n') && !a.contains("\u{2022}"), "{a}");
        }
        assert!(instant("what version are you").unwrap().contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn dates_read_aloud() {
        assert_eq!(spoken_date("2026-12-20"), "December 20, 2026");
        assert_eq!(spoken_date("unknown"), "unknown");
    }

    /// Every tool the AI has is described in CAPABILITIES once, and every name there is a real tool.
    #[test]
    fn every_tool_described() {
        let tools: Vec<&str> = crate::brain::tool_list().into_iter().map(|(n, _)| n).collect();
        for t in &tools {
            let n = CAPABILITIES.iter().filter(|(names, _)| names.contains(t)).count();
            assert_eq!(n, 1, "the tool {t} needs exactly one sentence in CAPABILITIES (src/about.rs), saying what it lets Pano do");
        }
        for (names, sentence) in CAPABILITIES {
            assert!(!sentence.trim().is_empty(), "CAPABILITIES in src/about.rs has no sentence for {names:?}");
            for n in *names {
                assert!(tools.contains(n), "CAPABILITIES in src/about.rs names {n}, which isn't a tool any more");
            }
        }
    }

    /// Every voice command described is one its matcher recognises.
    #[test]
    fn voice_subjects_name_a_voice_sentence() {
        for (example, subject) in VOICE_SUBJECTS {
            assert!(VOICE.iter().any(|(_, e)| e == example), "{subject}: no VOICE entry with the example {example:?}");
        }
    }

    #[test]
    fn voice_commands_are_real() {
        let recognised = |p: &str| handled_here(p, &[]);
        for (sentence, example) in VOICE {
            assert!(recognised(example), "\u{201c}{example}\u{201d} isn't recognised any more; fix: {sentence}");
        }
        // The rest of what the sentences promise.
        assert!(crate::router::is_turn_off("turn off"));
        assert_eq!(crate::sleep::after_name("Hey Pano."), Some(String::new()));
        assert_eq!(crate::sleep::after_name("Pano, open Chrome."), Some("open Chrome.".into()));
        assert_eq!(crate::router::voice_toggle("be quiet"), Some(false));
        assert_eq!(crate::router::voice_toggle("Pano, stop talking"), Some(false));
        assert!(crate::voices::asks_switch("switch to the British man's voice").is_some_and(|v| v.id == "bm_fable"));
        assert!(crate::daisy::asks_song("sing me a song"));
        assert!(crate::voices::asks_switch("use Fenrir").is_some_and(|v| v.id == "am_fenrir"));
        assert!(crate::router::bar_command("pano move to the bottom right", false).is_some());
        assert!(crate::router::bar_command("you're in the way", true).is_some());
        assert!(crate::history::wants_earlier("earlier"));
        assert!(crate::recorder::voice("record me playing Minecraft", &[]).is_some());
        assert_eq!(crate::projord::ask("how much is Pro"), Some(crate::projord::Ask::Price("pro".into())));
        assert_eq!(crate::projord::ask("show me the plans"), Some(crate::projord::Ask::ShowPlans));
        assert_eq!(crate::screen_guard::answer("no"), Some(false));
        assert!(crate::connectors::ask("disconnect Stripe").is_some());
        assert_eq!(crate::connectors::ask("connect another AI service"), None, "that's settings.rs");
        assert_eq!(crate::connectors::ask("connect Gemini"), None, "AI services are settings.rs");
        assert_eq!(crate::connectors::ask("connect the model on this computer"), None);
        assert_eq!(crate::media::ask("skip this song"), Some(crate::media::Ask::Next));
        assert_eq!(crate::media::ask("go back ten seconds"), Some(crate::media::Ask::Seek(-10.0)));
        assert_eq!(crate::voiceprint::ask("forget my voice"), Some(crate::voiceprint::Ask::Off));
        assert_eq!(crate::care::ask("forget what you've learned"), Some(crate::care::Ask::Forget));
    }

    /// Pano's lines say what's possible and never give the words to say ("Say \u{201c}stop\u{201d}"):
    /// any wording works. The one exception is the phrase agreeing needs word for word, "I agree"
    /// (WRITING.md, "Don't script what people say").
    #[test]
    fn lines_never_script_what_to_say() {
        for (sentence, _) in VOICE {
            assert!(!sentence.contains('\u{201c}') && !sentence.starts_with("Say ") && !sentence.starts_with("Ask "), "{sentence}");
        }
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (i, line) in text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") || code.contains("assert") {
                    continue;
                }
                let lower = line.to_lowercase();
                // Built from parts, so this line doesn't match itself.
                let (bs, cq) = ('\\', '\u{201c}');
                let opens = [format!("say {bs}u{{201c}}"), format!("say {cq}"), format!("say {bs}\""), format!("ask {bs}u{{201c}}"), format!("ask {cq}")];
                for open in &opens {
                    for (at, _) in lower.match_indices(open) {
                        let rest = &line[at + open.len()..];
                        if !rest.starts_with("I agree") {
                            found.push(format!("{}:{}: {}", path.file_name().unwrap().to_string_lossy(), i + 1, line.trim()));
                        }
                    }
                }
            }
        }
        assert!(found.is_empty(), "lines that tell people the exact words to say:\n{}", found.join("\n"));
    }

    #[test]
    fn facts_cover_the_basics() {
        let f = facts();
        for want in [env!("CARGO_PKG_VERSION"), crate::config::TERMS_URL, crate::config::PRIVACY_URL, crate::tester::TERMS_URL, "Esc", "Whisper base"] {
            assert!(f.contains(want), "facts() is missing {want}:\n{f}");
        }
    }

    /// FNV-1a: a small, fixed hash, the same on every computer and Rust version.
    fn fnv(data: &str) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in data.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    /// The drift check: when a tool is added, removed or its description changes, this fails until
    /// someone re-reads CAPABILITIES against the tools and updates CHECKED_TOOLS.
    #[test]
    fn tools_checked() {
        let all: String = crate::brain::tool_list().iter().map(|(n, d)| format!("{n}\n{d}\n\n")).collect();
        let now = fnv(&all.replace("\r\n", "\n"));
        assert_eq!(
            now, CHECKED_TOOLS,
            "\nThe AI's tools changed since Pano's fact sheet was last checked.\n\
             Re-read CAPABILITIES in src/about.rs against the tool descriptions (brain.rs, sheets.rs,\n\
             claude_code.rs) so every sentence is still true, then set CHECKED_TOOLS to \"{now}\".\n"
        );
    }
}
