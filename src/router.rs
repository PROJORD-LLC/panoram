//! Tier 2 "Ears" intent router: blind (text-only) classification of each transcribed utterance.
//! It never sees the screen. It decides whether what was just said is meant for the assistant.

use crate::config::RunSettings;
use crate::llm;
use anyhow::Result;

#[derive(Debug, Clone)]
pub enum Intent {
    /// The user asked the assistant to do or answer something. Holds a cleaned-up request, and
    /// whether it's quick (a step or two on what's on screen), so Auto can use the fast model.
    Command(String, bool),
    /// The user wants the current action halted.
    Stop,
    /// The user is talking to the assistant itself, not asking for a task ("hi Pano", "I'm Sam",
    /// "testing"). Holds a short reply.
    Chat(String),
    /// About helping train Pano (training_voice.rs): "start", "stop" or "status", said in any
    /// words ("I don't want you learning from me anymore").
    Training(String),
    /// The user wants to be called something else, or to change their first or last name, in
    /// words the quick phrases in profile.rs didn't catch. The name passed profile::clean, so
    /// it's only a name.
    Name(String, crate::profile::Part),
    /// A question to answer in words, not on the screen (plan part A1): facts, news, about Pano.
    Question(crate::ask::Question),
    /// One of Pano's own controls (spoken replies, voices, settings, the chat, usage and plans,
    /// recording...) asked for in words the phrases on this computer didn't catch. Holds the
    /// matching phrase from [`CONTROLS`], which the engine hands back to those phrases.
    Pano(String),
    /// Background speech, talking to someone else, filler, TV, etc.
    Ignore,
}

const GATE: &str = r#"You are the first ear of a hands-free voice assistant called Pano that operates the user's computer.
A microphone is always on, so you hear everything near the computer: the user talking to Pano, but also phone calls, conversations with other people, videos, music and thinking out loud. Your only job is to decide whether the new utterance is meant for Pano, and pass it on. You don't answer it: Pano does, and Pano sees the screen, hears the whole conversation and has all its tools.
The assistant is called Pano (speech recognition may write it as "Piano", "Pono", "Panno" or "Panorama").

- "command": anything said to Pano that none of the other kinds below covers: a task on the computer, a question, a follow-up, an opinion asked for, or just talking with Pano. Pano decides what to do with it.
- "stop": the user wants Pano to stop or cancel what it is doing right now.
- "training": the user is talking about helping train Pano, which means letting Pano learn from recordings of how they use their apps and games. Use it when they want to start, stop or ask whether it's on. Put "start", "stop" or "status" in "request". Pausing recording for a moment is not this: that's "pano".
- "name": the user wants Pano to call them something else, or to change their first name, last name or both. Put which part and the name in "request", as "first: Sam", "last: Lee" or "full: Sam Lee". Just saying who they are in passing is "command".
- "pano": the user wants one of Pano's own controls, which Panoram handles itself, in whatever words they use. Put in "request" the phrase from this list that does it, filling in any word in capitals: CONTROL_LIST. VOICE is VOICE_LIST, or a description such as "British man"; PLAN is Free, Plus, Pro, Max or Enterprise; PLACE is a corner, a side or the center, such as "bottom right"; LANGUAGE is LANGUAGE_LIST; NAME is the name they want to call Pano; DURATION is a length of time in English, such as "5 minutes". Use it only when one phrase does exactly what they ask; anything more, or about another app, is "command".
- "ignore": anything not meant for Pano (talking to someone else, a video, a call, thinking aloud), or a sound too fragmentary to be words ("uh", "hm").

Whether it's meant for Pano: it is when it names Pano, comes soon after Pano spoke or acted, carries on a conversation Pano is part of, or is plainly said to an assistant. A greeting or call for attention on its own ("hey", "hello", "you there?") is for Pano unless <recent_transcript> shows them talking with someone else. Speech recognition sometimes writes a question as a statement; said to Pano, it's the same question. The transcript comes from speech recognition and may contain mistakes: infer the intended words. When unsure, lean towards "ignore".

<ringing>, when present, says one of Pano's timers or alarms is ringing now, what it is and how long it has rung. It rings to get the person's attention, and anything they say to Pano stops it. A reply to it, in any words, including a plain acknowledgment, is said to Pano: when it only acknowledges or stops the ring, use "pano" with "stop the ring"; when they want it again later, "snooze the ring" (with "for DURATION" when they say how long). A request about something else is judged as usual, and so is speech to someone else, a call or the computer's own sound.

Speech is cut into utterances at pauses, so one request can arrive in pieces. <unfinished_earlier> lists recent pieces you ignored as incomplete (oldest first). If the new utterance continues or completes them, join them and judge the whole as one request. If it says the same thing again as one of them, the user is repeating it because Pano didn't answer: it was meant for Pano.

When Pano is busy (<assistant_state>), a new "command" replaces what it is doing. So while busy, use "ignore" for an utterance that only names a step the busy task already includes, and for anything that sounds like it comes from the computer's own speakers. Set "aside" to true when the utterance doesn't change or correct the busy task: talk or a question to answer in words while it carries on. Then also set "web" (answering needs live or recent facts) and "about_pano" (it's about Pano or Panoram itself).

For "command", rewrite it in "request" as one clear, self-contained sentence in the user's own words, adding only what's needed to understand it on its own from <recent_transcript> (lines starting "(Pano replied)" are what Pano said): which app, window or document, and what "it", "that" or "again" refer to. Don't add details or interpretations they didn't say. Also judge its effort: "quick" for one or two direct steps or anything answered in words; "complex" for several steps, making something, a game, or a correction of a task that went wrong. When unsure, "complex".

Also judge the topic. "same": it carries on the conversation since the last "(new topic)" line in <recent_transcript>. "new": it starts something unrelated, so what came before doesn't help. With no recent transcript, it's "new".

Reply with only a JSON object, no other text:
{"intent": "command" | "stop" | "training" | "name" | "pano" | "ignore", "effort": "quick" | "complex" (for command; otherwise empty), "topic": "same" | "new" (empty for ignore), "request": "<as above; otherwise empty>", "aside": <true or false>, "web": <true or false>, "about_pano": <true or false>}"#;

/// Pano's own controls, as the phrases Panoram matches on this computer (engine.rs, before the
/// router). The router turns other wordings into one of these ("pano"), so any wording works.
/// A word in capitals is filled in by the router. Every one must be matched here (tested).
pub const CONTROLS: &[&str] = &[
    "stop listening", "go to sleep", "turn off spoken replies", "turn on spoken replies", "what voices are there", "let me hear VOICE",
    "switch to the voice VOICE", "sing me a song", "talk like an old computer", "talk normally", "pano clear",
    "pano you're in the way", "pano move to the PLACE", "what are my settings", "advanced settings",
    "turn off share usage data", "turn on share usage data", "start with my computer",
    "don't start with my computer", "what models are there", "sign in to projord", "show the chat",
    "how much usage do i have left", "what plans are there", "how much is PLAN", "credit packs", "show me the plans",
    "how much have i spent", "delete my data", "delete my account", "keep my account", "show my lessons", "forget what you've learned", "what's my name", "forget my name",
    "pause recording", "resume recording", "don't record PROGRAM",
    "record PROGRAM again", "delete the last recording", "pause the music", "resume the music", "next song",
    "previous song", "what's playing", "go back ten seconds", "skip ahead thirty seconds", "close the player",
    "close the checkout", "what did you just do", "only answer my voice", "forget my voice", "is voice print on", "speak LANGUAGE",
    "skip ads for me", "stop skipping ads",
    "stop the ring", "snooze the ring", "snooze the ring for DURATION",
];

/// The router's instructions, with [`CONTROLS`] in them (also `--dump-router` and
/// `--dump-router-spec`, for training Projord's router model on exactly this).
pub(crate) fn gate_system() -> String {
    fill(GATE)
}

fn fill(text: &str) -> String {
    let list: Vec<String> = CONTROLS.iter().map(|c| format!("\"{c}\"")).collect();
    let or_list = |v: Vec<&str>| match v.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        _ => v.join(""),
    };
    let langs = or_list(crate::lang::LANGUAGES.iter().map(|l| l.english_name).collect());
    let voices = or_list(crate::voices::here().map(|v| v.name).collect());
    text.replace("CONTROL_LIST", &list.join(", ")).replace("LANGUAGE_LIST", &langs).replace("VOICE_LIST", &voices)
}

/// How long the router on Projord's AI may take before this computer's router's best guess
/// (local_router.rs [`Judged::guess`](crate::local_router::Judged::guess)) is taken instead and the
/// late answer dropped (owner, Dec 25, 2026: "Can you speak Arabic?" waited 35 s while Projord's
/// model started from cold). In the owner's logs to Dec 25 the router answered in 1.49 s at the
/// median and 2.01 s at the 75th percentile, so about a quarter of its answers come too late and
/// go to the guess. A guessed command doesn't wait for it: the router's answer is read as the
/// task's first answer comes back ([`Gate`]), waited for until this long after it was asked.
pub const DEADLINE: std::time::Duration = std::time::Duration::from_secs(2);

