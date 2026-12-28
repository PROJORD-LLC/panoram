//! Answering questions (plan part A1): one call to Projord's AI, with no screenshot and no agent
//! loop. When the question needs live facts (`web`), Projord's search (part A2, search.rs) runs
//! first and the model answers from the lines it found.
//! The answer is shown in the bar and spoken, so it's short and tidied into plain sentences, and
//! names its source in words when it came from a search.

use crate::config::RunSettings;
use crate::llm;
use anyhow::{bail, Result};
use serde_json::Value;

/// A question the router found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Question {
    /// The question, with mishearings fixed.
    pub text: String,
    /// Needs live or recent facts: search the web first (search.rs).
    pub web: bool,
    /// About Panoram itself: answer from about::facts().
    pub about_pano: bool,
    /// The conversation just before it, oldest first ("Heard: …", "Pano: …", conversation.rs),
    /// so a follow-up ("what type?", "why?") is answered about what was just said.
    pub context: Vec<String>,
}

/// What the model is asked: the question, after the conversation it follows on from.
fn asked(q: &Question) -> String {
    if q.context.is_empty() {
        return q.text.clone();
    }
    format!("<recent_conversation>\n{}\n</recent_conversation>\n\n{}", q.context.join("\n"), q.text)
}

/// Added to an answer when the question needed the web and the search couldn't be done.
const NO_WEB: &str = "I couldn't check the web, so this may be out of date.";

/// The answer to show and say, or an error to show. See [`answer_stream`].
#[allow(dead_code)]
pub fn answer(s: &RunSettings, q: &Question) -> Result<String> {
    answer_stream(s, q, &mut |_| {})
}

/// The answer, and the websites it came from when it searched (icons.rs keys, at most three):
/// their icons start the text in the bar.
/// Also the links for the policies it names, to the pages it drew on (legal_links.rs).
pub fn answer_with_sources(s: &RunSettings, q: &Question) -> Result<(String, Vec<String>, crate::ui_state::Links)> {
    answer_with_pages(s, q).map(|(a, sites, links, _)| (a, sites, links))
}

/// [`answer_with_sources`], with the pages themselves as (title, address).
fn answer_with_pages(s: &RunSettings, q: &Question) -> Result<(String, Vec<String>, crate::ui_state::Links, Vec<(String, String)>)> {
    let (a, sources) = answer_full(s, q, &mut |_| {})?;
    let pages: Vec<&str> = sources.iter().map(|s| s.url.as_str()).collect();
    let links = crate::legal_links::from_pages(&a, &pages);
    Ok((a, sites(&sources), links, web_pages(&sources)))
}

/// The most pages of one look-up the model is given.
const MOST_PAGES: usize = 8;

/// A look-up's web pages as (title, address): only http and https, each once.
fn web_pages(sources: &[Source]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for s in sources {
        let url = s.url.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) || out.iter().any(|(_, u)| u == url) {
            continue;
        }
        out.push((s.title.trim().replace(['\n', '|'], " "), url.to_string()));
        if out.len() == MOST_PAGES {
            break;
        }
    }
    out
}

/// Pages as the model gets them: one "title | address" a line.
pub(crate) fn pages_list(pages: &[(String, String)]) -> String {
    pages.iter().map(|(t, u)| format!("{t} | {u}")).collect::<Vec<_>>().join("\n")
}

/// The pages of the last task's look-ups, kept for the next request in the conversation
/// ("open the full article"), so the model has their addresses.
static LAST_PAGES: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
/// Each running task's look-up pages so far (lanes.rs).
static TASK_PAGES: crate::lanes::Scoped<Vec<(String, String)>> = crate::lanes::Scoped::new();

/// A task ended: its look-up pages become the last task's, for a follow-up. A task with no
/// look-ups leaves the earlier pages in place for the one after.
pub fn task_ended() {
    let task = TASK_PAGES.take();
    if !task.is_empty() {
        *LAST_PAGES.lock().unwrap_or_else(|e| e.into_inner()) = task;
    }
}

/// A task starts: the pages the last finished task looked up, when the request follows on from it.
pub fn pages_at_start(follows_on: bool) -> Vec<(String, String)> {
    TASK_PAGES.take();
    let mut last = LAST_PAGES.lock().unwrap_or_else(|e| e.into_inner());
    if !follows_on {
        last.clear();
    }
    last.clone()
}

/// A look-up's sites and links, kept for the main model's reply (agent.rs `look_up`).
/// Kept per task (lanes.rs), so each reply shows the sites its own task looked up.
static LOOKED_UP: crate::lanes::Scoped<Option<(Vec<String>, crate::ui_state::Links)>> = crate::lanes::Scoped::new();

