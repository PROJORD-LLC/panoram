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

const SYSTEM: &str = r#"You are the intent router for a hands-free voice assistant that operates the user's computer.
A microphone is always on, so you hear everything near the computer: the user talking to the assistant, but also phone calls, conversations with other people, videos, music and thinking out loud. You can't see the screen yourself, but Pano can: it looks at the screen whenever it does a task.
The assistant is called Pano (speech recognition may write it as "Piano", "Pono", "Panno" or "Panorama").

For the NEW utterance, decide:
- "command": the user is asking the assistant to do something on the computer, or asking a question about what is on the screen ("open Spotify", "scroll down", "what does this error say", "reply yes to that"). Asking whether Pano can see the screen, or what's on it ("can you see my screen?", "what am I looking at?"), is "command" too: Pano takes a look and says what it sees. So is asking what Pano thinks of something on the screen ("is this a good drawing?", "does this email sound okay?"); speech recognition sometimes writes such a question as a statement ("this is a good drawing"), and when it's said to Pano it's the same question. Asking to see or use a page is "command" too ("open the BBC", "show me that article", "pull up the source"). Also use it for a correction or follow-up to the current or most recent task ("no, the other tab", "yes, send it", "do that again", "a little more", "more", "keep going"). A short follow-up right after a task is almost always for the assistant: rewrite it as the full instruction, e.g. "scroll down a little more". Questions about the user's own Projord account ("what's my email on Projord?", "which Projord apps do I use?") are "command" too: the assistant can look them up. So are requests that use a service connected to the assistant (<connected_services>: "how much did we make today?" with Stripe, "what's on my task list?" with Todoist), and asking to connect or disconnect a service ("hook my Notion up to you", "I don't want Stripe connected anymore"), or to buy a Projord plan.
- "stop": the user wants the assistant to stop or cancel what it is doing right now.
- "training": the user is talking about helping train Pano, which means letting Pano learn from recordings of how they use their apps and games so it gets better at them. Use it when they want to start ("you can learn from me now", "I changed my mind, go ahead and train"), stop ("stop learning from me", "I don't want to help train you anymore") or ask whether it's on. Put "start", "stop" or "status" in "request". Pausing recording for a moment is not this: that's "command".
- "name": the user wants Pano to call them something else, or to change their first name, last name or both ("could you start calling me Sam?", "I got married, my last name's Lee now", "my name is Sam Lee"). Put which part and the name in "request", as "first: Sam", "last: Lee" or "full: Sam Lee". Just saying who they are in passing ("I'm Sam, hi") is "chat", not this.
- "question": the user wants to be told something in words that doesn't need the screen: a fact, a definition, a sum or conversion ("what's 15% of 80"), the time somewhere, the weather, news, sports scores, prices, or something about Pano itself (its version, what it costs, what it records, which computers it runs on, which AI it uses). Asking to be told the news, or to "look up" or "find out" a fact, is "question", answered in words, never a task in the browser. Only when it's clearly asked of the assistant: it names Pano, comes right after a task or a reply from Pano, or is plainly a request to be told ("tell me", "what's the weather"). A question put to someone else in the room, a rhetorical one, or one from a video is "ignore". Questions about what's on the screen, or about the user's own Projord account, stay "command".
- "chat": the user is talking to the assistant itself, not asking for anything on the computer: greeting it or saying its name ("hi Pano"), introducing themselves ("I'm Sam"), checking it can hear them ("testing", "can you hear me?"), thanking it, asking in general what it can do ("what can you do?"), or just talking with it: casual greetings and banter ("yo yo yo", "what's up?", "how's it going?"), reacting to what Pano just did or said ("what the hell?", "why do you sound like that?", "ha, nice"), or carrying on a conversation Pano is part of. When someone seems to be talking to Pano rather than asking for something, Pano talks back, like a friend would. People can ask for anything in their own words, so the reply says what's possible and never tells them exact words to say. Only when it's clearly meant for the assistant: a greeting or thanks said to someone else is "ignore". Never use "chat" for anything that asks for something on the computer, even said casually.
- "pano": the user wants one of Pano's own controls, which Panoram handles itself rather than on the screen, in whatever words they use: Pano's spoken replies, voice and language, its settings, the AI service and models it uses, signing in to Projord, the chat so far, Projord usage, plans and what a session has cost, sending Pano's log, deleting their data, Pano's lessons, their name, renaming Pano itself or giving it back its name, recording a game, pausing the Training Program's recording, what's playing in a music or video app (pausing, resuming, skipping, going back or forward, saying what it is, closing the player), closing the checkout in Pano's bar, clearing or moving Pano's message or Pano itself ("move out of the way", "go over there"; closing or quitting Pano itself is turning Panoram off, never moving it), what Pano just did on the screen ("why did you close my Chrome?"), putting Pano to sleep until its name is said, learning the user's voice so Pano answers only them (or forgetting it), or turning Panoram off ("could you quit talking out loud", "I'd like a British voice", "what have I used up today?", "pull up what we talked about", "go away for now"). Put in "request" the phrase from this list that does it, filling in any word in capitals: CONTROL_LIST. VOICE is VOICE_LIST, or a description such as "British man"; SERVICE is Anthropic, OpenAI, Gemini, OpenRouter or "the model on this computer"; PLAN is Free, Plus, Pro, Max or Enterprise; PLACE is a corner, a side or the center, such as "bottom right"; LANGUAGE is LANGUAGE_LIST; NAME is the name they want to call Pano. Asking about another app's voice, settings or chat ("turn off voice chat in Discord", "open Chrome's settings") is "command". Joining, leaving or asking how training is going is "training"; the user being called something else is "name".
- "ignore": anything not directed at the assistant (talking to someone else, a video, a call, thinking aloud), or a sound too fragmentary to be words ("uh", "hm"). Casual words said to Pano, even with no request in them, are "chat", not this.