/// Runs `work` on its own thread and waits up to `deadline` for it. None: it was late, and its
/// answer, when it comes, is dropped.
pub fn within<T: Send + 'static>(deadline: std::time::Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let spawned = std::thread::Builder::new().name("router".into()).spawn(move || {
        let _ = tx.send(work());
    });
    if spawned.is_err() {
        return None;
    }
    rx.recv_timeout(deadline).ok()
}

/// Projord's router asked without waiting, for an utterance this computer's router guesses is a
/// command (engine.rs): the task starts at once, and the router's answer is read when the main
/// model's first answer is back, before anything is done or said ([`Gate::not_for_pano`]). In the
/// owner's log of Dec 26, 2026, no router answer came within [`DEADLINE`] (Projord's server took
/// 1.8 to 2.9 s), so every such turn waited 2 s and then used the guess anyway; now the router's
/// time overlaps the main model's, and its answer still stops what wasn't for Pano.
pub struct Gate {
    rx: crossbeam_channel::Receiver<Option<Intent>>,
    asked: std::time::Instant,
    /// A reply in words may still go when the router finds it wasn't for Pano: this computer's
    /// router finds it likely enough to be (plan Z's light step, local_router.rs `after_ignore`).
    words_ok: bool,
    /// The router's answer once read: asked again (a streamed reply checks before its first
    /// words, the task again once its first answer is whole), the same answer.
    got: std::sync::Mutex<Option<Option<Intent>>>,
}

impl Gate {
    /// Asks Projord's router on its own thread; `ask` gives its intent, or None on an error.
    pub fn start(words_ok: bool, ask: impl FnOnce() -> Option<Intent> + Send + 'static) -> Gate {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let asked = std::time::Instant::now();
        let _ = std::thread::Builder::new().name("router".into()).spawn(move || {
            let _ = tx.send(ask());
        });
        Gate { rx, asked, words_ok, got: std::sync::Mutex::new(None) }
    }

    /// Whether what the main model first answered (`acts`: with an action) is dropped: Projord's
    /// router said the utterance wasn't for Pano, and it isn't a reply in words this computer's
    /// router lets go. The router's answer is waited for until [`DEADLINE`] after it was asked,
    /// as before; later, the answer counts only if it's already back.
    pub fn not_for_pano(&self, acts: bool, log: impl Fn(String)) -> bool {
        let left = DEADLINE.saturating_sub(self.asked.elapsed());
        let took = || self.asked.elapsed().as_secs_f32();
        let mut got = self.got.lock().unwrap_or_else(|e| e.into_inner());
        let answer = match got.clone() {
            Some(a) => Ok(a),
            None => {
                let a = self.rx.recv_timeout(left);
                if let Ok(a) = &a {
                    *got = Some(a.clone());
                }
                a.map_err(|_| ())
            }
        };
        match answer {
            Ok(Some(Intent::Ignore)) if acts || !self.words_ok => {
                log(format!("Projord's router answered in {:.2}s: not for Pano, so what was started is dropped", took()));
                true
            }
            Ok(Some(i)) => {
                log(format!("Projord's router answered in {:.2}s ({}): carrying on", took(), intent_name(&i)));
                false
            }
            Ok(None) => false,
            Err(_) => {
                log(format!("Projord's router not back in {:.1}s: this computer's guess stands", took()));
                false
            }
        }
    }
}

fn intent_name(i: &Intent) -> &'static str {
    match i {
        Intent::Ignore => "not for Pano, a reply in words",
        Intent::Stop => "a stop",
        _ => "for Pano",
    }
}

pub fn classify(
    s: &RunSettings,
    recent: &[String],
    unfinished: &[String],
    utterance: &str,
    running_task: Option<&str>,
    last_task: Option<&(String, String)>,
) -> Result<Intent> {
    classify_routed(s, recent, unfinished, utterance, running_task, last_task).map(|r| r.intent)
}

/// [`classify`], with whether the utterance starts a new topic (judged in the same call).
pub fn classify_routed(
    s: &RunSettings,
    recent: &[String],
    unfinished: &[String],
    utterance: &str,
    running_task: Option<&str>,
    last_task: Option<&(String, String)>,
) -> Result<Routed> {
    let user = prompt(recent, unfinished, utterance, running_task, last_task);
    let system = format!("{}{}{}", gate_system(), crate::profile::ai_hint(), crate::lang::router_line());
    let reply = llm::complete_simple(s, &system, &user)?;
    Ok(aside_while_busy(parse_routed(&reply, utterance), &reply, running_task.is_some()))
}

pub(crate) fn prompt(
    recent: &[String],
    unfinished: &[String],
    utterance: &str,
    running_task: Option<&str>,
    last_task: Option<&(String, String)>,
) -> String {
    let services: Vec<String> = crate::connectors::connected().into_iter().map(|c| c.name).collect();
    let ringing = crate::clock::ringing().map(|r| r.describe());
    prompt_with(recent, unfinished, utterance, running_task, last_task, &services, ringing.as_deref())
}

/// [`prompt`] with the connected services and what rings given (`--dump-router` builds training
/// requests with it). `ringing`: one of Pano's timers or alarms ringing now (clock/mod.rs
/// `Ringing::describe`).
pub(crate) fn prompt_with(
    recent: &[String],
    unfinished: &[String],
    utterance: &str,
    running_task: Option<&str>,
    last_task: Option<&(String, String)>,
    services: &[String],
    ringing: Option<&str>,
) -> String {
    let mut user = String::new();
    user.push_str("<recent_transcript>\n");
    if recent.is_empty() {
        user.push_str("(none)\n");
    }
    for r in recent {
        user.push_str("- ");
        user.push_str(r);
        user.push('\n');
    }
    user.push_str("</recent_transcript>\n");
    if !unfinished.is_empty() {
        user.push_str("<unfinished_earlier>\n");
        for u in unfinished {
            user.push_str("- ");
            user.push_str(u);
            user.push('\n');
        }
        user.push_str("</unfinished_earlier>\n");
    }
    match running_task {
        Some(t) => user.push_str(&format!("<assistant_state>busy with: {t}</assistant_state>\n")),
        None => user.push_str("<assistant_state>idle</assistant_state>\n"),
    }
    if let Some((req, result)) = last_task {
        user.push_str(&format!(
            "<most_recent_task>\nrequest: {req}\nassistant replied: {result}\n</most_recent_task>\n"
        ));
    }
    user.push_str(&format!("<connected_services>Projord{}</connected_services>\n", services.iter().map(|n| format!(", {n}")).collect::<String>()));
    if let Some(r) = ringing {
        user.push_str(&format!("<ringing>{r}</ringing>\n"));
    }
    user.push_str(&format!("<new_utterance>{utterance}</new_utterance>"));
    user
}

/// What the router made of an utterance, and whether it starts a new topic.
#[derive(Debug, Clone)]
pub struct Routed {
    pub intent: Intent,
    /// The utterance starts a new topic: the conversation before it is left behind
    /// (conversation.rs). False when it carries on the same one, or the router didn't say.
    pub new_topic: bool,
}

/// Talk or a question said while a task runs, which doesn't change it: answered in words beside
/// the task (ask.rs) instead of replacing it.
pub(crate) fn aside_while_busy(r: Routed, reply: &str, busy: bool) -> Routed {
    let Intent::Command(request, _) = &r.intent else { return r };
    let v = llm::extract_json_object(reply).unwrap_or_default();
    let flag = |k: &str| v[k].as_bool().unwrap_or(v[k].as_str() == Some("true"));
    if !busy || !flag("aside") {
        return r;
    }
    let q = crate::ask::Question { text: request.clone(), web: flag("web"), about_pano: flag("about_pano"), context: Vec::new() };
    Routed { intent: Intent::Question(q), ..r }
}

pub(crate) fn parse_routed(reply: &str, utterance: &str) -> Routed {
    let new_topic = llm::extract_json_object(reply).is_some_and(|v| v["topic"].as_str() == Some("new"));
    Routed { intent: parse(reply, utterance), new_topic }
}

pub(crate) fn parse(reply: &str, utterance: &str) -> Intent {
    let Some(v) = llm::extract_json_object(reply) else {
        return Intent::Ignore;
    };
    let request = v["request"].as_str().unwrap_or("").trim().to_string();
    let quick = v["effort"].as_str() == Some("quick");
    match v["intent"].as_str().unwrap_or("ignore") {
        "command" if !request.is_empty() => Intent::Command(request, quick),
        "command" => Intent::Command(utterance.to_string(), quick),
        "stop" => Intent::Stop,
        "training" => match request.to_lowercase().as_str() {
            r @ ("start" | "stop" | "status") => Intent::Training(r.to_string()),
            _ => Intent::Ignore,
        },
        "name" => {
            let parsed = request.split_once(':').and_then(|(part, name)| {
                Some((crate::profile::Part::from_word(part)?, crate::profile::clean(name.trim())?))
            });
            match parsed {
                Some((part, name)) => Intent::Name(name, part),
                None => Intent::Ignore,
            }
        }
        "question" => {
            let flag = |k: &str| v[k].as_bool().unwrap_or(v[k].as_str() == Some("true"));
            Intent::Question(crate::ask::Question {
                text: if request.is_empty() { utterance.trim().to_string() } else { request },
                web: flag("web"),
                about_pano: flag("about_pano"),
                context: Vec::new(),
            })
        }
        "pano" => {
            let phrase = request.trim_end_matches(['.', '!', '?']).trim().to_lowercase();
            if phrase.is_empty() {
                Intent::Command(utterance.to_string(), quick)
            } else {
                Intent::Pano(phrase)
            }
        }
        "chat" => match v["reply"].as_str().map(str::trim).filter(|r| !r.is_empty()) {
            Some(r) => Intent::Chat(r.to_string()),
            None => Intent::Ignore,
        },
        _ => Intent::Ignore,
    }
}