/// The main model's `look_up` tool: the answer, with where it came from named, for the model to
/// say in its reply. Its sites' icons and links wait for that reply ([`take_looked_up`]).
pub fn look_up(s: &RunSettings, q: &Question) -> Result<String> {
    if q.text.is_empty() {
        bail!("no question given");
    }
    let (a, sites, links, pages) = answer_with_pages(s, q)?;
    if !pages.is_empty() {
        TASK_PAGES.with(|task| {
            for p in &pages {
                if !task.iter().any(|(_, u)| *u == p.1) {
                    task.push(p.clone());
                }
            }
        });
    }
    if let Some(site) = sites.first() {
        // The task's bubble line shows the site it found the answer on.
        crate::lanes::set_icon(site);
    }
    if !sites.is_empty() {
        LOOKED_UP.with(|g| {
            let (all, l) = g.get_or_insert_with(Default::default);
            all.extend(sites);
            all.dedup();
            *l = links;
        });
    }
    if pages.is_empty() {
        return Ok(a);
    }
    Ok(format!("{a}\n{}", crate::agent::pages_note(&pages_list(&pages))))
}

/// Notes `site` as looked up by this thread's task (lanes tests).
#[cfg(test)]
pub fn looked_up_for_test(site: &str) {
    LOOKED_UP.with(|g| g.get_or_insert_with(Default::default).0.push(site.into()));
}

/// The sites and links of this task's look-ups, once.
pub fn take_looked_up() -> Option<(Vec<String>, crate::ui_state::Links)> {
    LOOKED_UP.take()
}

/// The sites of the pages an answer drew on, in order, each once, at most three.
fn sites(sources: &[Source]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in sources {
        let key = crate::icons::site_key(&s.url).or_else(|| crate::icons::site_key(&s.title));
        if let Some(k) = key {
            if !out.contains(&k) {
                out.push(k);
            }
        }
        if out.len() == crate::icons::MOST {
            break;
        }
    }
    out
}

/// The answer, streamed: `on_text` gets each new piece of it as it's written, in order (raw:
/// [`speakable`] turns a finished sentence into plain words to say). Returns the whole answer,
/// tidied, once it's done. This is where the voice (part N) plugs in, to start speaking the first
/// sentence while the rest is still coming. A stream that breaks partway is carried on by a second
/// attempt without a break (stream.rs).
#[allow(dead_code)]
pub fn answer_stream(s: &RunSettings, q: &Question, on_text: &mut dyn FnMut(&str)) -> Result<String> {
    answer_full(s, q, on_text).map(|(a, _)| a)
}

/// [`answer_stream`], with the pages the answer drew on.
fn answer_full(s: &RunSettings, q: &Question, on_text: &mut dyn FnMut(&str)) -> Result<(String, Vec<Source>)> {
    let found = found_for(q)?;
    if s.projord || s.own.is_some() {
        return stream_on(s, q, found.as_ref(), on_text);
    }
    // The task check's own server: one piece.
    let (a, sources, _) = answer_on_counted(s, q, found.as_ref())?;
    on_text(&a);
    Ok((a, sources))
}

/// Projord's search for a question that needs the web: it starts at once, and Projord's AI answers
/// from its lines. None when the question doesn't need it, or the search couldn't be done (the
/// answer then comes from what the model knows, and says so).
fn found_for(q: &Question) -> Result<Option<crate::search::Found>> {
    if !q.web {
        return Ok(None);
    }
    let _searching = crate::orb::searching();
    match crate::search::search(&q.text) {
        Ok(found) => Ok(Some(found)),
        Err(e) if !crate::projord::fails_over(&e) => Err(e),
        Err(e) => {
            crate::logs::append("search", &format!("Projord's search failed, answering without it: {e:#}"));
            Ok(None)
        }
    }
}

/// Plain words to say for a piece of a streamed answer (no markdown, links or citation marks).
#[allow(dead_code)] // For the voice (part N).
pub fn speakable(text: &str) -> String {
    tidy(text)
}

/// Told to a model carrying on from an answer that broke partway.
fn carry_on(question: &str, so_far: &str) -> String {
    format!(
        "{question}\n\nYou already started answering this, and your answer so far is below. Carry on from exactly \
where it stops, mid-word if it stops mid-word. Don't repeat any of it: write only the rest.\n<answer_so_far>\n{so_far}\n</answer_so_far>"
    )
}

/// Tries for a streamed answer: the first, and one more to carry on when it breaks.
const ATTEMPTS: usize = 2;

/// Streams the answer. With `found` (Projord's search), the model answers from its lines.
fn stream_on(s: &RunSettings, q: &Question, found: Option<&crate::search::Found>, on_text: &mut dyn FnMut(&str)) -> Result<(String, Vec<Source>)> {
    let facts = if q.about_pano { crate::about::facts() } else { String::new() };
    let system = system_prompt(&today(), q, found, &facts);
    let start = |_: usize, so_far: &str| -> crate::stream::Attempt {
        let question = if so_far.is_empty() { asked(q) } else { carry_on(&asked(q), so_far) };
        match request(s, &system, &question) {
            Ok(req) => crate::stream::start(req.url, req.headers, req.body),
            Err(e) => {
                let (tx, rx) = crossbeam_channel::bounded(1);
                let _ = tx.send(crate::stream::Piece::Failed(e));
                crate::stream::Attempt { rx, cancel: Default::default() }
            }
        }
    };
    let can_retry = |_: usize, e: &anyhow::Error| crate::projord::fails_over(e);
    let (_, _, text) = crate::stream::run(ATTEMPTS, None, crate::stream::STALL, &start, &can_retry, on_text)?;
    finish(&text, q, found)
}