When you rewrite a command, add only the context needed to understand it on its own: which app, window or document, and what "it", "that" or "again" refer to. Keep the user's own words for what to make or change. Don't add details, designs, methods or interpretations they didn't say, even ones suggested by the assistant's last reply: "clean it up a little" after a drawing becomes "clean up the drawing in Illustrator a little", not a list of specific changes.

The assistant can also fill a spreadsheet from a data file, undo its last fill, save a fill as a named job and run a saved job. "Undo that", "save that as the weekly orders job" and "run the weekly job" are requests to the assistant itself: keep the user's words ("Undo the last thing you did", "Save that as the weekly orders job"); a question about why Pano did something isn't an undo and don't turn them into steps in an app, such as Ctrl+Z or Save As.

<recent_transcript> is the conversation so far, oldest first: lines starting "(Pano replied)" are what Pano just said back. A short follow-up ("what type?", "why?", "which one?", "and the other one?", "tell me more") is about what was just said, most often Pano's last reply. When it asks to be told more about something Pano said in words, it's a "question", not a "command": right after Pano said it plays games, "what type of games?" asks which games Pano can play (about Pano), not about a game the user is playing. A follow-up to a task stays a "command". A "(new topic)" line marks where an earlier request started a new topic.

Also judge the topic. "same": the new utterance carries on the conversation since the last "(new topic)" line: it refers back to it ("that one", "do the same for the other window", "and what about tomorrow?"), answers Pano, or stays on the same subject, task, app or document. "new": it starts something unrelated to that, so what came before doesn't help with it. Going back to a subject from before a "(new topic)" line is "new" too. With no recent transcript, it's "new".

One utterance can mix talk and actions ("open Spotify and tell me what's playing", "what's the weather, and open my calendar"). When any part needs the computer, it's one "command" with the whole request, in the order said: the assistant does the steps and answers the questions in its reply.

Speech is cut into utterances at pauses, so one request can arrive in pieces. <unfinished_earlier> lists recent pieces you ignored because they were incomplete on their own (oldest first). If the new utterance continues or completes them ("open Spotify and" then "play my liked songs"), join them and judge the whole thing as one request. If the new utterance is unrelated, ignore those pieces. If the new utterance says the same thing again as one of those pieces (word for word or nearly), the user is repeating it because Pano didn't answer: it was meant for the assistant, so judge it as said to Pano.

When the assistant is busy, a new "command" replaces what it is doing. So while busy, use "ignore" for an utterance that only names a step the busy task already includes (busy with "scroll YouTube Shorts" and the utterance is "open Chrome"), and for anything that sounds like it comes from the computer's own speakers (a video, an ad, a game) rather than from the user. Use "command" when the user clearly asks for something different, or corrects the task.

When unsure, lean towards "ignore" unless the utterance (joined with any pieces it continues) is clearly an instruction to a computer or a question for the assistant.
The transcript comes from speech recognition and may contain mistakes. Infer the intended words.

For a command, also judge its effort. "quick": one or two direct steps on what is likely already on screen, or opening something by name ("open Spotify", "scroll down", "click Reply", "pause the video", "close this tab", "type hello"). "complex": several steps, writing or making something, finding something on a website to look at or use, filling forms, anything in an unfamiliar or specialised app, anything that needs judgement, playing a game, or a correction of a task that went wrong. When unsure, use "complex".