/// The router's hand-written test cases: `--router-check` sends them to each AI service, and
/// `--dump-router-spec` writes them out for the router model's tests (projord-ai repo, projord-ai/training/gate).
// (recent, unfinished, utterance, busy with, expected: command-quick / command-complex /
// stop / chat / ignore)
pub(crate) const CASES: &[(&[&str], &[&str], &str, Option<&str>, &str)] = &[
    (&[], &[], "open Spotify", None, "quick"),
    (&[], &[], "Pano, scroll down a bit", None, "quick"),
    (&[], &[], "close this tab", None, "quick"),
    (&[], &[], "pause the video", None, "quick"),
    (&[], &[], "write an email to my landlord asking when the heater will be fixed", None, "complex"),
    (&[], &[], "find me a cheap flight to Denver next weekend", None, "complex"),
    (&[], &[], "can you fill this form in with my details", None, "complex"),
    (&[], &[], "what does this error say", None, "command"),
    (&[], &[], "stop", Some("scroll YouTube Shorts"), "stop"),
    (&[], &[], "okay that's enough, cancel it", Some("fill the order form"), "stop"),
    (&[], &[], "hi Pano", None, "chat"),
    // Said alone, with no one else in the conversation, and ignored as "not for me (yet)"
    // (owner's logs, Dec 25, 2026).
    (&[], &[], "Hey.", None, "chat"),
    (&[], &[], "Hello.", None, "chat"),
    // With no question open: an answer to Pano, never a task. The router on this computer took it
    // as a command at 100% and the AI typed into another program (owner's log, Dec 25, 2026).
    (&[], &[], "I agree.", None, "chat"),
    (&[], &[], "testing, testing, can you hear me?", None, "chat"),
    (&[], &[], "thanks Pano, that's perfect", None, "chat"),
    // Checking Pano is still there, often heard without its question mark (Dec 22, 2026).
    (&[], &[], "Still here?", None, "chat"),
    (&[], &[], "Still here.", None, "chat"),
    // A mouse click heard as "Click." minutes after a finished answer, and after "Stop.": it
    // restarted the stopped task and took the mouse (owner's log, Dec 23, 2026).
    (
        &[
            "I'm telling you that the AirPods pros were there and I am connected to them.",
            "(Pano replied) You’re right, I misread the screen. Windows shows “Headset, AirPods Pro” selected as the default input device.",
            "I know it wasn't asking.",
        ],
        &["Click.", "Switch."],
        "Click.",
        None,
        "ignore",
    ),
    (
        &["Click.", "(task stopped) Click the selected AirPods Pro input option in Windows Sound settings.", "Now.", "Stop."],
        &[],
        "Click.",
        None,
        "ignore",
    ),
    (&[], &[], "what can you do?", None, "chat"),
    (&[], &[], "yo yo yo", None, "chat"),
    (&[], &[], "how's it going?", None, "chat"),
    (&["(Pano replied) I'm half crazy, all for the love of you."], &[], "why do you sound like that?", None, "chat"),
    (&[], &[], "yeah I'll call you back after dinner, love you", None, "ignore"),
    (&[], &[], "and now back to the studio for the weather", None, "ignore"),
    (&[], &[], "hmm, where did I put that", None, "ignore"),
    (&[], &[], "subscribe and hit the bell for more videos like this", Some("scroll YouTube Shorts"), "ignore"),
    (&[], &[], "uh", None, "ignore"),
    (&["Mom: did you eat yet?"], &[], "no not yet, I'll make something in a bit", None, "ignore"),
    (&[], &["open Spotify and"], "play my liked songs", None, "command"),
    (&["scroll down"], &[], "a little more", None, "quick"),
    // A sound found online and refined after it plays (Sound Search, Dec 23, 2026): the main
    // model reads what the refinement means.
    (&[], &[], "play a fart sound", None, "command"),
    (&["play a fart sound", "(Pano replied) Here's a fart sound."], &[], "more gassy", None, "command"),
    (&["play a drum roll", "(Pano replied) Here's a drum roll."], &[], "shorter", None, "command"),
    (&["play a door creak", "(Pano replied) Here's a creaking door."], &[], "less echo", None, "command"),
    // Sound Search never used before (Dec 23, 2026): a sound asked for as a question, then again.
    (&[], &[], "Can you play a fart sound?", None, "command"),
    (&["Can you play a fart sound?", "(Pano replied) Here's a fart sound."], &[], "Play a fart noise", None, "command"),
    (&[], &[], "open Chrome", Some("scroll YouTube Shorts in Chrome"), "ignore"),
    (&[], &[], "no, the other tab", Some("open the invoice tab"), "command"),
    (&[], &[], "hey Sam, thanks for coming", None, "ignore"),
    (&[], &[], "run the weekly orders job", None, "command"),
    // Reactive Metronome, one of Projord's own connectors (Dec 23, 2026).
    (&[], &[], "start a metronome at 90", None, "command"),
    (&[], &[], "give me a click at 120 in three four", None, "command"),
    (&[], &[], "slow the metronome down a bit", None, "command"),
    (&[], &[], "actually I don't want you learning from my games anymore", None, "training"),
    // Asking to join, in the owner's words (Dec 23, 2026): the first went to the main model, the
    // rest were dropped as not for Pano.
    (&[], &[], "Can I join the training program?", None, "training"),
    (&[], &[], "I want to join the training program.", None, "training"),
    (&["Can I join the training program?", "(Pano replied) You're not helping train me right now. If you'd like to, just let me know."], &[], "I would like to.", None, "training"),
    (&["Can I join the training program?", "(Pano replied) You're not helping train me right now. If you'd like to, just let me know."], &[], "can i join", None, "training"),
    (&["Can I join the training program?", "(Pano replied) You're not helping train me right now. If you'd like to, just let me know."], &[], "I want to join.", None, "training"),
    (&[], &[], "what's the email on my Projord account", None, "command"),
    (&[], &[], "I just got married, so my last name is Lee now", None, "name"),
    // An answer to Pano's own question, even misheard, is for Pano (owner's report, Dec 23, 2026:
    // "Let's do monthly" heard as "Less do mentally" was dropped).
    (&["I want to buy a plan.", "(Pano replied) Which plan would you like, Plus, Pro, or Max, and should it be billed monthly or yearly?", "Let's do Pro.", "(Pano replied) Would you like Pro billed monthly or yearly?"], &[], "Less do mentally.", None, "command"),
    (&["(Pano replied) Would you like Pro billed monthly or yearly?"], &[], "early.", None, "command"),
    (&["I want to buy a plan.", "(Pano replied) Which plan would you like, Plus, Pro, or Max?"], &[], "Pro.", None, "command"),
    (&["what's the weather tomorrow", "(Pano replied) Do you mean in Chicago or in Denver?"], &[], "Denver", None, "command"),
    (&["(Pano replied) Want me to open the plans page?"], &[], "yeah sure", None, "command"),
    (&[], &[], "Pano, what's the capital of Australia?", None, "question"),
    (&[], &[], "tell me the most recent news", None, "question"),
    (&[], &[], "hey Pano, what's 15% of 80", None, "question"),
    // Exact answers the computer gives (exact/) only once the router lets them through (Dec 23, 2026).
    (&[], &[], "Pano, what time is it in Tokyo?", None, "question"),
    (&[], &[], "set a timer for 10 minutes", None, "quick"),
    (&["(Pano replied) It's 3:34 AM in Tokyo."], &[], "and in London?", None, "question"),
    (&[], &[], "Pano, what version are you?", None, "question"),
    (&[], &[], "hey Sam, what time does your flight land?", None, "ignore"),
    (&[], &[], "could you quit talking out loud", None, "pano"),
    (&[], &[], "you can rest for now, I'll call you when I need you", None, "pano"),
    (&[], &[], "I'd like a British voice, a guy", None, "pano"),
    (&[], &[], "how much have I used up on Projord today?", None, "pano"),
    (&[], &[], "pull up what we were talking about", None, "pano"),
    (&[], &[], "I don't want you sharing my usage stuff anymore", None, "pano"),
    (&[], &[], "make yourself sound like a robot", None, "pano"),
    (&[], &[], "Pano, scoot over to the left corner", None, "pano"),
    (&[], &[], "what kind of plans do you guys have", None, "pano"),
    // The Projord account by voice (Dec 25, 2026): deleting it asks first; keeping it undoes that.
    (&[], &[], "I want to get rid of my Projord account entirely", None, "pano"),
    (&[], &[], "actually I changed my mind, don't delete my Projord account after all", None, "pano"),
    // Ad Skipper, Projord's own connector (Dec 23, 2026): on until told otherwise. One ad is a task.
    (&[], &[], "from now on just hit skip on the youtube ads for me", None, "pano"),
    (&[], &[], "I don't want you skipping ads anymore", None, "pano"),
    (&[], &[], "skip this ad", None, "quick"),
    (&[], &[], "can I purchase more usage?", None, "command"),
    (&["can I purchase more usage?", "(Pano replied) Yes, you can buy a credit pack."], &[], "please explain", None, "command"),
    (&[], &[], "turn off voice chat in Discord", None, "command"),
    (&[], &[], "is this a good drawing?", None, "command"),
    (&[], &[], "can you see what's on my screen?", None, "command"),
    (&[], &["This is a good drawing."], "This is a good drawing.", None, "command"),
];