/// The answer tidied, with its source named when it came from a search and doesn't say, or a note
/// that the web couldn't be checked.
fn finish(text: &str, q: &Question, found: Option<&crate::search::Found>) -> Result<(String, Vec<Source>)> {
    let sources = found.map(found_sources).unwrap_or_default();
    let mut a = tidy(text);
    if a.is_empty() {
        bail!("Projord's AI sent back no answer");
    }
    if found.is_some() {
        if let Some(name) = unnamed_source(&a, &sources) {
            a.push_str(&format!(" That's from {name}."));
        }
    } else if q.web {
        a.push(' ');
        a.push_str(NO_WEB);
    }
    Ok((a, sources))
}

/// [`answer`] in one piece, plus how many web searches it ran and how many pages it drew on (for
/// the task set's grading, taskset.rs).
pub(crate) fn answer_counted(s: &RunSettings, q: &Question) -> Result<(String, u64, usize)> {
    let found = found_for(q)?;
    answer_on_counted(s, q, found.as_ref()).map(|(a, sources, n)| (a, n, sources.len()))
}

fn answer_on_counted(s: &RunSettings, q: &Question, found: Option<&crate::search::Found>) -> Result<(String, Vec<Source>, u64)> {
    let facts = if q.about_pano { crate::about::facts() } else { String::new() };
    let req = request(s, &system_prompt(&today(), q, found, &facts), &asked(q))?;
    // Asked again for each try, so a renewed sign-in is used (llm.rs `post`).
    let v = llm::post(s, || llm::endpoint(s), &req.body)?;
    let (a, sources) = finish(&llm::chat_text(&v), q, found)?;
    Ok((a, sources, found.is_some() as u64))
}

/// The pages Projord's search found, as sources to name.
fn found_sources(f: &crate::search::Found) -> Vec<Source> {
    f.sources().map(|(url, title)| Source { url: url.to_string(), title: title.to_string() }).collect()
}

/// The date, the time and this computer's time zone (exact/mod.rs), so "what time is it in
/// Tokyo" said in other words still has the time to work from.
fn today() -> String {
    crate::exact::now_for_ai()
}

fn system_prompt(today: &str, q: &Question, found: Option<&crate::search::Found>, facts: &str) -> String {
    let mut p = format!(
        "You are Pano, a voice assistant on the user's computer. Answer the question you're given. \
Your answer is shown in a small bar and read aloud, so write it the way you'd say it to someone: \
one or two short sentences in plain words, with no lists, headings, markdown, links or web addresses. \
For news, give two or three headlines, one short line each. Give the answer itself; don't tell the \
user to look it up. If you don't know, say so in one sentence.\nToday is {today}."
    );
    if !q.context.is_empty() {
        p.push_str(
            "\nThe recent conversation comes first, in <recent_conversation>: \"Heard\" is what the \
microphone heard, \"Pano\" is what you said. The question may follow on from it (\"what type?\", \"why?\", \
\"and the other one?\"): answer it about what was just said, not as a new topic. Your answer is the next line \
of that conversation, so it should read on from it: don't greet them again, don't repeat what you or they just \
said, and don't restate the question.",
        );
    }
    if q.web && found.is_none() {
        p.push_str("\nYou can't search the web right now: answer from what you know.");
    }
    if q.about_pano && !facts.trim().is_empty() {
        p.push_str(
            "\n\nThe question is about you, Pano, the voice assistant in the Panoram app. Answer \
from these facts. If they don't cover it, say you're not sure, and that projord.com/panoram has more. \
People can ask for anything here in their own words, so say what's possible (\"I can change my voice\") \
and never tell them the exact words to say. Asked what you can do, describe a few things in a sentence.\n<facts>\n",
        );
        p.push_str(facts.trim());
        p.push_str("\n</facts>");
    }
    if let Some(f) = found {
        p.push_str(
            "\n\nThese lines are from a web search done just now for this question. Answer from them, and say which \
site the answer came from in words, such as \"Reuters says\" or \"according to Wikipedia\". If they don't answer the \
question, say you couldn't find it.\n<search_results>\n",
        );
        p.push_str(&f.for_prompt());
        p.push_str("\n</search_results>");
    }
    p.push_str(&crate::lang::ai_line());
    p
}

/// One request, ready to send.
#[derive(Debug)]
struct Request {
    url: String,
    headers: Vec<(String, String)>,
    body: Value,
}

fn request(s: &RunSettings, system: &str, question: &str) -> Result<Request> {
    let mut body = llm::one_shot(&s.model, system, question);
    if let Some(own) = &s.own {
        body = crate::own_ai::prepare(own, &body);
    }
    let (url, headers) = llm::endpoint(s)?;
    Ok(Request { url, headers, body })
}

/// A page the answer drew on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    url: String,
    title: String,
}