Reply with only a JSON object, no other text:
{"intent": "command" | "stop" | "training" | "name" | "question" | "chat" | "pano" | "ignore", "effort": "quick" | "complex" (for command; otherwise empty), "topic": "same" | "new" (empty for ignore), "request": "<for command: the request rewritten as one clear, self-contained instruction that folds in any needed context from the recent transcript; for pano: the phrase from the list; for question: the question on its own, complete enough to understand without the transcript (a follow-up spelled out: \"what type of games?\" after Pano said it plays games is \"What types of games can you play?\"), with speech recognition mistakes fixed (\"hugging fish\" is \"Hugging Face\"); otherwise empty>", "web": <for question: true if answering needs live or recent facts (news, weather, scores, prices, anything that may have changed lately); otherwise false>, "about_pano": <for question: true if it asks about Pano or Panoram itself; otherwise false>, "reply": "<for chat: what Pano says back, as Pano, in one or two short, warm sentences that follow on from the recent transcript like the next line of one conversation: no new greeting mid-conversation, and nothing Pano just said said again; otherwise empty. Pano works the computer by voice: it sees the screen, opens apps, clicks, types, scrolls, fills spreadsheets and plays games; never say it can't see the screen. For \"testing\", say you can hear them. >"}"#;

/// The router's instructions when a capable AI answers (every service but the small model on this
/// computer): it only decides what's cheap and certain here, whether an utterance is for Pano, a
/// stop, a training or name change or one of Pano's own controls. Everything else said to Pano
/// goes to the main model with the conversation and every tool, which decides whether to answer
/// in words, look something up or act on the computer (CLAUDE.md "One model decides"). Specific
/// sentences belong in the router's test cases, not here.
const GATE: &str = r#"You are the first ear of a hands-free voice assistant called Pano that operates the user's computer.
A microphone is always on, so you hear everything near the computer: the user talking to Pano, but also phone calls, conversations with other people, videos, music and thinking out loud. Your only job is to decide whether the new utterance is meant for Pano, and pass it on. You don't answer it: Pano does, and Pano sees the screen, hears the whole conversation and has all its tools.
The assistant is called Pano (speech recognition may write it as "Piano", "Pono", "Panno" or "Panorama").

- "command": anything said to Pano that none of the other kinds below covers: a task on the computer, a question, a follow-up, an opinion asked for, or just talking with Pano. Pano decides what to do with it.
- "stop": the user wants Pano to stop or cancel what it is doing right now.
- "training": the user is talking about helping train Pano, which means letting Pano learn from recordings of how they use their apps and games. Use it when they want to start, stop or ask whether it's on. Put "start", "stop" or "status" in "request". Pausing recording for a moment is not this: that's "pano".
- "name": the user wants Pano to call them something else, or to change their first name, last name or both. Put which part and the name in "request", as "first: Sam", "last: Lee" or "full: Sam Lee". Just saying who they are in passing is "command".
- "pano": the user wants one of Pano's own controls, which Panoram handles itself, in whatever words they use. Put in "request" the phrase from this list that does it, filling in any word in capitals: CONTROL_LIST. VOICE is VOICE_LIST, or a description such as "British man"; SERVICE is Anthropic, OpenAI, Gemini, OpenRouter or "the model on this computer"; PLAN is Free, Plus, Pro, Max or Enterprise; PLACE is a corner, a side or the center, such as "bottom right"; LANGUAGE is LANGUAGE_LIST; NAME is the name they want to call Pano. Use it only when one phrase does exactly what they ask; anything more, or about another app, is "command".
- "ignore": anything not meant for Pano (talking to someone else, a video, a call, thinking aloud), or a sound too fragmentary to be words ("uh", "hm").

Whether it's meant for Pano: it is when it names Pano, comes soon after Pano spoke or acted, carries on a conversation Pano is part of, or is plainly said to an assistant. Speech recognition sometimes writes a question as a statement; said to Pano, it's the same question. The transcript comes from speech recognition and may contain mistakes: infer the intended words. When unsure, lean towards "ignore".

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
    "pano you're in the way", "pano move to the PLACE", "what are my settings", "advanced settings", "turn off taking over",
    "turn on taking over", "turn off share usage data", "turn on share usage data", "start with my computer",
    "don't start with my computer", "connect another ai service", "connect SERVICE", "use SERVICE", "what models are there",
    "use MODEL", "use MODEL for understanding", "use the usual models", "sign in to projord", "show the chat",
    "how much usage do i have left", "what plans are there", "how much is PLAN", "credit packs", "show me the plans",
    "how much have i spent", "send my log", "delete my data", "show my lessons", "what's my name", "forget my name",
    "pause recording", "resume recording", "record me playing GAME", "stop recording", "don't record PROGRAM",
    "record PROGRAM again", "delete the last recording", "pause the music", "resume the music", "next song",
    "previous song", "what's playing", "go back ten seconds", "skip ahead thirty seconds", "close the player",
    "close the checkout", "what did you just do", "only answer my voice", "forget my voice", "is voice print on", "speak LANGUAGE",
    "can i rename you", "change your name to NAME", "go back to pano", "skip ads for me", "stop skipping ads",
];

/// Whether the router only gates ([`GATE`]): every AI but the small model on this computer, which
/// needs the fuller instructions and answers talk and questions itself.
pub(crate) fn gates(s: &RunSettings) -> bool {
    s.projord || s.provider != crate::config::Provider::Local
}