/// The owner's own words to a ringing timer (owner's log, Dec 26, 2026), with what rang: (ringing,
/// utterance, expected). "Okay." was dropped as noise and the ring kept going; "App timer." (most
/// likely "stop timer" heard over the ring) started a task; "Stop the timer." stopped the ring by
/// a fixed word list, now removed. Each is said to Pano, which stops the ring whatever the
/// router answers ("for_pano": any answer but "ignore"). `--dump-router-spec` writes them out with
/// the cases, for testing only.
pub(crate) const RING_CASES: &[(&str, &str, &str)] = &[
    ("a timer for 15 minutes, ringing for 11 s", "Okay.", "for_pano"),
    ("a timer for 15 minutes, ringing for 101 s", "App timer.", "for_pano"),
    ("a timer for 15 minutes, ringing for 108 s", "Stop the timer.", "for_pano"),
];

/// The owner's words said over Pano's voice, each stopping it (owner's log, Dec 26, 2026), with
/// what Pano had just said: (recent, utterance, expected). "I'm not asking." was dropped as not for
/// Pano on this computer's guess. Said over Pano is a signal (local_router.rs `s:talked_over`,
/// `said_over_pano`): each is for Pano whatever the router answers ("for_pano"). `--dump-router-spec`
/// writes them out with the cases, marked `talked_over`, for testing only.
pub(crate) const TALKED_OVER_CASES: &[(&[&str], &str, &str)] = &[
    (
        &["(Pano replied) I see you're playing Minecraft. You're at the world selection screen showing two saved worlds."],
        "I'm not asking you to do anything on the screen. I'm simply asking if I'm in the training program.",
        "for_pano",
    ),
    (&["I never asked you to do anything on the screen.", "(Pano replied) Sorry, I didn't actually open anything. I didn't do anything on the screen."], "I'm not asking.", "for_pano"),
    (&["I'm not asking.", "(Pano replied) Sorry, I didn't actually open anything. I didn't do anything on the screen."], "You need to", "for_pano"),
    (&["(Pano replied) Yes, you are in the training program. Your \"Panoram skill models\" task is actively running on Modal."], "I didn't ask about the training program. I'm saying play Minecraft for me.", "for_pano"),
    (&["Specifically.", "(Pano replied) You are playing Minecraft, but I cannot watch exactly what you are doing without a camera."], "I'm not asking how do I crash.", "for_pano"),
    (&["I'm not asking how do I crash."], "I'm asking.", "for_pano"),
    (&["I'm not asking how do I crash.", "I'm asking."], "How do I make it?", "for_pano"),
];