/// A source's name as words: "Reuters", "Wikipedia", "BBC". From the address, or from the title
/// when there's no address.
fn source_name(s: &Source) -> Option<String> {
    let host = |u: &str| -> String {
        let rest = u.split("://").nth(1).unwrap_or(u);
        rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase()
    };
    let mut h = host(&s.url);
    if h.is_empty() {
        let t = s.title.trim().to_lowercase();
        if t.contains('.') && !t.contains(' ') {
            h = host(&t);
        } else if !t.is_empty() {
            return Some(s.title.trim().to_string());
        } else {
            return None;
        }
    }
    // "www." and "m." name no site: "www.gov.uk" is "gov.uk".
    let h = h.trim_start_matches("www.").trim_start_matches("m.");
    let parts: Vec<&str> = h.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    // "bbc.co.uk", "abc.net.au": the name is before the two-part ending.
    let n = parts.len();
    let second_level = matches!(parts[n - 2], "co" | "com" | "net" | "org" | "gov" | "ac");
    if second_level && n == 2 {
        // The site is the ending itself ("gov.uk"): its address is its name.
        return Some(h.to_string());
    }
    let label = if second_level { parts[n - 3] } else { parts[n - 2] };
    const KNOWN: &[(&str, &str)] = &[
        ("wikipedia", "Wikipedia"),
        ("reuters", "Reuters"),
        ("apnews", "AP News"),
        ("bbc", "the BBC"),
        ("nytimes", "The New York Times"),
        ("washingtonpost", "The Washington Post"),
        ("wsj", "The Wall Street Journal"),
        ("theguardian", "The Guardian"),
        ("cnn", "CNN"),
        ("npr", "NPR"),
        ("nbcnews", "NBC News"),
        ("cbsnews", "CBS News"),
        ("abcnews", "ABC News"),
        ("foxnews", "Fox News"),
        ("cnbc", "CNBC"),
        ("bloomberg", "Bloomberg"),
        ("espn", "ESPN"),
        ("weather", "The Weather Channel"),
        ("accuweather", "AccuWeather"),
        ("britannica", "Britannica"),
        ("timeanddate", "Time and Date"),
        ("nasa", "NASA"),
        ("github", "GitHub"),
        ("youtube", "YouTube"),
        ("projord", "Projord"),
    ];
    if let Some((_, name)) = KNOWN.iter().find(|(k, _)| *k == label) {
        return Some(name.to_string());
    }
    let mut c = label.chars();
    let first = c.next()?;
    Some(first.to_uppercase().chain(c).collect())
}

/// When the answer came from a search but doesn't name any of its sources, the first source's
/// name, to add. None when it already names one, or there were none.
fn unnamed_source(answer: &str, sources: &[Source]) -> Option<String> {
    let lower = answer.to_lowercase();
    let names: Vec<String> = sources.iter().filter_map(source_name).collect();
    let bare = |n: &str| n.trim_start_matches("the ").trim_start_matches("The ").to_lowercase();
    if names.iter().any(|n| lower.contains(&bare(n))) {
        return None;
    }
    names.into_iter().next()
}

/// Plain spoken text from a model's reply: no markdown, links, web addresses or citation marks;
/// list items become lines; at most about 600 characters, cut at a sentence.
fn tidy(text: &str) -> String {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut l = strip_markup(raw);
        let t = l.trim_start();
        // List bullets and numbers at the start of a line.
        let t = t.trim_start_matches(['-', '*', '•', '#', '>']).trim_start();
        let t = match t.split_once(". ") {
            Some((n, rest)) if !n.is_empty() && n.len() <= 2 && n.chars().all(|c| c.is_ascii_digit()) => rest,
            _ => t,
        };
        l = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if !l.is_empty() {
            lines.push(l);
        }
    }
    let mut out = lines.join("\n");
    const MAX: usize = 600;
    if out.chars().count() > MAX {
        let cut: String = out.chars().take(MAX).collect();
        let end = cut.rfind(['.', '!', '?']).map(|i| i + 1).unwrap_or(cut.len());
        out = cut[..end].trim_end().to_string();
    }
    out
}