/// The router's instructions for these settings, with [`CONTROLS`] in them.
pub(crate) fn system_for(s: &RunSettings) -> String {
    fill(if gates(s) { GATE } else { SYSTEM })
}

/// The fuller instructions, as the small model on this computer gets them.
pub(crate) fn system() -> String {
    fill(SYSTEM)
}

/// The gate's instructions, as every AI but the small model on this computer gets them
/// (`--dump-router` and `--dump-router-spec`, for training Projord Gate on exactly this).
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
    let system = format!("{}{}{}", system_for(s), crate::profile::ai_hint(), crate::lang::router_line());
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
    prompt_with(recent, unfinished, utterance, running_task, last_task, &services)
}

/// [`prompt`] with the connected services given (`--dump-router` builds training requests with it).
pub(crate) fn prompt_with(
    recent: &[String],
    unfinished: &[String],
    utterance: &str,
    running_task: Option<&str>,
    last_task: Option<&(String, String)>,
    services: &[String],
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
/// `--dump-router-spec` writes them out for Projord Gate's tests (projord-ai repo, projord-ai/training/gate).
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
    (&[], &[], "testing, testing, can you hear me?", None, "chat"),
    (&[], &[], "thanks Pano, that's perfect", None, "chat"),
    // Checking Pano is still there, often heard without its question mark (Dec 22, 2026).
    (&[], &[], "Still here?", None, "chat"),
    (&[], &[], "Still here.", None, "chat"),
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
    (&[], &[], "open Chrome", Some("scroll YouTube Shorts in Chrome"), "ignore"),
    (&[], &[], "no, the other tab", Some("open the invoice tab"), "command"),
    (&[], &[], "hey Sam, thanks for coming", None, "ignore"),
    (&[], &[], "run the weekly orders job", None, "command"),
    // Reactive Metronome, one of Projord's own connectors (Dec 23, 2026).
    (&[], &[], "start a metronome at 90", None, "command"),
    (&[], &[], "give me a click at 120 in three four", None, "command"),
    (&[], &[], "slow the metronome down a bit", None, "command"),
    (&[], &[], "actually I don't want you learning from my games anymore", None, "training"),
    (&[], &[], "what's the email on my Projord account", None, "command"),
    (&[], &[], "I just got married, so my last name is Lee now", None, "name"),
    (&[], &[], "Pano, what's the capital of Australia?", None, "question"),
    (&[], &[], "tell me the most recent news", None, "question"),
    (&[], &[], "hey Pano, what's 15% of 80", None, "question"),
    (&[], &[], "Pano, what version are you?", None, "question"),
    (&[], &[], "hey Sam, what time does your flight land?", None, "ignore"),
    (&[], &[], "could you quit talking out loud", None, "pano"),
    (&[], &[], "you can rest for now, I'll call you when I need you", None, "pano"),
    (&[], &[], "I'd like a British voice, a guy", None, "pano"),
    (&[], &[], "how much have I used up on Projord today?", None, "pano"),
    (&[], &[], "pull up what we were talking about", None, "pano"),
    (&[], &[], "I don't want you sharing my usage stuff anymore", None, "pano"),
    (&[], &[], "something broke, send your logs over to Projord", None, "pano"),
    (&[], &[], "make yourself sound like a robot", None, "pano"),
    (&[], &[], "Pano, scoot over to the left corner", None, "pano"),
    (&[], &[], "what kind of plans do you guys have", None, "pano"),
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
    // Praise for Pano (Dec 23, 2026): the orb smiles on this computer (router::praise), and it
    // still goes on as talk to Pano; said to someone else, it's not for Pano.
    (&["play Video Killed the Radio Star", "(Pano replied) Playing Video Killed the Radio Star."], &[], "dude that's so cool", None, "chat"),
    (&[], &[], "nice job Pano", None, "chat"),
    (&["(Pano replied) Done, I added the 16 rows."], &[], "you're amazing", None, "chat"),
    (&[], &[], "you're amazing Sam, thanks for dinner", None, "ignore"),
    (&["(Pano replied) Spotify's open."], &[], "cool, now open Excel", None, "quick"),
];