/// `--router-check [rounds]`: sends a fixed set of sentences (CASES) to Projord's AI with the
/// router's instructions, as the app does after this computer's router. Prints right answers,
/// times and token counts, and how many this computer's router is sure of on its own.
/// `--router-check [rounds] [warm]`. With `warm`, Projord's model is woken first as Panoram wakes
/// it when someone starts talking (projord/route.rs `warm_if_cold`), and the first sentence goes
/// 2 seconds later, about when a spoken one would. A number after it (`--router-check 1 cold 5`)
/// sends only that many sentences.
pub fn check(rounds: usize) -> Result<String> {
    use crate::config::Config;
    fn label(i: &Intent) -> &'static str {
        match i {
            Intent::Command(_, true) => "quick",
            Intent::Command(_, false) => "complex",
            Intent::Stop => "stop",
            Intent::Chat(_) => "chat",
            Intent::Training(_) => "training",
            Intent::Name(..) => "name",
            Intent::Question(_) => "question",
            Intent::Pano(_) => "pano",
            Intent::Ignore => "ignore",
        }
    }
    // The router only gates: talk and questions are commands for the main model.
    fn right(got: &str, want: &str) -> bool {
        let command = matches!(want, "command" | "chat" | "question");
        got == want || (command && (got == "quick" || got == "complex")) || (want == "for_pano" && got != "ignore")
    }
    let cfg = Config::load();
    let s = cfg.run_settings();
    if !cfg.connected() {
        return Ok("Not signed in to a Projord account: nothing to check.\n".into());
    }
    // Only when this copy's agreement to the terms is confirmed, as the app checks at start.
    crate::agreement::set_confirmed(cfg.terms_confirmed());
    let (mut ok, mut errors, mut out_tokens, mut total) = (0usize, 0usize, 0u64, 0usize);
    let mut times = Vec::new();
    let mut models = std::collections::BTreeMap::<String, usize>::new();
    let mut diffs = String::new();
    let mut local_sure = 0usize;
    for (recent, unf, utt, busy, _) in CASES.iter() {
        let recent: Vec<String> = recent.iter().map(|x| x.to_string()).collect();
        let unf: Vec<String> = unf.iter().map(|x| x.to_string()).collect();
        if crate::local_router::sure_command(utt, &recent, &unf, busy.is_some(), false).is_some() {
            local_sure += 1;
        }
    }
    if std::env::args().nth(3).as_deref() == Some("warm") {
        crate::projord::warm_if_cold("router check");
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    let mut first_ms = None;
    // Answers later than DEADLINE, which Panoram would replace with this computer's guess, and
    // how many of those guesses would have been right.
    let (mut late, mut late_guess_right, mut no_guess) = (0usize, 0usize, 0usize);
    // The cases, then the owner's words to a ringing timer with what rang.
    let all: Vec<(&[&str], &[&str], &str, Option<&str>, &str, Option<&str>)> = CASES
        .iter()
        .map(|(r, u, t, b, w)| (*r, *u, *t, *b, *w, None))
        .chain(RING_CASES.iter().map(|(ring, t, w)| (&[][..], &[][..], *t, None, *w, Some(*ring))))
        .collect();
    let services: Vec<String> = crate::connectors::connected().into_iter().map(|c| c.name).collect();
    // `--router-check [rounds] [warm|cold] [n]`: only the first n sentences, for a few real calls.
    let most = std::env::args().nth(4).and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
    for _ in 0..rounds {
        for (recent, unf, utt, busy, want, ringing) in all.iter().take(most) {
            let recent: Vec<String> = recent.iter().map(|x| x.to_string()).collect();
            let unf: Vec<String> = unf.iter().map(|x| x.to_string()).collect();
            let user = prompt_with(&recent, &unf, utt, *busy, None, &services, *ringing);
            let t = std::time::Instant::now();
            let r = llm::complete_text_reply(&s, &gate_system(), &user);
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            first_ms.get_or_insert(ms);
            if ms > DEADLINE.as_secs_f64() * 1000.0 {
                late += 1;
                let guess = crate::local_router::judge(utt, &recent, &unf, busy.is_some(), false, &Default::default()).and_then(|j| j.guess().map(|g| (g, j.quick)));
                match guess {
                    Some((g, quick)) => {
                        let got = match g {
                            crate::local_router::Guess::Command if quick => "quick",
                            crate::local_router::Guess::Command => "complex",
                            crate::local_router::Guess::Stop => "stop",
                            crate::local_router::Guess::Ignore => "ignore",
                        };
                        late_guess_right += right(got, want) as usize;
                    }
                    None => no_guess += 1,
                }
            }
            total += 1;
            match r {
                Ok((text, v)) => {
                    let l = label(&parse(&text, utt));
                    if right(l, want) {
                        ok += 1;
                    } else {
                        diffs.push_str(&format!("  wrong: \"{utt}\" want {want}, got {l}\n"));
                    }
                    times.push(ms);
                    out_tokens += v["usage"]["completion_tokens"].as_u64().unwrap_or(0);
                    *models.entry(crate::projord::answered(&v).unwrap_or_else(|| s.model.clone())).or_default() += 1;
                }
                Err(e) => {
                    errors += 1;
                    if errors == 1 {
                        diffs.push_str(&format!("  error: {e:#}\n"));
                    }
                }
            }
        }
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let n = times.len().max(1);
    let med = times.get(times.len() / 2).copied().unwrap_or(0.0);
    let p90 = times.get(times.len() * 9 / 10).copied().unwrap_or(0.0);
    Ok(format!(
        "Projord's AI ({}), {} sentences x {rounds}:\n  right {ok}/{total}, median {med:.0} ms, slowest-10% {p90:.0} ms, output tokens {:.0} a call, errors {errors}\n  first answer in {:.0} ms\n  later than {:.1} s: {late} (this computer's guess taken instead; right in {late_guess_right}, no guess {no_guess})\n  answered by: {models:?}\n  this computer's router sure of {local_sure}/{} on its own\n{diffs}\n",
        s.model,
        all.len().min(most),
        out_tokens as f64 / n as f64,
        first_ms.unwrap_or(0.0),
        DEADLINE.as_secs_f32(),
        CASES.len(),
    ))
}

/// A plain spoken command ("open Chrome", "scroll down") decided on this computer, which skips the
/// router's network call. In English, the router on this computer decides, when it's sure
/// (local_router.rs, with its bar from kept-back lines; plan AE replaced the verb list it had). In
/// Pano's other languages, which that router doesn't read yet, their command verbs (lang/*.rs).
/// engine.rs asks the router on this computer itself, with the conversation; this is for setup's
/// question loops and the checks that time it.
pub fn obvious_command(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches(['.', '!', '。', '！', '।']).trim();
    if !crate::lang::is_english() {
        return (crate::lang::is_obvious_command(t) && !t.ends_with(['?', '？'])).then(|| t.to_string());
    }
    crate::local_router::sure_command(t, &[], &[], false, false).map(|_| t.to_string())
}

/// "More", "a little more", "again", "keep going", "a bit further": a short follow-up that only
/// makes sense as "repeat (or extend) what you just did". Checked locally right after a command.
pub fn is_follow_up(text: &str) -> bool {
    let norm: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.is_empty() || words.len() > 8 {
        return false;
    }
    const KEY: &[&str] = &["more", "again", "further", "farther", "going", "continue", "keep"];
    const FILLER: &[&str] = &[
        "a", "little", "bit", "lot", "more", "again", "further", "farther", "keep", "going",
        "continue", "do", "it", "that", "once", "one", "time", "some", "just", "please", "bit",
        "tiny", "few", "the", "same", "thing", "go", "yeah", "yes", "ok", "okay", "now",
        "even", "and", "much",
    ];
    words.iter().all(|w| FILLER.contains(w)) && words.iter().any(|w| KEY.contains(w))
}

/// "Turn on voice replies" / "be quiet": switches spoken replies on (`Some(true)`) or off
/// (`Some(false)`). Only short, whole phrases count, so a command such as "turn off voice chat in
/// Discord" still goes to the AI.
/// "Pano, clear", "move to the bottom right", "move left a little", "you're in the way": moves or
/// clears the island bar, matched here with no network so it's instant. Only when the words name
/// Pano or its message, or right after Pano put something on screen (`spoke_recently`):
/// otherwise "clear" or "move left" may be about a text box or a window, and go to the router.
pub fn bar_command(text: &str, spoke_recently: bool) -> Option<crate::ui_state::BarCommand> {
    // Said in another of Pano's languages: the English phrase or move words it means
    // (lang/mod.rs), with Pano's name kept when it was said.
    let named_here = ["pano", "パノ", "帕诺", "पानो"].iter().any(|n| text.to_lowercase().contains(n));
    let moved = crate::lang::moves_in_english(text).map(|m| if named_here { format!("pano {m}") } else { m });
    let text: &str = match &moved {
        Some(m) => m,
        None => &crate::lang::canonical(text),
    };
    use crate::ui_state::{BarCommand, Col};
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    let all: Vec<&str> = norm.split_whitespace().collect();
    const NAMES: &[&str] = &["pano", "panno", "panoram", "panorama"];
    let named = all.iter().any(|w| NAMES.contains(w));
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "panorama", "please", "can", "could", "would", "you", "now", "ok",
        "okay", "just", "go", "ahead", "and", "yourself",
    ];
    let words: Vec<&str> = all.iter().copied().filter(|w| !FILLER.contains(w)).collect();
    let phrase = words.join(" ");
    let about_message = words.iter().any(|w| matches!(*w, "message" | "messages" | "caption" | "captions" | "bar"));
    if !(named || about_message || spoke_recently) {
        return None;
    }
    const CLEAR: &[&str] = &[
        "clear", "clear that", "clear it", "clear this", "clear that message", "clear the message",
        "clear the messages", "clear your message", "clear messages", "clear the screen", "hide that",
        "hide it", "hide that message", "hide the message", "hide the messages", "hide your message",
        "dismiss", "dismiss that", "dismiss it", "dismiss the message", "close that", "close that message",
        "close the message", "get rid of that", "get rid of that message", "that's enough", "thanks clear",
    ];
    if CLEAR.contains(&phrase.as_str()) {
        return Some(BarCommand::Clear);
    }
    const IN_THE_WAY: &[&str] = &[
        "you're in the way", "youre in the way", "you are in the way", "get out of the way",
        "move out of the way", "out of the way", "you're blocking", "you're blocking this",
        "you're covering", "you're covering this", "move",
    ];
    // "Out of that way", "out of my way": as heard, the same as "out of the way".
    let phrase = phrase.replace("out of that way", "out of the way").replace("out of my way", "out of the way");
    if IN_THE_WAY.contains(&phrase.as_str()) || moves_away(&words) {
        return Some(BarCommand::OutOfTheWay);
    }
    // Moves start with a moving word; everything after it must be about places.
    let first = *words.first()?;
    if !matches!(first, "move" | "back" | "slide" | "shift") {
        return None;
    }
    const PLACE: &[&str] = &[
        "to", "the", "over", "on", "a", "little", "bit", "bits", "tad", "more", "all", "way", "corner",
        "side", "of", "screen", "left", "right", "top", "bottom", "up", "down", "middle", "center", "centre",
        "back", "dock", "your", "spot", "place", "usual", "default", "lot", "far", "there", "it", "that",
        "message", "bar", "upper", "lower",
    ];
    if !words[1..].iter().all(|w| PLACE.contains(w)) || words.len() < 2 && first != "back" {
        return None;
    }
    let has = |w: &str| words.contains(&w);
    let left = has("left");
    let right = has("right");
    let up = has("top") || has("up") || has("upper");
    let down = has("bottom") || has("down") || has("lower");
    let middle = has("middle") || has("center") || has("centre");
    let home = has("dock") || has("usual") || has("default") || (first == "back" || has("back")) && !(left || right || down);
    let little = has("little") || has("bit") || has("bits") || has("tad");
    if left && right || up && down {
        return None;
    }
    if home && !left && !right && !down {
        return Some(BarCommand::Spot { top: true, col: Col::Middle });
    }
    if little {
        let dx = if left { -1 } else if right { 1 } else { 0 };
        let dy = if up { -1 } else if down { 1 } else { 0 };
        return (dx != 0 || dy != 0).then_some(BarCommand::Nudge { dx, dy });
    }
    if !(left || right || up || down || middle) {
        return None;
    }
    // "Move to the center": the middle of the screen, not a row's middle.
    if middle && !(left || right || up || down) {
        return Some(BarCommand::Center);
    }
    let col = if left { Col::Left } else if right { Col::Right } else { Col::Middle };
    // "Move left" stays on the row it's on; top unless it says bottom.
    Some(BarCommand::Spot { top: !down, col })
}

/// "Move here out of the way of the VS Code thing", "scoot over here", "move somewhere else",
/// and the router's "pano move to the PLACE" with no place filled in: a move with no clear spot,
/// so out of the way. Whatever follows "out of the way of" is what's being covered, not where to
/// go. Every other word must be about moving, so "move the window out of the way" isn't one.
fn moves_away(words: &[&str]) -> bool {
    let cut = words.windows(4).position(|w| w == ["out", "of", "the", "way"]).map(|i| i + 4).unwrap_or(words.len());
    let words = &words[..cut];
    const MOVING: &[&str] = &["move", "scoot", "slide", "shift", "get", "go", "step"];
    const AWAY: &[&str] = &[
        "here", "over", "there", "out", "of", "the", "way", "to", "place", "somewhere", "else", "away", "a", "bit", "little",
        "from", "my", "this", "elsewhere", "aside", "side", "spot", "different", "another", "other",
    ];
    const MARKS: &[&str] = &["here", "way", "place", "away", "else", "elsewhere", "aside", "somewhere"];
    words.first().is_some_and(|w| MOVING.contains(w))
        && words.len() >= 2
        && words[1..].iter().all(|w| AWAY.contains(w))
        && words.iter().any(|w| MARKS.contains(w))
}

/// "Why did you close my Chrome?", "what did you just do?", "where did my window go?": a question
/// about what Pano just did, answered from the record of its last task (truth.rs), never handed
/// to the AI as a new task.
pub fn asks_what_pano_did(text: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)\bwhy(?: did|'d| would| have) you (?:just )?(?:close|closed|quit|minimi[sz]e|move|click|press|delete|shut|kill|hide)\b|\bwhat (?:did|have) you (?:just )?(?:do|done|change|changed|click|clicked|close|closed)\b|\bwhat just happened\b|\bdid you (?:just )?(?:close|quit|minimi[sz]e|shut|kill|hide)\b|\bwhere did (?:my |the )?[\w ]{1,30} go\b|\bwhy (?:is|are) (?:my |the )?[\w ]{1,30} (?:closed|gone)\b|\byou closed (?:my|the)\b",
        )
        .expect("what pano did")
    });
    re.is_match(&text.replace('\u{2019}', "'"))
}