/// Removes markdown emphasis and code marks, turns [text](link) into text, and drops web
/// addresses, citation marks ([1], 【1†source】) and tags such as <cite>.
fn strip_markup(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' | '`' => i += 1,
            '_' if i + 1 < chars.len() && chars[i + 1] == '_' => i += 2,
            '[' | '【' => {
                let close = if c == '[' { ']' } else { '】' };
                let Some(j) = chars[i + 1..].iter().position(|&x| x == close).map(|p| i + 1 + p) else {
                    out.push(c);
                    i += 1;
                    continue;
                };
                let inner: String = chars[i + 1..j].iter().collect();
                if c == '[' && chars.get(j + 1) == Some(&'(') {
                    // [text](link): keep the text.
                    let end = chars[j + 1..].iter().position(|&x| x == ')').map(|p| j + 1 + p).unwrap_or(j);
                    out.push_str(&inner);
                    i = end + 1;
                } else if c == '【' || inner.chars().all(|x| x.is_ascii_digit() || x == ',' || x == ' ') {
                    i = j + 1;
                } else {
                    out.push_str(&inner);
                    i = j + 1;
                }
            }
            '<' => match chars[i + 1..].iter().position(|&x| x == '>') {
                Some(p) if p < 40 && chars.get(i + 1).is_some_and(|x| x.is_ascii_alphabetic() || *x == '/') => i += p + 2,
                _ => {
                    out.push(c);
                    i += 1;
                }
            },
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    // Bare web addresses, and the "()" or "( )" they leave behind.
    let words: Vec<&str> = out
        .split(' ')
        .filter(|w| {
            let w = w.trim_start_matches('(');
            !(w.starts_with("http://") || w.starts_with("https://") || w.starts_with("www."))
        })
        .collect();
    words.join(" ").replace("()", "").replace(" .", ".").replace(" ,", ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_up_pages_carry_to_a_follow_up_only() {
        let src = |u: &str, t: &str| Source { url: u.into(), title: t.into() };
        let pages = web_pages(&[src("https://a.example/1", "One | first"), src("https://a.example/1", "Again"), src("ftp://b.example", "B")]);
        assert_eq!(pages, vec![("One   first".to_string(), "https://a.example/1".to_string())]);
        assert_eq!(pages_list(&pages), "One   first | https://a.example/1");
        TASK_PAGES.with(|t| *t = pages.clone());
        task_ended();
        assert_eq!(pages_at_start(true), pages);
        // A task with no look-ups keeps them for the next follow-up; a new topic drops them.
        assert_eq!(pages_at_start(true), pages);
        assert!(pages_at_start(false).is_empty());
        assert!(pages_at_start(true).is_empty());
    }

    /// A searched answer's icons: each site once, in order, at most three, from the address or
    /// the title.
    #[test]
    fn sites_for_icons() {
        let src = |url: &str, title: &str| Source { url: url.into(), title: title.into() };
        let s = vec![
            src("https://www.reuters.com/a", ""),
            src("https://reuters.com/b", ""),
            src("", "bbc.co.uk"),
            src("https://en.wikipedia.org/wiki/X", ""),
            src("https://apnews.com/y", ""),
        ];
        assert_eq!(sites(&s), vec!["reuters.com", "bbc.co.uk", "en.wikipedia.org"]);
        assert!(sites(&[]).is_empty());
    }

    fn settings() -> RunSettings {
        // Requests are only built here, never sent.
        crate::gate::open_on_this_thread();
        crate::account::set_test_access_token("test-token");
        crate::projord::settings()
    }

    /// The owner's exchange (Dec 21): "Tell me about yourself", Pano says it can play games, then
    /// "What type of games?" was answered as if about a game they were playing.
    #[test]
    fn a_follow_up_is_asked_with_what_was_just_said() {
        let lines = vec![
            "Tell me about yourself.".to_string(),
            "(Pano replied) I'm Pano. I can open apps, fill spreadsheets and play games.".to_string(),
        ];
        let q = Question {
            text: "What types of games can you play?".into(),
            about_pano: true,
            context: crate::conversation::for_answer(&lines),
            ..Default::default()
        };
        let a = asked(&q);
        assert!(a.starts_with("<recent_conversation>\nHeard: Tell me about yourself.\nPano: I'm Pano."), "{a}");
        assert!(a.ends_with("</recent_conversation>\n\nWhat types of games can you play?"), "{a}");
        assert!(system_prompt("d", &q, None, "facts").contains("follow on from it"));
        let r = request(&settings(), "sys", &a).unwrap();
        assert!(r.body.to_string().contains("play games"));
        // A model carrying on from another's broken answer sees it too.
        assert!(carry_on(&a, "Board games").contains("Pano: I'm Pano."));
        // With nothing said before, only the question.
        let alone = Question { text: "Why is the sky blue?".into(), ..Default::default() };
        assert_eq!(asked(&alone), "Why is the sky blue?");
        assert!(!system_prompt("d", &alone, None, "").contains("recent_conversation"));
    }

    #[test]
    fn asks_projords_ai_with_no_tools() {
        let r = request(&settings(), "sys", "q").unwrap();
        assert_eq!(r.url, crate::projord::relay_url());
        assert_eq!(r.body["model"], crate::projord::OWN_MODEL);
        assert!(r.body.get("tools").is_none());
        assert!(r.body["projord"].is_object(), "Projord's server gets its hint");
        assert_eq!(r.body["messages"][0]["content"], "sys");
        assert_eq!(r.body["messages"][1]["content"], "q");
    }

    #[test]
    fn prompt_has_the_facts_and_the_search_line() {
        let q = Question { text: "what version are you".into(), web: false, about_pano: true, context: vec![] };
        let p = system_prompt("Sunday, December 20, 2026", &q, None, "Version: 0.5.0");
        assert!(p.contains("Version: 0.5.0") && p.contains("December 20, 2026"));
        assert!(!p.contains("search"));
        let q = Question { text: "news".into(), web: true, about_pano: false, context: vec![] };
        assert!(system_prompt("d", &q, None, "").contains("can't search"));
        // Empty facts (part B not filled in yet) add nothing.
        let q = Question { text: "x".into(), web: false, about_pano: true, context: vec![] };
        assert!(!system_prompt("d", &q, None, " ").contains("<facts>"));
    }

    #[test]
    fn names_a_source_only_when_missing() {
        let s = vec![Source { url: "https://www.reuters.com/a".into(), title: String::new() }];
        assert_eq!(unnamed_source("Reuters says it's sunny.", &s), None);
        assert_eq!(unnamed_source("It's sunny.", &s).as_deref(), Some("Reuters"));
        assert_eq!(unnamed_source("It's sunny.", &[]), None);
        let bbc = vec![Source { url: "https://www.bbc.com/news".into(), title: String::new() }];
        assert_eq!(unnamed_source("According to BBC News, it's over.", &bbc), None);
        let other = vec![Source { url: "https://www.timesofindia.com/x".into(), title: String::new() }];
        assert_eq!(unnamed_source("Done.", &other).as_deref(), Some("Timesofindia"));
    }

    #[test]
    fn answers_from_projord_search_results() {
        let found = crate::search::Found {
            pages: vec![crate::search::Page {
                site: "wikipedia.org".into(),
                title: "Hugging Face".into(),
                url: "https://en.wikipedia.org/wiki/Hugging_Face".into(),
                date: String::new(),
                lines: vec!["It is a privately held company.".into()],
            }],
            cached: false,
        };
        let q = Question { text: "who owns Hugging Face".into(), web: true, about_pano: false, context: vec![] };
        let p = system_prompt("d", &q, Some(&found), "");
        assert!(p.contains("<search_results>\n[1] wikipedia.org: Hugging Face\nIt is a privately held company.\n</search_results>"), "{p}");
        assert!(!p.contains("can't search"), "{p}");
        // With facts about Pano, those stay.
        let q = Question { text: "x".into(), web: true, about_pano: true, context: vec![] };
        let p = system_prompt("d", &q, Some(&found), "Version: 1");
        assert!(p.contains("Version: 1") && p.contains("<search_results>"), "{p}");
        // The source is named from the search's pages when the answer doesn't.
        let (a, sources) = finish("It's privately held.", &q, Some(&found)).unwrap();
        assert_eq!(a, "It's privately held. That's from Wikipedia.");
        assert_eq!(sources.len(), 1);
        // A site whose address is a two-part ending is named by its address, never "Www".
        let gov = Source { url: "https://www.gov.uk/government/ministers/prime-minister".into(), title: "Prime Minister".into() };
        assert_eq!(source_name(&gov).as_deref(), Some("gov.uk"));
        let bbc = Source { url: "https://www.bbc.co.uk/news".into(), title: String::new() };
        assert_eq!(source_name(&bbc).as_deref(), Some("the BBC"));
        // No search: said plainly.
        let (a, _) = finish("It's privately held.", &q, None).unwrap();
        assert!(a.ends_with(NO_WEB), "{a}");
    }

    #[test]
    fn tidies_answers_for_speaking() {
        assert_eq!(tidy("**Canberra** is the capital."), "Canberra is the capital.");
        assert_eq!(
            tidy("It's 12 degrees [1][2], says [the BBC](https://bbc.com/weather)."),
            "It's 12 degrees, says the BBC."
        );
        assert_eq!(tidy("See https://example.com for more."), "See for more.");
        assert_eq!(tidy("- First headline\n- Second headline\n\n"), "First headline\nSecond headline");
        assert_eq!(tidy("1. One thing\n2. Another"), "One thing\nAnother");
        assert_eq!(tidy("<cite index=\"1-2\">Twelve</cite> people."), "Twelve people.");
        assert_eq!(tidy("It was 2.5 million【3†source】."), "It was 2.5 million.");
        assert_eq!(tidy("3 < 5 and x_y stays"), "3 < 5 and x_y stays");
        let long = "This is a sentence. ".repeat(60);
        let t = tidy(&long);
        assert!(t.len() <= 600 && t.ends_with('.'), "{t}");
    }
}

/// The question set (tests/questions.json), the gate for this path: every later change (A2, a new
/// model, a prompt change) has to match or beat it.
#[cfg(test)]
pub(crate) mod question_set {
    use crate::config::{Config, RunSettings};
    use serde_json::Value;

    pub struct Case {
        pub say: String,
        pub busy: Option<String>,
        pub want: String,
        pub web: bool,
        pub about_pano: bool,
        pub answer_has: Vec<String>,
    }

    pub fn load() -> Vec<Case> {
        let v: Value = serde_json::from_str(include_str!("../tests/questions.json")).expect("questions.json is JSON");
        let strings = |x: &Value| x.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect();
        v["cases"]
            .as_array()
            .expect("cases")
            .iter()
            .map(|c| Case {
                say: c["say"].as_str().expect("say").to_string(),
                busy: c["busy"].as_str().map(String::from),
                want: c["want"].as_str().expect("want").to_string(),
                web: c["web"].as_bool().unwrap_or(false),
                about_pano: c["about_pano"].as_bool().unwrap_or(false),
                answer_has: strings(&c["answer_has"]),
            })
            .collect()
    }

    /// Projord's AI, when this copy is signed in.
    pub fn services() -> Vec<RunSettings> {
        let cfg = Config::load();
        if cfg.connected() {
            vec![cfg.run_settings()]
        } else {
            Vec::new()
        }
    }

    #[test]
    fn the_set_is_well_formed() {
        let cases = load();
        assert!((45..=60).contains(&cases.len()), "{} cases", cases.len());
        for c in &cases {
            assert!(matches!(c.want.as_str(), "question" | "command" | "chat" | "ignore"), "{}", c.say);
            assert!(c.want == "question" || !(c.web || c.about_pano || !c.answer_has.is_empty()), "{}", c.say);
        }
        assert!(cases.iter().filter(|c| c.web).count() >= 10);
        assert!(cases.iter().filter(|c| c.about_pano).count() >= 4);
    }

    /// Answers every question in the set with each connected service, and prints accuracy (on the
    /// cases with checked answers) and time to answer. Costs a few cents a run.
    /// `cargo test --profile quick question_set_answers -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn question_set_answers() {
        let cases: Vec<Case> = load().into_iter().filter(|c| c.want == "question").collect();
        let services = services();
        assert!(!services.is_empty(), "not signed in to a Projord account");
        let mut report = String::new();
        for s in &services {
            let (mut right, mut checked, mut errors) = (0, 0, 0);
            let mut times = Vec::new();
            for c in &cases {
                let q = super::Question { text: c.say.clone(), web: c.web, about_pano: c.about_pano, context: vec![] };
                let t = std::time::Instant::now();
                let r = super::answer(s, &q);
                let ms = t.elapsed().as_millis();
                times.push(ms);
                match r {
                    Ok(a) => {
                        let lower = a.to_lowercase();
                        let ok = c.answer_has.iter().any(|w| lower.contains(&w.to_lowercase()));
                        if !c.answer_has.is_empty() {
                            checked += 1;
                            right += ok as usize;
                        }
                        let mark = if c.answer_has.is_empty() { " " } else if ok { "+" } else { "x" };
                        println!("{mark} {ms:>6} ms  {} -> {a}", c.say);
                    }
                    Err(e) => {
                        errors += 1;
                        println!("! {ms:>6} ms  {} -> error: {e:#}", c.say);
                    }
                }
            }
            times.sort();
            let med = times.get(times.len() / 2).copied().unwrap_or(0);
            let p90 = times.get(times.len() * 9 / 10).copied().unwrap_or(0);
            report.push_str(&format!(
                "{}: right {right}/{checked} checked answers, errors {errors}, median {med} ms, slowest-10% {p90} ms\n",
                s.model
            ));
            assert_eq!(errors, 0, "{} failed to answer some questions", s.model);
        }
        println!("\n{report}");
    }

    /// The web questions: those in questions.json and the checked ones in search-questions.json.
    pub fn web_cases() -> Vec<Case> {
        let extra: Value = serde_json::from_str(include_str!("../tests/search-questions.json")).expect("search-questions.json is JSON");
        let strings = |x: &Value| x.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect();
        let mut cases: Vec<Case> = load().into_iter().filter(|c| c.want == "question" && c.web).collect();
        cases.extend(extra["cases"].as_array().expect("cases").iter().map(|c| Case {
            say: c["say"].as_str().expect("say").to_string(),
            busy: None,
            want: "question".into(),
            web: true,
            about_pano: false,
            answer_has: strings(&c["answer_has"]),
        }));
        cases
    }

    #[test]
    fn the_search_set_is_well_formed() {
        let cases = web_cases();
        assert!(cases.iter().filter(|c| !c.answer_has.is_empty()).count() >= 20);
        assert!(cases.iter().all(|c| c.web && c.say.len() > 8));
    }
}