/// `--router-check [rounds] [Anthropic|OpenAI|Gemini]`: sends a fixed set of sentences to every AI service with a saved
/// key, with and without thinking (PANORAM_ROUTER_THINK), alternating so both see the same
/// conditions. Prints right answers, agreement, times and token counts; never the keys.
pub fn check(rounds: usize, only: &str) -> Result<String> {
    use crate::config::{Config, Provider};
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
    // With the gate (every AI but the small one on this computer), talk and questions are
    // commands for the main model.
    fn right(got: &str, want: &str, gating: bool) -> bool {
        let command = want == "command" || (gating && (want == "chat" || want == "question"));
        got == want || (command && (got == "quick" || got == "complex"))
    }
    fn tokens(u: &serde_json::Value) -> (u64, u64) {
        let n = |v: &serde_json::Value| v.as_u64().unwrap_or(0);
        // (all output tokens, thinking tokens), across the three services' names.
        let out = n(&u["output_tokens"]) + n(&u["candidatesTokenCount"]) + n(&u["thoughtsTokenCount"]);
        let think = n(&u["output_tokens_details"]["reasoning_tokens"]) + n(&u["thoughtsTokenCount"]);
        (out, think)
    }
    let cfg = Config::load();
    let mut out = String::new();
    for p in [Provider::Anthropic, Provider::OpenAI, Provider::Gemini, Provider::Local, Provider::Projord] {
        let mut c = cfg.clone();
        c.provider = p;
        let s = if p == Provider::Projord { cfg.run_settings() } else { c.run_settings() };
        if !only.is_empty() && !format!("{p:?}").eq_ignore_ascii_case(only) {
            continue;
        }
        // Projord's AI, as a signed-in copy with no AI of its own uses it.
        if p == Provider::Projord && !cfg.uses_projord() {
            continue;
        }
        // Only when this copy's agreement to the terms is confirmed, as the app checks at start.
        if p == Provider::Projord {
            crate::agreement::set_confirmed(cfg.terms_confirmed());
        }
        // The model on this computer (free_split.rs measures the free model as the router) only
        // when asked for by name.
        if p == Provider::Local && (only.is_empty() || s.base_url.is_empty()) {
            continue;
        }
        if s.api_key.is_empty() && !matches!(p, Provider::Local | Provider::Projord) {
            out.push_str(&format!("{p:?}: no key saved, skipped\n\n"));
            continue;
        }
        // [think?] -> (right, times ms, output tokens, thinking tokens, errors)
        let mut stats: [(usize, Vec<f64>, u64, u64, usize); 2] = Default::default();
        let mut same = 0;
        let mut total = 0;
        let mut diffs = String::new();
        for round in 0..rounds {
            for (k, (recent, unf, utt, busy, want)) in CASES.iter().enumerate() {
                let recent: Vec<String> = recent.iter().map(|x| x.to_string()).collect();
                let unf: Vec<String> = unf.iter().map(|x| x.to_string()).collect();
                let user = prompt(&recent, &unf, utt, *busy, None);
                let mut got = ["", ""];
                // Alternate which goes first, so neither always gets a warm connection.
                let order = if (round + k) % 2 == 0 { [0, 1] } else { [1, 0] };
                for m in order {
                    // Thinking is always off on this computer (llm.rs `local_extras`): one ask.
                    if p == Provider::Local && m == 1 {
                        continue;
                    }
                    if m == 1 {
                        std::env::set_var("PANORAM_ROUTER_THINK", "1");
                    } else {
                        std::env::remove_var("PANORAM_ROUTER_THINK");
                    }
                    // Free keys allow few requests a minute (Gemini: 15); PANORAM_ROUTER_GAP_MS
                    // spaces them out.
                    if let Some(g) = std::env::var("PANORAM_ROUTER_GAP_MS").ok().and_then(|v| v.parse().ok()) {
                        std::thread::sleep(std::time::Duration::from_millis(g));
                    }
                    let t = std::time::Instant::now();
                    let r = llm::complete_text_usage(&s, &s.router_model, &system_for(&s), &user);
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    match r {
                        Ok((text, usage)) => {
                            let l = label(&parse(&text, utt));
                            got[m] = l;
                            if !right(l, want, gates(&s)) {
                                diffs.push_str(&format!("  wrong: \"{utt}\" want {want}, got {l}\n"));
                            }
                            let st = &mut stats[m];
                            st.0 += right(l, want, gates(&s)) as usize;
                            st.1.push(ms);
                            let (o, th) = tokens(&usage);
                            st.2 += o;
                            st.3 += th;
                        }
                        Err(e) => {
                            stats[m].4 += 1;
                            got[m] = "error";
                            if stats[m].4 == 1 {
                                diffs.push_str(&format!("  error ({}): {e:#}\n", if m == 1 { "thinking" } else { "no thinking" }));
                            }
                        }
                    }
                }
                std::env::remove_var("PANORAM_ROUTER_THINK");
                if p == Provider::Local {
                    got[1] = got[0];
                }
                total += 1;
                if got[0] == got[1] {
                    same += 1;
                } else {
                    diffs.push_str(&format!(
                        "  \"{utt}\" (want {want}): no thinking {}, thinking {}\n",
                        got[0], got[1]
                    ));
                }
            }
        }
        out.push_str(&format!("{p:?} ({}), {} sentences x {rounds}:\n", s.router_model, CASES.len()));
        for (m, name) in [(0, "no thinking"), (1, "thinking   ")] {
            let st = &mut stats[m];
            st.1.sort_by(|a, b| a.total_cmp(b));
            let n = st.1.len().max(1);
            let med = st.1.get(st.1.len() / 2).copied().unwrap_or(0.0);
            let p90 = st.1.get(st.1.len() * 9 / 10).copied().unwrap_or(0.0);
            out.push_str(&format!(
                "  {name}: right {}/{total}, median {med:.0} ms, slowest-10% {p90:.0} ms, output tokens {:.0} a call (thinking {:.0}), errors {}\n",
                st.0,
                st.2 as f64 / n as f64,
                st.3 as f64 / n as f64,
                st.4
            ));
        }
        out.push_str(&format!("  same answer: {same}/{total}\n{diffs}\n"));
    }
    Ok(out)
}