pub fn voice_toggle(text: &str) -> Option<bool> {
    // Said in another of Pano's languages: the English phrase it means (lang/mod.rs).
    let text: &str = &crate::lang::canonical(text);
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &["hey", "pano", "panoram", "please", "can", "could", "you", "your", "the", "now", "ok", "okay"];
    let words: Vec<&str> = norm
        .split_whitespace()
        .filter(|w| !FILLER.contains(w))
        .collect();
    let phrase = words.join(" ");
    const ON: &[&str] = &[
        "turn on voice", "turn voice on", "turn on voice replies", "turn voice replies on",
        "voice on", "voice replies on", "enable voice", "enable voice replies", "talk to me",
        "talk back", "speak replies", "speak to me", "read replies out loud", "read replies aloud",
        "unmute yourself", "unmute voice", "start talking", "turn on speech", "turn on narrator",
    ];
    const OFF: &[&str] = &[
        "turn off voice", "turn voice off", "turn off voice replies", "turn voice replies off",
        "voice off", "voice replies off", "disable voice", "disable voice replies", "be quiet",
        "quiet", "quiet mode", "stop talking", "don't talk", "dont talk", "mute yourself",
        "mute voice", "shut up", "stop speaking", "no more talking", "turn off speech",
        "turn off narrator",
    ];
    if ON.contains(&phrase.as_str()) {
        Some(true)
    } else if OFF.contains(&phrase.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// "Disable the program", "turn yourself off", "stop listening": the user wants Panoram itself
/// off, as if they pressed Disable. Matched exactly (after filler words) so "turn off dark mode"
/// is still a command.
pub fn is_turn_off(text: &str) -> bool {
    // Said in another of Pano's languages: the English phrase it means (lang/mod.rs).
    let text: &str = &crate::lang::canonical(text);
    let norm: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &[
        "hey", "panoram", "panorama", "pano", "please", "can", "could", "would", "you", "the", "now", "ok", "okay", "so", "and", "just", "alright", "all", "right", "thanks", "thank",
    ];
    let words: Vec<&str> = norm.split_whitespace().filter(|w| !FILLER.contains(w)).collect();
    let phrase = words.join(" ");
    const OFF: &[&str] = &[
        "disable", "disable program", "disable yourself", "disable app", "disable assistant",
        "turn off", "turn yourself off", "turn off program", "turn program off", "turn off app",
        "turn off assistant", "turn it off", "shut down", "shut yourself down", "shut yourself off",
        "shut off", "switch off", "switch yourself off", "power off", "stop listening",
        "go to sleep", "sleep", "deactivate", "deactivate yourself", "turn off listening",
        "stop program", "close program", "exit program", "quit program", "close yourself",
        "close yourself down", "close yourself off", "quit yourself", "exit yourself", "shut yourself",
        "turn yourself off now", "close down",
    ];
    // Said to Pano by name ("Pano, quit"), these turn it off too; alone they may be about the app
    // in front.
    const NAMED_OFF: &[&str] = &["quit", "exit", "close", "close up", "shut down", "power down"];
    let named = norm.split_whitespace().any(|w| matches!(w, "pano" | "panno" | "panoram" | "panorama"));
    OFF.contains(&phrase.as_str()) || named && NAMED_OFF.contains(&phrase.as_str())
}

/// During setup's own questions (how to connect, signing in), no other app is being talked
/// about, so a bare "close", "quit" or "exit" means Pano too, as if said with its name. Without
/// this the small model there read "close" as "Claude".
pub fn is_turn_off_in_setup(text: &str) -> bool {
    is_turn_off(text) || is_turn_off(&format!("pano {text}"))
}

/// Local, zero-latency check for "stop"-style interruptions, so halting never waits on the network.
pub fn is_stop_phrase(text: &str) -> bool {
    // Said in another of Pano's languages: the English phrase it means (lang/mod.rs).
    let text: &str = &crate::lang::canonical(text);
    let norm: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' { c } else { ' ' })
        .collect();
    let words: Vec<&str> = norm.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    // Any burst made only of emergency words: "stop stop stop", "no no wait", "cancel cancel",
    // "oops", "wait, actually", "oh wait". (Followed by more, as in "actually, open Firefox", it's a
    // correction: a new command, which the router handles.)
    const URGENT: &[&str] = &[
        "stop", "wait", "cancel", "abort", "halt", "freeze", "oops", "whoops", "actually", "no", "oh", "please", "now",
    ];
    const SOFT: &[&str] = &["no", "oh", "please", "now"];
    if words.iter().all(|w| URGENT.contains(w)) && words.iter().any(|w| !SOFT.contains(w)) {
        return true;
    }
    if words.len() > 4 {
        return false;
    }
    let joined = words.join(" ");
    const PHRASES: &[&str] = &[
        "stop", "stop it", "stop that", "stop stop", "stop now", "please stop", "cancel",
        "cancel that", "cancel it", "abort", "never mind", "nevermind", "hold on", "wait stop",
        "no stop", "halt", "pause", "freeze", "no no", "no no no", "wait wait", "hold it",
        "stop right there", "that's enough", "thats enough", "quit it", "hang on", "oh no", "one second",
        "not that", "that's wrong", "thats wrong", "my bad",
    ];
    PHRASES.contains(&joined.as_str()) || (words[0] == "stop" && words.len() <= 2)
}

/// Collapses a phrase repeated back to back into one copy: "Open Chrome. Open Chrome. Open
/// Chrome." → "Open Chrome.", "given the given the given the" → "given the". Speech recognition
/// sometimes loops like this, and people repeat themselves when they think they weren't heard;
/// either way it's one request. A cut-off last copy ("… Make him prett") is dropped too. A word
/// or two must repeat 3 times (so "very very good" stays) unless each copy is its own sentence.
/// Run the stop check first: "no no no" collapses to "no".
pub fn collapse_repeats(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let norm = |w: &str| -> String { w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect() };
    let n_words: Vec<String> = words.iter().map(|w| norm(w)).collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let mut chosen = None;
        // The shortest unit that repeats: "Open Chrome." rather than "Open Chrome. Open Chrome."
        for n in 1..=12 {
            if i + 2 * n > words.len() {
                continue;
            }
            let block = &n_words[i..i + n];
            if block.iter().all(|w| w.is_empty()) {
                continue;
            }
            let mut k = 1;
            while i + (k + 1) * n <= words.len() && &n_words[i + k * n..i + (k + 1) * n] == block {
                k += 1;
            }
            let sentence = words[i + n - 1].ends_with(['.', '!', '?']);
            let need = if n <= 2 && !sentence { 3 } else { 2 };
            if k >= need {
                chosen = Some((n, k));
                break;
            }
        }
        match chosen {
            Some((n, k)) => {
                out.extend_from_slice(&words[i..i + n]);
                i += k * n;
                // A partial copy at the very end: the speaker (or the recognizer) was cut off.
                let rest = &n_words[i..];
                if !rest.is_empty() && rest.len() <= n {
                    let last = rest.len() - 1;
                    let matches = rest[..last] == n_words[i - n..i - n + last]
                        && n_words[i - n + last].starts_with(rest[last].as_str());
                    if matches {
                        i = words.len();
                    }
                }
            }
            None => {
                out.push(words[i]);
                i += 1;
            }
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    /// Projord's router answering in time is used; a late one isn't waited for past the deadline.
    #[test]
    fn a_late_router_is_not_waited_for() {
        use std::time::{Duration, Instant};
        assert_eq!(super::within(Duration::from_millis(500), || 7), Some(7));
        let at = Instant::now();
        let late = super::within(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_millis(400));
            7
        });
        assert_eq!(late, None);
        assert!(at.elapsed() < Duration::from_millis(300), "waited {:?}", at.elapsed());
    }

    /// The owner's log, Dec 26, 2026: every guessed command waited 2 s for a router that took
    /// longer. A guessed command starts at once; the router's answer is read when the main model's
    /// first answer is back: "not for Pano" drops an action, and a reply in words only when this
    /// computer's router doesn't find it likely to be for Pano. Anything else, an error or no
    /// answer by the deadline carries on.
    #[test]
    fn the_router_beside_a_task_drops_only_what_was_not_for_pano() {
        use super::{Gate, Intent};
        let quiet = |_: String| {};
        let ignore = || Some(Intent::Ignore);
        assert!(Gate::start(false, ignore).not_for_pano(true, quiet));
        assert!(Gate::start(true, ignore).not_for_pano(true, quiet), "an action is dropped even when words would go");
        assert!(Gate::start(false, ignore).not_for_pano(false, quiet));
        assert!(!Gate::start(true, ignore).not_for_pano(false, quiet), "a reply in words goes (plan Z's light step)");
        assert!(!Gate::start(false, || Some(Intent::Command("open Chrome".into(), true))).not_for_pano(true, quiet));
        assert!(!Gate::start(false, || None).not_for_pano(true, quiet), "an error leaves the guess");
        let slow = Gate::start(false, || {
            std::thread::sleep(super::DEADLINE + std::time::Duration::from_secs(1));
            Some(Intent::Ignore)
        });
        let at = std::time::Instant::now();
        assert!(!slow.not_for_pano(true, quiet), "not back by the deadline: the guess stands");
        assert!(at.elapsed() < super::DEADLINE + std::time::Duration::from_millis(500), "waited {:?}", at.elapsed());
    }

    use super::{collapse_repeats, is_stop_phrase, obvious_command};

    /// The router sees what Pano just said, and is told a follow-up is about it.
    #[test]
    fn a_follow_up_is_routed_with_what_pano_said() {
        let recent = vec![
            "Tell me about yourself.".to_string(),
            format!("{}I'm Pano. I can open apps and play games.", crate::conversation::PANO),
        ];
        let p = super::prompt(&recent, &[], "What type of games.", None, None);
        assert!(p.contains("- (Pano replied) I'm Pano. I can open apps and play games.\n"), "{p}");
        assert!(p.ends_with("<new_utterance>What type of games.</new_utterance>"));
    }

    /// The owner (Dec 21): the router judges whether the conversation carries on, in the call it
    /// already makes, and one utterance can mix talk and actions.
    #[test]
    fn judges_the_topic_in_the_same_call() {
        let r = super::parse_routed(r#"{"intent": "question", "topic": "new", "request": "How many ounces in a pound?"}"#, "ounces?");
        assert!(r.new_topic && matches!(r.intent, super::Intent::Question(_)));
        let r = super::parse_routed(r#"{"intent": "question", "topic": "same", "request": "What about tomorrow?"}"#, "and tomorrow?");
        assert!(!r.new_topic);
        // A model that leaves it out carries the topic on.
        assert!(!super::parse_routed(r#"{"intent": "command", "request": "Open Spotify"}"#, "open Spotify").new_topic);
        assert!(super::gate_system().contains("\"topic\": \"same\" | \"new\""));
        // The earlier topic's lines reach the router with the change marked.
        let recent = vec!["What's 15% of 80?".to_string(), crate::conversation::NEW_TOPIC.to_string(), "Open Spotify".to_string()];
        assert!(super::prompt(&recent, &[], "what's playing?", None, None).contains("- (new topic)\n- Open Spotify\n"));
    }

    /// The owner (Dec 22): with a capable AI the router only decides whether it's for Pano and
    /// the cheap, certain things; talk and questions go to the main model, which has every tool.
    #[test]
    fn the_gate_passes_talk_on() {
        let gate = super::gate_system();
        assert!(!gate.contains("CONTROL_LIST") && gate.contains("\"go to sleep\""));
        assert!(!gate.contains("\"chat\"") && !gate.contains("\"question\""), "the gate never answers");
        // Said while a task runs and not changing it: answered beside the task.
        let reply = r#"{"intent": "command", "effort": "quick", "topic": "same", "request": "How's it going?", "aside": true, "web": false, "about_pano": true}"#;
        let r = super::aside_while_busy(super::parse_routed(reply, "how's it going"), reply, true);
        assert!(matches!(&r.intent, super::Intent::Question(q) if q.about_pano && !q.web));
        let r = super::aside_while_busy(super::parse_routed(reply, "how's it going"), reply, false);
        assert!(matches!(r.intent, super::Intent::Command(..)), "nothing running: the main model answers");
    }

    #[test]
    fn collapses_repeated_phrases() {
        assert_eq!(collapse_repeats("Open Chrome. Open Chrome. Open Chrome. Open Chrome."), "Open Chrome.");
        assert_eq!(
            collapse_repeats("Make him prettier. Make him prettier. Make him prettier. Make him prett"),
            "Make him prettier."
        );
        assert_eq!(collapse_repeats("given the given the given the given the"), "given the");
        assert_eq!(collapse_repeats("Open Chrome, open Chrome"), "Open Chrome, open Chrome");
        assert_eq!(collapse_repeats("that is very very good"), "that is very very good");
        assert_eq!(collapse_repeats("Scroll down. Scroll down."), "Scroll down.");
        assert_eq!(collapse_repeats("Open Spotify and play my liked songs"), "Open Spotify and play my liked songs");
        assert_eq!(collapse_repeats("Type hello hello hello world"), "Type hello world");
    }

    #[test]
    fn follow_ups_repeat_the_last_task() {
        for t in ["Little more. Little more.", "More.", "Again", "Keep going", "a bit further please", "Do it again"] {
            assert!(super::is_follow_up(t), "{t}");
        }
        for t in ["No more.", "I want more coffee", "Little Mark."] {
            assert!(!super::is_follow_up(t), "{t}");
        }
    }

    /// A plain command in English is the router on this computer's call (plan AE): exactly what
    /// `local_router::sure_command` says, with no list of verbs beside it.
    #[test]
    fn plain_commands_are_the_router_on_this_computers_call() {
        if !crate::lang::is_english() {
            return;
        }
        for t in ["Set a timer for 15 minutes.", "Sorry."] {
            let t = t.trim_end_matches('.');
            assert_eq!(obvious_command(t).is_some(), crate::local_router::sure_command(t, &[], &[], false, false).is_some(), "{t}");
        }
    }

    /// Pano's own controls: the router's phrase comes back as it is, ready to hand to the phrases
    /// on this computer, and every phrase in the list is one they match.
    #[test]
    fn controls_come_back_as_phrases() {
        use super::{gate_system, parse, Intent, CONTROLS};
        match parse(r#"{"intent": "pano", "request": "Turn off spoken replies."}"#, "could you quit talking out loud") {
            Intent::Pano(p) => assert_eq!(p, "turn off spoken replies"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(parse(r#"{"intent": "pano", "request": ""}"#, "x"), Intent::Command(..)));
        let prompt = gate_system();
        assert!(!prompt.contains("CONTROL_LIST"));
        for c in CONTROLS {
            assert!(prompt.contains(&format!("\"{c}\"")), "{c}");
            let filled = c
                .replace("VOICE", "Fenrir")
                .replace("PLAN", "Pro")
                .replace("PLACE", "bottom right")
                .replace("GAME", "Minecraft")
                .replace("PROGRAM", "Excel")
                .replace("LANGUAGE", "Spanish")
                .replace("NAME", "Max")
                .replace("DURATION", "5 minutes");
            assert!(crate::about::handled_here(&filled), "{filled} isn't handled on this computer");
        }
        // Described voices too.
        assert!(crate::voices::asks_switch("switch to the voice British man").is_some_and(|v| v.id == "bm_fable"));
    }

    /// While a timer rings, the router's request says what rang and for how long, and its answer
    /// for a reply to the ring comes back as the ring's control phrase, carried out on this
    /// computer (engine/local.rs `ring`). The owner's words to a ringing timer (Dec 26, 2026) are
    /// in the spec's cases with what rang.
    #[test]
    fn the_ring_reaches_the_router() {
        use super::{parse, prompt_with, Intent, RING_CASES};
        let ring = "a timer for 15 minutes, ringing for 11 s";
        let user = prompt_with(&[], &[], "Okay.", None, None, &[], Some(ring));
        assert!(user.contains(&format!("<ringing>{ring}</ringing>\n<new_utterance>Okay.</new_utterance>")), "{user}");
        assert!(!prompt_with(&[], &[], "Okay.", None, None, &[], None).contains("<ringing>"));
        assert!(super::gate_system().contains("<ringing>"));
        match parse(r#"{"intent": "pano", "request": "Stop the ring."}"#, "Okay.") {
            Intent::Pano(p) => assert_eq!(crate::clock::ring_control(&p), Some(crate::clock::RingControl::Stop)),
            other => panic!("{other:?}"),
        }
        match parse(r#"{"intent": "pano", "request": "snooze the ring for 10 minutes"}"#, "ten more minutes") {
            Intent::Pano(p) => assert_eq!(crate::clock::ring_control(&p), Some(crate::clock::RingControl::Snooze(Some(std::time::Duration::from_secs(600))))),
            other => panic!("{other:?}"),
        }
        // A call or speech to someone else, let go by the router, leaves it ringing: nothing
        // here takes it as a reply.
        assert!(matches!(parse(r#"{"intent": "ignore"}"#, "hey Sam, thanks for coming"), Intent::Ignore));
        assert_eq!(crate::clock::ring_control("hey Sam, thanks for coming"), None);
        let said: Vec<&str> = RING_CASES.iter().map(|c| c.1).collect();
        assert_eq!(said, ["Okay.", "App timer.", "Stop the timer."]);
    }

    #[test]
    fn questions_carry_their_flags() {
        use super::{parse, Intent};
        let q = |reply: &str, said: &str| match parse(reply, said) {
            Intent::Question(q) => Some(q),
            _ => None,
        };
        let got = q(r#"{"intent": "question", "request": "What is Hugging Face?", "web": false, "about_pano": false}"#, "what is hugging fish").unwrap();
        assert_eq!((got.text.as_str(), got.web, got.about_pano), ("What is Hugging Face?", false, false));
        let got = q(r#"{"intent": "question", "request": "", "web": true}"#, " what's the news ").unwrap();
        assert_eq!((got.text.as_str(), got.web, got.about_pano), ("what's the news", true, false));
        let got = q(r#"{"intent": "question", "request": "What version is Pano?", "web": "false", "about_pano": "true"}"#, "x").unwrap();
        assert!(!got.web && got.about_pano);
    }

    #[test]
    fn emergency_words() {
        for t in [
            "Stop!", "stop stop stop", "Wait.", "No, no, no!", "Cancel that.", "Freeze", "Never mind.", "Stop, please.",
            "Oops.", "Whoops!", "Actually.", "Wait, actually.", "No, actually.", "Oh wait.", "Oh no.", "Hang on.", "Not that.",
        ] {
            assert!(is_stop_phrase(t), "{t}");
        }
        for t in [
            "No.", "Oh.", "Stop the music in Spotify and open my email", "Wait for the page to load", "Please open Chrome",
            "Actually, open Firefox instead.", "Oops, I meant the second tab.",
        ] {
            assert!(!is_stop_phrase(t), "{t}");
        }
    }
}

#[cfg(test)]
mod bar_command_tests {
    use super::bar_command;
    use crate::ui_state::{BarCommand, Col};

    #[test]
    fn clear_and_move_the_bar() {
        let spot = |top, col| Some(BarCommand::Spot { top, col });
        for (t, want) in [
            ("Pano, clear.", Some(BarCommand::Clear)),
            ("Clear that message", Some(BarCommand::Clear)),
            ("Hide the messages please", Some(BarCommand::Clear)),
            ("Pano, move left.", spot(true, Col::Left)),
            ("Pano, move to the bottom right", spot(false, Col::Right)),
            ("Pano, go back to the middle", spot(true, Col::Middle)),
            ("Pano, move back", spot(true, Col::Middle)),
            ("Panoram move down", spot(false, Col::Middle)),
            ("Pano, move to the left a little", Some(BarCommand::Nudge { dx: -1, dy: 0 })),
            ("Pano move up a bit", Some(BarCommand::Nudge { dx: 0, dy: -1 })),
            ("Pano, you're in the way.", Some(BarCommand::OutOfTheWay)),
            ("Move the message to the top left", spot(true, Col::Left)),
            ("Pano, move to the center of the screen", Some(BarCommand::Center)),
            ("Pano, move to the middle", Some(BarCommand::Center)),
            ("Pano, move to the top middle", spot(true, Col::Middle)),
        ] {
            assert_eq!(bar_command(t, false), want, "{t}");
        }
    }

    /// The owner's log: "Can you move here out of the way of the VS code thing?" went to the AI,
    /// which clicked the title bars and closed two programs. A move with no clear spot is the bar's.
    #[test]
    fn moves_with_no_clear_spot_go_out_of_the_way() {
        for t in [
            "Can you move here out of the way of the VS code thing?",
            "pano move to the place",
            "Pano, move over here",
            "Pano, move somewhere else",
            "Pano, get out of the way of my email",
            "Pano, scoot over a bit out of the way",
        ] {
            assert_eq!(bar_command(t, true), Some(BarCommand::OutOfTheWay), "{t}");
        }
        assert_eq!(bar_command("pano move to the place", false), Some(BarCommand::OutOfTheWay));
        for t in ["Move the window out of the way", "Move this file somewhere else", "Move it over here", "Move the chair out of the way of the door"] {
            assert_eq!(bar_command(t, true), None, "{t}");
        }
    }

    #[test]
    fn questions_about_what_pano_did() {
        for t in ["Why did you close my Chrome?", "What did you just do?", "Did you close VS Code?", "Where did my Chrome go?", "Why is my browser gone?", "You closed my window!", "Why’d you minimize that?", "What just happened?"] {
            assert!(super::asks_what_pano_did(t), "{t}");
        }
        for t in ["Close Chrome", "What did the email say?", "Open Chrome", "Why did the build fail?", "Undo that"] {
            assert!(!super::asks_what_pano_did(t), "{t}");
        }
    }

    #[test]
    fn leaves_other_things_alone() {
        // Not naming Pano or its message, and Pano hasn't just spoken: these are for the screen.
        for t in ["Clear", "Move left", "Clear the search box", "Move the window left"] {
            assert_eq!(bar_command(t, false), None, "{t}");
        }
        // Right after Pano spoke, short commands are for the bar...
        assert_eq!(bar_command("Clear", true), Some(BarCommand::Clear));
        assert_eq!(bar_command("Move left", true), Some(BarCommand::Spot { top: true, col: Col::Left }));
        // ...but not ones about something else.
        for t in ["Clear the search box", "Move the window left", "Move this file to the desktop", "Move left and right", "Open Chrome"] {
            assert_eq!(bar_command(t, true), None, "{t}");
        }
    }
}

#[cfg(test)]
mod voice_toggle_tests {
    use super::{is_stop_phrase, voice_toggle};

    #[test]
    fn voice_replies_by_voice() {
        for t in ["Turn on voice replies.", "Panoram, talk to me", "Voice on!", "Please enable voice."] {
            assert_eq!(voice_toggle(t), Some(true), "{t}");
        }
        for t in ["Be quiet.", "Stop talking!", "Turn off voice replies", "Don’t talk.", "Mute yourself"] {
            assert_eq!(voice_toggle(t), Some(false), "{t}");
        }
        for t in ["Turn off voice chat in Discord", "Open Spotify", "Stop", "Talk to me about this email"] {
            assert_eq!(voice_toggle(t), None, "{t}");
        }
        // "Stop" alone still stops a task; "stop talking" only silences Panoram (checked first).
        assert!(is_stop_phrase("Stop"));
    }
}

#[cfg(test)]
mod turn_off_tests {
    use super::{is_turn_off, is_turn_off_in_setup};

    /// The owner's log: "Can you close yourself?" went to the router and was taken as "you're in
    /// the way". Closing, quitting or shutting Pano down turns it off, here, before the router.
    #[test]
    fn closing_pano_turns_it_off() {
        for t in ["Can you close yourself?", "Close yourself.", "Pano, quit.", "Panoram, exit", "Turn yourself off", "Shut down.", "Pano close", "Quit yourself"] {
            assert!(is_turn_off(t), "{t}");
        }
        for t in ["Quit", "Close", "Exit", "Close this tab", "Quit Chrome", "Close the window"] {
            assert!(!is_turn_off(t), "{t}");
        }
        assert_eq!(super::bar_command("Can you close yourself?", true), None);
    }

    #[test]
    fn close_alone_turns_off_during_setup() {
        for s in ["Close.", "close", "Quit", "Exit.", "Turn off"] {
            assert!(is_turn_off_in_setup(s), "{s}");
        }
        for s in ["Claude", "Close the tab", "Use Claude", "Sign in"] {
            assert!(!is_turn_off_in_setup(s), "{s}");
        }
        assert!(!is_turn_off("Close."), "alone, outside setup, it may be about the app in front");
    }

    #[test]
    fn turn_off_by_voice() {
        for t in ["Okay, disable the program.", "Disable Panoram", "Panorama, turn yourself off.", "Stop listening", "Go to sleep.", "Turn off."] {
            assert!(is_turn_off(t), "{t}");
        }
        for t in ["Turn off dark mode", "Disable the VPN", "Shut down the computer", "Turn off the lights in the game", "Stop"] {
            assert!(!is_turn_off(t), "{t}");
        }
    }
}

#[cfg(test)]
mod question_set_tests {
    use super::{classify, Intent};

    /// The router over the question set (tests/questions.json) on Projord's AI, signed in. Fails below 90% right labels, or if a question that needs the web becomes a task on the
    /// screen (news must be told, never looked up in a browser).
    /// `cargo test --profile quick question_set_router -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn question_set_router() {
        let cases = crate::ask::question_set::load();
        let services = crate::ask::question_set::services();
        assert!(!services.is_empty(), "not signed in to a Projord account");
        for s in &services {
            let (mut right, mut web_right, mut web_total, mut pano_right, mut pano_total) = (0, 0, 0, 0, 0);
            let mut to_screen = Vec::new();
            let mut times = Vec::new();
            for c in &cases {
                let t = std::time::Instant::now();
                let got = classify(s, &[], &[], &c.say, c.busy.as_deref(), None);
                times.push(t.elapsed().as_millis());
                let (label, flags) = match &got {
                    Ok(Intent::Command(..)) => ("command", None),
                    Ok(Intent::Question(q)) => ("question", Some((q.web, q.about_pano))),
                    Ok(Intent::Chat(_)) => ("chat", None),
                    Ok(Intent::Ignore) => ("ignore", None),
                    Ok(Intent::Stop) => ("stop", None),
                    Ok(Intent::Training(_)) => ("training", None),
                    Ok(Intent::Name(..)) => ("name", None),
                    Ok(Intent::Pano(_)) => ("pano", None),
                    Err(_) => ("error", None),
                };
                let ok = label == c.want;
                right += ok as usize;
                if c.want == "question" {
                    web_total += 1;
                    pano_total += 1;
                    if let Some((web, pano)) = flags {
                        web_right += (web == c.web) as usize;
                        pano_right += (pano == c.about_pano) as usize;
                    }
                    if c.web && label == "command" {
                        to_screen.push(c.say.clone());
                    }
                }
                if !ok || flags.is_some_and(|(w, p)| w != c.web || p != c.about_pano) {
                    println!("{}: \"{}\" want {} (web {}, about Pano {}), got {label} {flags:?}", s.model, c.say, c.want, c.web, c.about_pano);
                    if let Err(e) = &got {
                        println!("  {e:#}");
                    }
                }
            }
            times.sort();
            let med = times.get(times.len() / 2).copied().unwrap_or(0);
            println!(
                "{}: right {right}/{}, web flag {web_right}/{web_total}, about-Pano flag {pano_right}/{pano_total}, median {med} ms",
                s.model,
                cases.len()
            );
            assert!(to_screen.is_empty(), "{} sent these to the screen: {to_screen:?}", s.model);
            assert!(right * 10 >= cases.len() * 9, "{}: {right}/{} right", s.model, cases.len());
        }
    }
}