/// `Panoram --follow-up-check [rounds]`: follow-up questions after something Pano said, through
/// the router and the answer, on Projord's AI. Each case runs with the recent conversation and, for the time it adds, without.
/// Prints what each was understood as, the answers, and median times.
pub fn follow_up_check(rounds: usize) -> Result<String> {
    use crate::config::Config;
    use std::fmt::Write as _;
    use std::time::Instant;
    let s = Config::load().run_settings();
    // (what was said before, the follow-up, words the answer should have, words it shouldn't)
    const CASES: &[(&[&str], &str, &[&str], &[&str])] = &[
        (
            &["Tell me about yourself.", "(Pano replied) I'm Pano, a voice assistant on your computer. I can open apps, click, type, scroll, fill spreadsheets and even play games."],
            "What type of games.",
            &["game"],
            &["you're playing", "you are playing", "tell me more about the game"],
        ),
        (
            &["What's the tallest building in the world?", "(Pano replied) It's the Burj Khalifa in Dubai, at 828 metres."],
            "Why is it so tall?",
            &["burj", "dubai"],
            &[],
        ),
        (
            &["What's the capital of Australia?", "(Pano replied) Canberra."],
            "And New Zealand?",
            &["wellington"],
            &[],
        ),
    ];
    let mut out = String::new();
    let _ = writeln!(out, "{}", s.model);
    // [with, without] -> times in ms
    let (mut route_ms, mut answer_ms): ([Vec<f64>; 2], [Vec<f64>; 2]) = Default::default();
    let mut same_ms: Vec<f64> = Vec::new();
    let mut right = 0;
    let mut total = 0;
    for _ in 0..rounds.max(1) {
        for (before, said, want, not) in CASES {
            for with in [true, false] {
                let recent: Vec<String> = if with { before.iter().map(|x| x.to_string()).collect() } else { vec![] };
                let t = Instant::now();
                let intent = crate::router::classify(&s, &recent, &[], said, None, None)?;
                let k = if with { 0 } else { 1 };
                route_ms[k].push(t.elapsed().as_secs_f64() * 1000.0);
                let mut q = match &intent {
                    crate::router::Intent::Question(q) => q.clone(),
                    other => {
                        let _ = writeln!(out, "  {} {said:?}: understood as {other:?}", if with { "with   " } else { "without" });
                        if with {
                            total += 1;
                        }
                        continue;
                    }
                };
                q.context = crate::conversation::for_answer(&recent);
                let t = Instant::now();
                let a = answer(&s, &q)?;
                answer_ms[k].push(t.elapsed().as_secs_f64() * 1000.0);
                if with {
                    // The same question without the conversation, for the time it adds.
                    let bare = Question { context: Vec::new(), ..q.clone() };
                    let t = Instant::now();
                    answer(&s, &bare)?;
                    same_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                let lower = a.to_lowercase();
                let ok = want.iter().any(|w| lower.contains(w)) && !not.iter().any(|w| lower.contains(w));
                if with {
                    total += 1;
                    right += ok as usize;
                }
                let _ = writeln!(
                    out,
                    "  {} {} {said:?} -> asked {:?} (about Pano: {}) -> {a}",
                    if with { "with   " } else { "without" },
                    if !with { " " } else if ok { "+" } else { "x" },
                    q.text,
                    q.about_pano
                );
            }
        }
    }
    let med = |v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.total_cmp(b));
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    let _ = writeln!(out, "\nRight with the conversation: {right} of {total}.");
    let _ = writeln!(out, "The same questions answered without it: median {:.0} ms.", med(&mut same_ms));
    let _ = writeln!(
        out,
        "Median times: router {:.0} ms with, {:.0} ms without; answer {:.0} ms with, {:.0} ms without.",
        med(&mut route_ms[0]),
        med(&mut route_ms[1]),
        med(&mut answer_ms[0]),
        med(&mut answer_ms[1])
    );
    Ok(out)
}