/// Clear praise or thanks for Pano, the whole utterance and nothing else ("that's so cool",
/// "you're amazing", "nice job Pano", "thanks"): the orb smiles, on this computer, with no AI
/// call. `to_pano` says it was said to Pano (Pano's own reply or question is the last turn, or what it plays is
/// playing); naming someone else, or asking for anything, is never praise. The utterance still
/// goes on to the main model as usual, except while media plays (engine.rs).
pub fn praise(text: &str, to_pano: bool) -> bool {
    let lower = text.to_lowercase().replace(['’', '\''], "'");
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    let names_pano = words.iter().any(|w| PANO_NAMES.contains(w));
    if !(names_pano || to_pano) {
        return false;
    }
    // Lead-ins and names around the praise ("wow", "dude", "Pano").
    let filler = |w: &str| PANO_NAMES.contains(&w) || PRAISE_FILLER.contains(&w);
    let core: Vec<&str> = words.iter().copied().filter(|w| !filler(w)).collect();
    praise_words(&core)
}

const PANO_NAMES: &[&str] = &["pano", "piano", "pono", "panno", "panorama"];
const PRAISE_FILLER: &[&str] = &[
    "wow", "whoa", "woah", "oh", "omg", "my", "god", "gosh", "dude", "man", "bro", "hey", "yo", "ha", "haha", "hahaha",
    "lol", "okay", "ok", "yes", "yeah", "yay", "honestly", "seriously", "just", "and", "all", "right", "alright",
];
const PRAISE_WORDS: &[&str] = &[
    "cool", "amazing", "awesome", "great", "incredible", "impressive", "sick", "slick", "smart", "brilliant", "clever",
    "neat", "nice", "good", "insane", "wild", "dope", "epic", "perfect", "fantastic", "wonderful", "genius", "beautiful",
    "excellent", "superb", "magic", "magical", "legendary", "best", "rad", "fire", "goated", "lovely", "outstanding",
];
const INTENSIFIERS: &[&str] =
    &["so", "really", "pretty", "super", "very", "absolutely", "freaking", "damn", "crazy", "totally", "such", "too", "a", "the", "an", "fucking", "insanely"];

/// The words left once fillers are gone are praise and only praise: "that's (so) cool",
/// "you're (the) best", "nice job", "well done", "you rock", "love it", "thank you (so much)".
fn praise_words(w: &[&str]) -> bool {
    let rest = |from: usize| &w[from.min(w.len())..];
    let adjectives = |ws: &[&str]| {
        let core: Vec<&&str> = ws.iter().filter(|x| !INTENSIFIERS.contains(x)).collect();
        !core.is_empty() && core.len() <= 3 && core.iter().all(|x| PRAISE_WORDS.contains(x) || matches!(**x, "job" | "work" | "one" | "stuff" | "thing" | "assistant" | "ai" | "move"))
            && core.iter().any(|x| PRAISE_WORDS.contains(x))
    };
    match w {
        [] => false,
        ["that's" | "thats" | "it's" | "its" | "you're" | "youre" | "ur", ..] => adjectives(rest(1)),
        ["that" | "this" | "it" | "you", "is" | "was" | "are" | "were", ..] => adjectives(rest(2)),
        ["you", "rock" | "rule"] | ["well", "done"] | ["love", "it" | "this" | "that" | "you"] | ["i", "love", "it" | "this" | "that" | "you"] => true,
        ["thank", "you", tail @ ..] | ["thanks", tail @ ..] => tail.iter().all(|x| matches!(*x, "so" | "much" | "a" | "lot" | "very" | "for" | "that" | "this" | "it" | "again")),
        _ => adjectives(w),
    }
}

/// Local, zero-latency check for a plain spoken command ("open Chrome", "scroll down", "please
/// click the first result"). Those skip the router's network call entirely; anything less
/// obvious still goes to the router. Returns the command without any polite lead-in.
pub fn obvious_command(text: &str) -> Option<String> {
    let t = text.trim().trim_end_matches(['.', '!', '。', '！', '।']).trim();
    // In another of Pano's languages: its own list of command verbs (lang/*.rs).
    if !crate::lang::is_english() {
        return (crate::lang::is_obvious_command(t) && !t.ends_with(['?', '？'])).then(|| t.to_string());
    }
    if t.ends_with('?') || t.ends_with(',') || t.ends_with("...") || t.ends_with('…') || crate::ears::sounds_unfinished(t) {
        return None;
    }
    let lower = t.to_lowercase();
    let mut rest = lower.as_str();
    for lead in ["hey panoram", "hey pano", "panoram", "pano", "okay", "ok", "please", "can you", "could you", "now"] {
        if let Some(r) = rest.strip_prefix(lead) {
            if r.is_empty() || r.starts_with([' ', ',']) {
                rest = r.trim_start_matches([' ', ',']);
            }
        }
    }
    let words: Vec<&str> = rest
        .split(|c: char| c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect();
    if words.len() < 2 || words.len() > 25 {
        return None;
    }
    let verb = words[0].trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
    const VERBS: &[&str] = &[
        "open", "close", "click", "double-click", "right-click", "scroll", "type", "search",
        "go", "switch", "play", "pause", "press", "select", "copy", "paste", "minimize",
        "maximize", "launch", "start", "find", "navigate", "refresh", "reload", "mute",
        "unmute", "save", "undo", "redo", "zoom", "send", "reply", "skip", "highlight", "drag",
        "exit", "quit", "visit", "google",
    ];
    if !VERBS.contains(&verb) {
        return None;
    }
    // About Pano's own voice, settings, chat or recording ("switch off your voice", "send the
    // logs"): the router decides, as it may be one of Pano's own controls ("pano").
    const PANO_WORDS: &[&str] = &[
        "voice", "voices", "talking", "speaking", "settings", "replies", "log", "logs", "plans", "usage", "projord", "lessons",
        "recording", "training", "yourself", "song",
    ];
    if words.iter().any(|w| PANO_WORDS.contains(&w.trim_matches(|c: char| !c.is_alphanumeric()))) {
        return None;
    }
    // "Find out who won", "search up the weather": a question to answer in words (the router).
    if matches!(verb, "find" | "search" | "google") && matches!(words.get(1).copied(), Some("out" | "up")) {
        return None;
    }
    // Keep the user's own wording (and capitalization) after any lead-in.
    let skip = t.len() - rest.len();
    let cmd = t.get(skip..).unwrap_or(t).trim();
    let mut c = cmd.chars();
    let first = c.next()?;
    Some(first.to_uppercase().chain(c).collect())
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
    use super::{collapse_repeats, is_stop_phrase, obvious_command, praise};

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
        let sys = super::system();
        assert!(sys.contains("\"what type of games?\" asks which games Pano can play"));
        assert!(sys.contains("not about a game the user is playing"));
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
        let sys = super::system();
        assert!(sys.contains("\"topic\": \"same\" | \"new\""));
        assert!(sys.contains("open Spotify and tell me what's playing"));
        // The earlier topic's lines reach the router with the change marked.
        let recent = vec!["What's 15% of 80?".to_string(), crate::conversation::NEW_TOPIC.to_string(), "Open Spotify".to_string()];
        assert!(super::prompt(&recent, &[], "what's playing?", None, None).contains("- (new topic)\n- Open Spotify\n"));
    }

    /// The owner (Dec 22): with a capable AI the router only decides whether it's for Pano and
    /// the cheap, certain things; talk and questions go to the main model, which has every tool.
    #[test]
    fn the_gate_passes_talk_on() {
        let mut s = crate::config::Config::default().run_settings();
        s.provider = crate::config::Provider::Anthropic;
        s.projord = false;
        assert!(super::gates(&s));
        let gate = super::system_for(&s);
        assert!(!gate.contains("CONTROL_LIST") && gate.contains("\"go to sleep\""));
        assert!(!gate.contains("\"chat\"") && !gate.contains("\"question\""), "the gate never answers");
        s.provider = crate::config::Provider::Local;
        assert!(!super::gates(&s), "the small model on this computer keeps the fuller instructions");
        s.projord = true;
        assert!(super::gates(&s));
        // Said while a task runs and not changing it: answered beside the task.
        let reply = r#"{"intent": "command", "effort": "quick", "topic": "same", "request": "How's it going?", "aside": true, "web": false, "about_pano": true}"#;
        let r = super::aside_while_busy(super::parse_routed(reply, "how's it going"), reply, true);
        assert!(matches!(&r.intent, super::Intent::Question(q) if q.about_pano && !q.web));
        let r = super::aside_while_busy(super::parse_routed(reply, "how's it going"), reply, false);
        assert!(matches!(r.intent, super::Intent::Command(..)), "nothing running: the main model answers");
    }

    #[test]
    fn praise_for_pano() {
        for t in [
            "that's so cool", "Dude, that's so cool!", "you're amazing", "nice job Pano", "Wow, nice work.",
            "that was awesome", "well done", "you rock", "thanks", "thank you so much", "Pano you're the best",
            "this is insane", "So cool.", "Oh my god that's amazing",
        ] {
            assert!(praise(t, true), "{t}");
        }
        assert!(praise("nice job Pano", false), "naming Pano is enough");
        for t in [
            "cool, now open Excel", "that's so cool, can you make it louder", "you're amazing Sam", "nice job Sam",
            "that's not cool", "that's a cool song, what's it called", "open the cool folder", "great, send it",
            "is that good?", "",
        ] {
            assert!(!praise(t, true), "{t}");
        }
        assert!(!praise("that's so cool", false), "not said to Pano");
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
    fn obvious_commands_skip_the_router() {
        assert_eq!(obvious_command("Open Chrome.").as_deref(), Some("Open Chrome"));
        for t in ["Little more. Little more.", "More.", "Again", "Keep going", "a bit further please", "Do it again"] {
            assert!(super::is_follow_up(t), "{t}");
        }
        for t in ["No more.", "I want more coffee", "Little Mark."] {
            assert!(!super::is_follow_up(t), "{t}");
        }
        assert_eq!(obvious_command("Please, scroll down").as_deref(), Some("Scroll down"));
        assert_eq!(obvious_command("hey Panoram, go to YouTube").as_deref(), Some("Go to YouTube"));
        for t in ["Find out who won the game", "Pano, search up the weather in Paris", "Open", "Open Spotify and", "I think we should open a bakery?", "Can we talk later", "So, click,", "Yes"] {
            assert_eq!(obvious_command(t), None, "{t}");
        }
    }

    /// Pano's own controls: the router's phrase comes back as it is, ready to hand to the phrases
    /// on this computer, and every phrase in the list is one they match.
    #[test]
    fn controls_come_back_as_phrases() {
        use super::{parse, system, Intent, CONTROLS};
        match parse(r#"{"intent": "pano", "request": "Turn off spoken replies."}"#, "could you quit talking out loud") {
            Intent::Pano(p) => assert_eq!(p, "turn off spoken replies"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(parse(r#"{"intent": "pano", "request": ""}"#, "x"), Intent::Command(..)));
        let prompt = system();
        assert!(!prompt.contains("CONTROL_LIST"));
        let models = ["claude-sonnet-5-5".to_string(), "claude-haiku-5-5".to_string()];
        for c in CONTROLS {
            assert!(prompt.contains(&format!("\"{c}\"")), "{c}");
            let filled = c
                .replace("VOICE", "Fenrir")
                .replace("SERVICE", "Gemini")
                .replace("MODEL", "Claude Haiku 5.5")
                .replace("PLAN", "Pro")
                .replace("PLACE", "bottom right")
                .replace("GAME", "Minecraft")
                .replace("PROGRAM", "Excel")
                .replace("LANGUAGE", "Spanish")
                .replace("NAME", "Max");
            assert!(crate::about::handled_here(&filled, &models), "{filled} isn't handled on this computer");
        }
        // Described voices too.
        assert!(crate::voices::asks_switch("switch to the voice British man").is_some_and(|v| v.id == "bm_fable"));
        // Plain commands about Pano's own things wait for the router.
        for t in ["Switch off your voice", "Send the logs to Projord", "Open my settings", "Play me a song"] {
            assert_eq!(obvious_command(t), None, "{t}");
        }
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
mod local_router_tests {
    /// The router's check sentences on the model on this computer (the free model), with its
    /// server running at the configured address.
    /// `cargo test --profile quick router_on_free_model -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn router_on_free_model() {
        // Measuring only: the owner agreed on this computer (config.json); the check never acts.
        crate::agreement::set_accepted(true);
        let rounds = std::env::var("PANORAM_ROUTER_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(1);
        println!("{}", super::check(rounds, "local").unwrap());
    }
}

#[cfg(test)]
mod question_set_tests {
    use super::{classify, Intent};

    /// The router over the question set (tests/questions.json) with each connected service's real
    /// key. Fails below 90% right labels, or if a question that needs the web becomes a task on the
    /// screen (news must be told, never looked up in a browser).
    /// `cargo test --profile quick question_set_router -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn question_set_router() {
        let cases = crate::ask::question_set::load();
        let services = crate::ask::question_set::services();
        assert!(!services.is_empty(), "no AI service connected");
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
                    println!("{:?}: \"{}\" want {} (web {}, about Pano {}), got {label} {flags:?}", s.provider, c.say, c.want, c.web, c.about_pano);
                    if let Err(e) = &got {
                        println!("  {e:#}");
                    }
                }
            }
            times.sort();
            let med = times.get(times.len() / 2).copied().unwrap_or(0);
            println!(
                "{:?} ({}): right {right}/{}, web flag {web_right}/{web_total}, about-Pano flag {pano_right}/{pano_total}, median {med} ms",
                s.provider,
                s.router_model,
                cases.len()
            );
            assert!(to_screen.is_empty(), "{:?} sent these to the screen: {to_screen:?}", s.provider);
            assert!(right * 10 >= cases.len() * 9, "{:?}: {right}/{} right", s.provider, cases.len());
        }
    }
}