/// The web questions with what a right answer contains (any one word, case ignored): those in
/// tests/questions.json and the checked ones in tests/search-questions.json.
fn web_set() -> Vec<(String, Vec<String>)> {
    let strings = |x: &Value| x.as_array().into_iter().flatten().filter_map(|s| s.as_str().map(String::from)).collect::<Vec<_>>();
    let mut out = Vec::new();
    for (file, all_web) in [(include_str!("../tests/questions.json"), false), (include_str!("../tests/search-questions.json"), true)] {
        let v: Value = serde_json::from_str(file).unwrap_or_default();
        for c in v["cases"].as_array().into_iter().flatten() {
            if all_web || (c["want"] == "question" && c["web"] == true) {
                out.push((c["say"].as_str().unwrap_or_default().to_string(), strings(&c["answer_has"])));
            }
        }
    }
    out
}

/// `Panoram --search-check`: every web question ([`web_set`]) through Projord's search and
/// Projord's AI, signed in, as Pano answers them. Prints each answer, how many checked answers are
/// right, how many searches failed, and the times. About 36 searches and answers.
pub fn search_check() -> Result<String> {
    use std::fmt::Write as _;
    let cfg = crate::config::Config::load();
    if !cfg.terms_confirmed() {
        bail!("{}", crate::gate::WAITING);
    }
    // As at start (agreement::check_at_start): Projord confirmed this copy's agreement.
    crate::agreement::set_confirmed(true);
    let s = cfg.run_settings();
    let mut out = String::new();
    let (mut right, mut checked, mut no_web) = (0, 0, 0);
    let (mut search_ms, mut times) = (Vec::new(), Vec::new());
    for (say, has) in web_set() {
        let q = Question { text: say.clone(), web: true, about_pano: false, context: vec![] };
        let t = std::time::Instant::now();
        let found = found_for(&q)?;
        let searched = t.elapsed().as_millis();
        match &found {
            Some(_) => search_ms.push(searched),
            None => no_web += 1,
        }
        let (a, _, _) = answer_on_counted(&s, &q, found.as_ref())?;
        let ms = t.elapsed().as_millis();
        times.push(ms);
        let ok = has.iter().any(|w| a.to_lowercase().contains(&w.to_lowercase()));
        if !has.is_empty() {
            checked += 1;
            right += ok as usize;
        }
        let mark = if has.is_empty() { " " } else if ok { "+" } else { "x" };
        let _ = writeln!(out, "{mark} {searched:>5} / {ms:>5} ms  {say} -> {a}");
    }
    let med = |v: &mut Vec<u128>| {
        v.sort();
        (v.get(v.len() / 2).copied().unwrap_or(0), v.get(v.len() * 9 / 10).copied().unwrap_or(0))
    };
    let ((sm, s90), (am, a90)) = (med(&mut search_ms), med(&mut times));
    let _ = writeln!(
        out,
        "\nRight {right} of {checked} checked answers; searches that failed {no_web}. Search median {sm} ms \
(slowest tenth {s90} ms); whole answer median {am} ms (slowest tenth {a90} ms)."
    );
    Ok(out)
}

