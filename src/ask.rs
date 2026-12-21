//! Answering questions (plan part A1): one call to the fast model, with no screenshot and no
//! agent loop. When the question needs live facts (`web`), the request turns on the service's own
//! search: Claude's web search tool, OpenAI's `web_search`, Gemini's Google Search grounding or
//! OpenRouter's web plugin. A local model searches through Projord's search when the person is
//! signed in to Projord (part A2, search.rs); otherwise it answers from what it knows and says so.
//! The answer is shown in the bar and spoken, so it's short and tidied into plain sentences, and
//! names its source in words when it came from a search.

use crate::config::{Provider, RunSettings};
use crate::llm;
use anyhow::{bail, Result};
use serde_json::{json, Value};

/// A question the router found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// The question, with mishearings fixed.
    pub text: String,
    /// Needs live or recent facts: use the service's web search.
    pub web: bool,
    /// About Panoram itself: answer from about::facts().
    pub about_pano: bool,
}

/// Added to a local model's answer when the question needed the web.
const NO_WEB: &str = "I couldn't check the web, so this may be out of date.";

/// The answer to show and say, or an error to show. See [`answer_stream`].
pub fn answer(s: &RunSettings, q: &Question) -> Result<String> {
    answer_stream(s, q, &mut |_| {})
}

/// The answer, streamed: `on_text` gets each new piece of it as it's written, in order (raw:
/// [`speakable`] turns a finished sentence into plain words to say). Returns the whole answer,
/// tidied, once it's done. This is where the voice (part N) plugs in, to start speaking the first
/// sentence while the rest is still coming.
///
/// On Projord's AI an everyday request (a hard one when it searches the web), from the first of its models to start answering; a slow
/// one has the next started beside it, and one that breaks partway is carried on by the next
/// without a break (stream.rs). With today's usage gone and a model on this computer loaded,
/// that model answers instead (it isn't counted). With the person's own key, the same streaming
/// from their service; OpenRouter and a model on this computer answer in one piece.
pub fn answer_stream(s: &RunSettings, q: &Question, on_text: &mut dyn FnMut(&str)) -> Result<String> {
    // Their own AI out or not answering for now, and signed in: Projord's AI answers.
    let fallback;
    let s = if crate::projord::falling_back(s) {
        fallback = crate::projord::fallback_settings(s);
        &fallback
    } else {
        s
    };
    if s.projord {
        if let (Some(_), Some(local)) = (crate::projord::out_now(), s.simple_local.as_deref()) {
            crate::logs::append("projord", "today's usage is out; the model on this computer answers");
            let a = answer_on(local, q)?;
            on_text(&a);
            return Ok(a);
        }
        // Projord's search, once it's measured better than the built-in one: the search starts at
        // once, and an everyday model answers from its lines. If it can't be done, the built-in
        // search answers as before.
        if q.web && crate::search::used_for(s) {
            match crate::search::search(&q.text) {
                Ok(found) => {
                    let level = crate::projord::question_level(false);
                    return stream_on(&crate::projord::chain(level), Some(crate::projord::first_word_wait(level)), q, Some(&found), on_text);
                }
                Err(e) if !crate::projord::fails_over(&e) => return Err(e),
                Err(e) => crate::logs::append("search", &format!("Projord's search failed, using the built-in search: {e:#}")),
            }
        }
        let level = crate::projord::question_level(q.web);
        return stream_on(&crate::projord::chain(level), Some(crate::projord::first_word_wait(level)), q, None, on_text);
    }
    // Signed in: Projord's AI behind their own, carrying on mid-answer if their key's service runs
    // out or stops answering (stream.rs); not signed in, their own twice.
    let behind = if crate::projord::can_fall_back(s) { crate::projord::chain(crate::projord::question_level(q.web)) } else { vec![s.clone()] };
    match s.provider {
        Provider::Anthropic | Provider::OpenAI | Provider::Gemini => {
            let chain: Vec<RunSettings> = std::iter::once(s.clone()).chain(behind).collect();
            stream_on(&chain, None, q, None, on_text)
        }
        Provider::OpenRouter | Provider::Local => {
            let a = crate::projord::own_first(s, |c| if c.projord { stream_on(&crate::projord::chain(crate::projord::question_level(q.web)), None, q, None, &mut |_| {}) } else { answer_on(c, q) })?;
            on_text(&a);
            Ok(a)
        }
    }
}

/// Plain words to say for a piece of a streamed answer (no markdown, links or citation marks).
#[allow(dead_code)] // For the voice (part N).
pub fn speakable(text: &str) -> String {
    tidy(text)
}

/// Told to a model carrying on from another's answer that broke partway.
fn carry_on(question: &str, so_far: &str) -> String {
    format!(
        "{question}\n\nYou already started answering this, and your answer so far is below. Carry on from exactly \
where it stops, mid-word if it stops mid-word. Don't repeat any of it: write only the rest.\n<answer_so_far>\n{so_far}\n</answer_so_far>"
    )
}

/// Streams the answer from the first model in `chain` that answers. With `found` (Projord's
/// search), the models answer from its lines with no search of their own.
fn stream_on(
    chain: &[RunSettings],
    wait: Option<std::time::Duration>,
    q: &Question,
    found: Option<&crate::search::Found>,
    on_text: &mut dyn FnMut(&str),
) -> Result<String> {
    let facts = if q.about_pano { crate::about::facts() } else { String::new() };
    let start = |i: usize, so_far: &str| -> crate::stream::Attempt {
        let s = &chain[i];
        let search = q.web && found.is_none();
        let system = with_results(system_prompt(&today(), q, q.web, &facts), found);
        let question = if so_far.is_empty() { q.text.clone() } else { carry_on(&q.text, so_far) };
        match request(s, &answer_model(s), &system, &question, search) {
            Ok(mut req) => {
                let url = crate::stream::streaming(s.provider, &req.url, &mut req.body);
                crate::stream::start(s.provider, url, req.headers, req.body)
            }
            Err(e) => {
                let (tx, rx) = crossbeam_channel::bounded(1);
                let _ = tx.send(crate::stream::Piece::Failed(e));
                crate::stream::Attempt { rx, cancel: Default::default() }
            }
        }
    };
    // From their own key to Projord's AI behind it (noted, and said once when it's out or not
    // answering); between Projord's models, as failover does.
    let can_switch = |i: usize, e: &anyhow::Error| {
        if i == 0 && !chain[0].projord && chain.len() > 1 && chain[1].projord {
            crate::projord::switch_to_projord(&chain[0], e);
        }
        crate::projord::fails_over(e)
    };
    let (i, done, text) = crate::stream::run(chain.len(), wait, crate::stream::STALL, &start, &can_switch, on_text)?;
    let (_, mut sources) = read(chain[i].provider, &done);
    if let Some(f) = found {
        sources = found_sources(f);
    }
    let mut a = tidy(&text);
    if a.is_empty() {
        bail!("the AI service sent back no answer");
    }
    if q.web {
        if let Some(name) = unnamed_source(&a, &sources) {
            a.push_str(&format!(" That's from {name}."));
        }
    }
    Ok(a)
}

fn answer_on(s: &RunSettings, q: &Question) -> Result<String> {
    let model = answer_model(s);
    // A model on this computer, signed in to Projord: Projord's search (part A2). Out of usage or
    // a failed search answers from what it knows, as before; out of usage says so first.
    let mut out_line = None;
    let found = if q.web && s.provider == Provider::Local && crate::search::used_for(s) {
        match crate::search::search(&q.text) {
            Ok(f) if !f.pages.is_empty() => Some(f),
            Ok(_) => None,
            Err(e) => {
                if crate::projord::is_out(&e) {
                    out_line = crate::projord::out_now();
                }
                crate::logs::append("search", &format!("no search for the local model: {e:#}"));
                None
            }
        }
    } else {
        None
    };
    let search = q.web && s.provider != Provider::Local;
    let facts = if q.about_pano { crate::about::facts() } else { String::new() };
    let system = with_results(system_prompt(&today(), q, search || found.is_some(), &facts), found.as_ref());
    let req = request(s, &model, &system, &q.text, search)?;
    let v = match send(s.provider, req) {
        // Through Projord, a sign-in the relay refused is refreshed once.
        Err(e) if s.projord && e.to_string().starts_with("HTTP 401") => {
            crate::account::drop_access_token();
            send(s.provider, request(s, &model, &system, &q.text, search)?)?
        }
        r => r?,
    };
    let (text, mut sources) = read(s.provider, &v);
    if let Some(f) = &found {
        sources = found_sources(f);
    }
    let mut a = tidy(&text);
    if a.is_empty() {
        bail!("the AI service sent back no answer");
    }
    if search || found.is_some() {
        if let Some(name) = unnamed_source(&a, &sources) {
            a.push_str(&format!(" That's from {name}."));
        }
    } else if q.web {
        a.push(' ');
        a.push_str(NO_WEB);
    }
    if let Some(line) = out_line {
        a = format!("{line} {a}");
    }
    Ok(a)
}

/// The pages Projord's search found, as sources to name.
fn found_sources(f: &crate::search::Found) -> Vec<Source> {
    f.sources().map(|(url, title)| Source { url: url.to_string(), title: title.to_string() }).collect()
}

/// The system prompt with Projord's search results added, when there are some.
fn with_results(mut system: String, found: Option<&crate::search::Found>) -> String {
    let Some(f) = found else { return system };
    // The built-in search line ("Search the web…") goes: these results are the search.
    if let Some(i) = system.find("\nSearch the web for anything recent") {
        let end = system[i + 1..].find('\n').map(|j| i + 1 + j).unwrap_or(system.len());
        system.replace_range(i..end, "");
    }
    system.push_str(
        "\n\nThese lines are from a web search done just now for this question. Answer from them, and say which \
site the answer came from in words, such as \"Reuters says\" or \"according to Wikipedia\". If they don't answer the \
question, say you couldn't find it.\n<search_results>\n",
    );
    system.push_str(&f.for_prompt());
    system.push_str("\n</search_results>");
    system
}

/// The fast model: Auto's quick-command model, or the service's fast one when the user picked an
/// action model. Locally, whatever model is loaded.
fn answer_model(s: &RunSettings) -> String {
    match (&s.fast_model, s.provider) {
        (_, Provider::Local) => s.agent_model.clone(),
        (Some(m), _) => m.clone(),
        (None, p) => p.fast_agent_model().to_string(),
    }
}

fn today() -> String {
    chrono::Local::now().format("%A, %B %-d, %Y").to_string()
}

fn system_prompt(today: &str, q: &Question, search: bool, facts: &str) -> String {
    let mut p = format!(
        "You are Pano, a voice assistant on the user's computer. Answer the question you're given. \
Your answer is shown in a small bar and read aloud, so write it the way you'd say it to someone: \
one or two short sentences in plain words, with no lists, headings, markdown, links or web addresses. \
For news, give two or three headlines, one short line each. Give the answer itself; don't tell the \
user to look it up. If you don't know, say so in one sentence.\nToday is {today}."
    );
    if search {
        p.push_str(
            "\nSearch the web for anything recent or likely to have changed. Name where the answer \
came from in words, such as \"Reuters says\" or \"according to Wikipedia\".",
        );
    } else if q.web {
        p.push_str("\nYou can't search the web right now: answer from what you know.");
    }
    if q.about_pano && !facts.trim().is_empty() {
        p.push_str(
            "\n\nThe question is about you, Pano, the voice assistant in the Panoram app. Answer \
from these facts. If they don't cover it, say you're not sure, and that projord.com/panoram has more.\n<facts>\n",
        );
        p.push_str(facts.trim());
        p.push_str("\n</facts>");
    }
    p
}

/// One request, ready to send.
#[derive(Debug)]
struct Request {
    url: String,
    headers: Vec<(String, String)>,
    body: Value,
}

fn request(s: &RunSettings, model: &str, system: &str, question: &str, search: bool) -> Result<Request> {
    Ok(match s.provider {
        Provider::Anthropic => {
            let mut body = json!({
                "model": model,
                "max_tokens": 2048,
                "system": system,
                "output_config": { "effort": "low" },
                "messages": [{ "role": "user", "content": question }],
            });
            if search {
                body["tools"] = json!([{ "type": "web_search_20260318", "name": "web_search", "max_uses": 3 }]);
            }
            let (url, headers) = llm::anthropic_endpoint(s, None)?;
            Request { url, headers, body }
        }
        Provider::OpenAI => {
            let mut body = json!({
                "model": model,
                "instructions": system,
                "input": question,
                "reasoning": { "effort": "low" },
            });
            if search {
                body["tools"] = json!([{ "type": "web_search" }]);
            }
            let (url, headers) = llm::openai_endpoint(s)?;
            Request { url, headers, body }
        }
        Provider::Gemini => {
            let mut body = json!({
                "systemInstruction": { "parts": [{ "text": system }] },
                "contents": [{ "role": "user", "parts": [{ "text": question }] }],
                "generationConfig": { "thinkingConfig": { "thinkingLevel": "low" } },
            });
            if search {
                body["tools"] = json!([{ "google_search": {} }]);
            }
            // Google with the person's key, or Projord's relay with their sign-in.
            let (url, headers) = llm::gemini_endpoint(s, model)?;
            Request { url, headers, body }
        }
        Provider::OpenRouter | Provider::Local => {
            let mut body = json!({
                "model": model,
                "max_tokens": 1024,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": question },
                ],
            });
            llm::local_extras(s, &mut body);
            if search && s.provider == Provider::OpenRouter {
                body["plugins"] = json!([{ "id": "web", "max_results": 3 }]);
            }
            Request { url: llm::chat_url(&s.base_url), headers: llm::compat_headers(s), body }
        }
    })
}

/// Sends the request. If the service refuses the thinking setting as a bad request (a model that
/// doesn't take it), sends it again without. Claude's search can pause a long turn
/// (`pause_turn`): the turn is handed back so it carries on, a few times at most.
fn send(provider: Provider, mut req: Request) -> Result<Value> {
    let post = |req: &Request| {
        let refs: Vec<(&str, &str)> = req.headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        llm::post_json(&req.url, &refs, &req.body)
    };
    let field = match provider {
        Provider::Anthropic => "output_config",
        Provider::OpenAI => "reasoning",
        Provider::Gemini => "generationConfig",
        Provider::OpenRouter | Provider::Local => "",
    };
    let mut v = match post(&req) {
        Err(e) if !field.is_empty() && e.to_string().starts_with("HTTP 400") && req.body.get(field).is_some() => {
            if let Some(o) = req.body.as_object_mut() {
                o.remove(field);
            }
            post(&req)?
        }
        r => r?,
    };
    if provider == Provider::Anthropic {
        for _ in 0..3 {
            if v["stop_reason"] != "pause_turn" {
                break;
            }
            let so_far = v["content"].clone();
            if let Some(m) = req.body["messages"].as_array_mut() {
                m.push(json!({ "role": "assistant", "content": so_far }));
            }
            v = post(&req)?;
        }
    }
    Ok(v)
}

/// A page the answer drew on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Source {
    url: String,
    title: String,
}

/// The answer's text and the pages it cited, in each service's format.
fn read(provider: Provider, v: &Value) -> (String, Vec<Source>) {
    let mut sources = Vec::new();
    let mut add = |url: &Value, title: &Value| {
        let s = Source {
            url: url.as_str().unwrap_or("").to_string(),
            title: title.as_str().unwrap_or("").to_string(),
        };
        if !(s.url.is_empty() && s.title.is_empty()) && !sources.contains(&s) {
            sources.push(s);
        }
    };
    let text = match provider {
        Provider::Anthropic => {
            for b in v["content"].as_array().into_iter().flatten() {
                for c in b["citations"].as_array().into_iter().flatten() {
                    add(&c["url"], &c["title"]);
                }
            }
            llm::anthropic_text(v)
        }
        Provider::OpenAI => {
            for item in v["output"].as_array().into_iter().flatten() {
                for c in item["content"].as_array().into_iter().flatten() {
                    for a in c["annotations"].as_array().into_iter().flatten() {
                        if a["type"] == "url_citation" {
                            add(&a["url"], &a["title"]);
                        }
                    }
                }
            }
            llm::openai_text(v)
        }
        Provider::Gemini => {
            let chunks = &v["candidates"][0]["groundingMetadata"]["groundingChunks"];
            for c in chunks.as_array().into_iter().flatten() {
                add(&c["web"]["uri"], &c["web"]["title"]);
            }
            llm::gemini_text(v)
        }
        Provider::OpenRouter | Provider::Local => {
            for a in v["choices"][0]["message"]["annotations"].as_array().into_iter().flatten() {
                add(&a["url_citation"]["url"], &a["url_citation"]["title"]);
            }
            llm::chat_text(v)
        }
    };
    (text, sources)
}

/// A source's name as words: "Reuters", "Wikipedia", "BBC". From the address, or from the title
/// when the address is a redirect (Gemini's titles are the site's domain).
fn source_name(s: &Source) -> Option<String> {
    let host = |u: &str| -> String {
        let rest = u.split("://").nth(1).unwrap_or(u);
        rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase()
    };
    let mut h = host(&s.url);
    if h.is_empty() || h.contains("vertexaisearch") || h.contains("googleapis") {
        let t = s.title.trim().to_lowercase();
        if t.contains('.') && !t.contains(' ') {
            h = host(&t);
        } else if !t.is_empty() && h.is_empty() {
            return Some(s.title.trim().to_string());
        } else {
            return None;
        }
    }
    let parts: Vec<&str> = h.split('.').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return None;
    }
    // "bbc.co.uk", "abc.net.au": the name is before the two-part ending.
    let n = parts.len();
    let second_level = matches!(parts[n - 2], "co" | "com" | "net" | "org" | "gov" | "ac");
    let label = if second_level && n >= 3 { parts[n - 3] } else { parts[n - 2] };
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

    fn settings(p: Provider) -> RunSettings {
        RunSettings {
            provider: p,
            api_key: "k".into(),
            base_url: match p {
                Provider::OpenRouter => "https://openrouter.ai/api/v1".into(),
                Provider::Local => "http://localhost:11434/v1".into(),
                _ => String::new(),
            },
            agent_model: "strong".into(),
            fast_model: Some("fast".into()),
            router_model: "router".into(),
            projord: false,
            simple_local: None,
        }
    }

    #[test]
    fn each_service_uses_its_own_search() {
        let r = request(&settings(Provider::Anthropic), "fast", "sys", "q", true).unwrap();
        assert_eq!(r.url, llm::ANTHROPIC_URL);
        assert_eq!(r.body["tools"][0]["type"], "web_search_20260318");
        assert_eq!(r.body["tools"][0]["name"], "web_search");
        assert_eq!(r.body["system"], "sys");
        assert_eq!(r.body["messages"][0]["content"], "q");

        let r = request(&settings(Provider::OpenAI), "fast", "sys", "q", true).unwrap();
        assert_eq!(r.url, llm::OPENAI_URL);
        assert_eq!(r.body["tools"][0]["type"], "web_search");
        assert_eq!(r.body["instructions"], "sys");

        let r = request(&settings(Provider::Gemini), "fast", "sys", "q", true).unwrap();
        assert!(r.url.contains("models/fast:generateContent"));
        assert!(r.body["tools"][0]["google_search"].is_object());

        let r = request(&settings(Provider::OpenRouter), "fast", "sys", "q", true).unwrap();
        assert_eq!(r.url, "https://openrouter.ai/api/v1/chat/completions");
        assert_eq!(r.body["plugins"][0]["id"], "web");
        assert_eq!(r.body["messages"][0]["role"], "system");
    }

    #[test]
    fn no_search_unless_asked() {
        for p in [Provider::Anthropic, Provider::OpenAI, Provider::Gemini, Provider::OpenRouter, Provider::Local] {
            let r = request(&settings(p), "m", "sys", "q", false).unwrap();
            assert!(r.body.get("tools").is_none() && r.body.get("plugins").is_none(), "{p:?}");
        }
        // A local server gets no plugins even if asked, and thinking is off.
        let r = request(&settings(Provider::Local), "m", "sys", "q", true).unwrap();
        assert!(r.body.get("plugins").is_none());
        assert_eq!(r.body["chat_template_kwargs"]["enable_thinking"], false);
    }

    #[test]
    fn picks_the_fast_model() {
        assert_eq!(answer_model(&settings(Provider::Anthropic)), "fast");
        let mut s = settings(Provider::OpenAI);
        s.fast_model = None;
        assert_eq!(answer_model(&s), Provider::OpenAI.fast_agent_model());
        assert_eq!(answer_model(&settings(Provider::Local)), "strong");
    }

    #[test]
    fn prompt_has_the_facts_and_the_search_line() {
        let q = Question { text: "what version are you".into(), web: false, about_pano: true };
        let p = system_prompt("Sunday, December 20, 2026", &q, false, "Version: 0.5.0");
        assert!(p.contains("Version: 0.5.0") && p.contains("December 20, 2026"));
        assert!(!p.contains("Search the web"));
        let q = Question { text: "news".into(), web: true, about_pano: false };
        assert!(system_prompt("d", &q, true, "").contains("Search the web"));
        assert!(system_prompt("d", &q, false, "").contains("can't search"));
        // Empty facts (part B not filled in yet) add nothing.
        let q = Question { text: "x".into(), web: false, about_pano: true };
        assert!(!system_prompt("d", &q, false, " ").contains("<facts>"));
    }

    #[test]
    fn reads_sources_from_each_service() {
        let v = json!({"content": [
            {"type": "server_tool_use"},
            {"type": "text", "text": "Reuters says it rained.", "citations": [{"url": "https://www.reuters.com/x", "title": "Rain"}]},
        ]});
        let (t, s) = read(Provider::Anthropic, &v);
        assert_eq!(t, "Reuters says it rained.");
        assert_eq!(source_name(&s[0]).as_deref(), Some("Reuters"));

        let v = json!({"output": [{"type": "message", "content": [{"type": "output_text", "text": "Hi",
            "annotations": [{"type": "url_citation", "url": "https://en.wikipedia.org/wiki/X", "title": "X"}]}]}]});
        let (t, s) = read(Provider::OpenAI, &v);
        assert_eq!(t, "Hi");
        assert_eq!(source_name(&s[0]).as_deref(), Some("Wikipedia"));

        let v = json!({"candidates": [{"content": {"parts": [{"text": "Hi"}]}, "groundingMetadata": {"groundingChunks": [
            {"web": {"uri": "https://vertexaisearch.cloud.google.com/grounding-api-redirect/abc", "title": "bbc.co.uk"}}]}}]});
        let (_, s) = read(Provider::Gemini, &v);
        assert_eq!(source_name(&s[0]).as_deref(), Some("the BBC"));

        let v = json!({"choices": [{"message": {"content": "Hi", "annotations": [
            {"type": "url_citation", "url_citation": {"url": "https://www.espn.com/nba", "title": "NBA"}}]}}]});
        let (_, s) = read(Provider::OpenRouter, &v);
        assert_eq!(source_name(&s[0]).as_deref(), Some("ESPN"));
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
        let q = Question { text: "who owns Hugging Face".into(), web: true, about_pano: false };
        let p = with_results(system_prompt("d", &q, true, ""), Some(&found));
        assert!(p.contains("<search_results>\n[1] wikipedia.org: Hugging Face\nIt is a privately held company.\n</search_results>"), "{p}");
        assert!(!p.contains("Search the web for anything recent"), "the results are the search: {p}");
        assert!(!p.contains("can't search"), "{p}");
        // With facts about Pano after the search line, those stay.
        let q = Question { text: "x".into(), web: true, about_pano: true };
        let p = with_results(system_prompt("d", &q, true, "Version: 1"), Some(&found));
        assert!(p.contains("Version: 1") && !p.contains("Search the web for"), "{p}");
        assert_eq!(with_results("s".into(), None), "s");
        // The source is named from the search's pages when the answer doesn't.
        assert_eq!(unnamed_source("It's privately held.", &found_sources(&found)).as_deref(), Some("Wikipedia"));
        // Projord's search sends no tools of the service's own.
        let r = request(&settings(Provider::OpenAI), "fast", &p, "q", false).unwrap();
        assert!(r.body.get("tools").is_none());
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
    use crate::config::{Config, Provider, RunSettings};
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

    /// The services with a saved key (or Local with an address), limited to
    /// PANORAM_TEST_PROVIDER when it's set ("Anthropic", "OpenAI", "Gemini", "OpenRouter", "Local").
    pub fn services() -> Vec<RunSettings> {
        let cfg = Config::load();
        let only = std::env::var("PANORAM_TEST_PROVIDER").unwrap_or_default();
        let mut out = Vec::new();
        for p in [Provider::Anthropic, Provider::OpenAI, Provider::Gemini, Provider::OpenRouter, Provider::Local] {
            if !only.is_empty() && !format!("{p:?}").eq_ignore_ascii_case(&only) {
                continue;
            }
            let mut c = cfg.clone();
            c.provider = p;
            if c.connected() {
                out.push(c.run_settings());
            }
        }
        out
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
        assert!(!services.is_empty(), "no AI service connected");
        let mut report = String::new();
        for s in &services {
            let (mut right, mut checked, mut errors) = (0, 0, 0);
            let mut times = Vec::new();
            for c in &cases {
                let q = super::Question { text: c.say.clone(), web: c.web, about_pano: c.about_pano };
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
                        println!("{:?} {mark} {ms:>6} ms  {} -> {a}", s.provider, c.say);
                    }
                    Err(e) => {
                        errors += 1;
                        println!("{:?} ! {ms:>6} ms  {} -> error: {e:#}", s.provider, c.say);
                    }
                }
            }
            times.sort();
            let med = times.get(times.len() / 2).copied().unwrap_or(0);
            let p90 = times.get(times.len() * 9 / 10).copied().unwrap_or(0);
            report.push_str(&format!(
                "{:?}: right {right}/{checked} checked answers, errors {errors}, median {med} ms, slowest-10% {p90} ms\n",
                s.provider
            ));
            assert_eq!(errors, 0, "{:?} failed to answer some questions", s.provider);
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

    /// Part A2's gate: every web question through Projord's AI, with the AI companies' own search
    /// (A1) and then with Projord's search (A2), and prints accuracy on the checked answers, median
    /// and slowest-10% time to the whole answer, for each. Needs a Projord sign-in on this
    /// computer and the search service deployed. Counts against that account's usage.
    /// `cargo test --profile quick web_questions_a1_against_a2 -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn web_questions_a1_against_a2() {
        let cases = web_cases();
        let s = crate::projord::settings_for(crate::projord::route(crate::projord::Level::Hard));
        let mut report = String::new();
        for (name, how) in [("A1, built-in search", "own"), ("A2, Projord's search", "projord")] {
            std::env::set_var("PANORAM_SEARCH", how);
            let (mut right, mut checked, mut errors) = (0, 0, 0);
            let mut times = Vec::new();
            for c in &cases {
                let q = super::Question { text: c.say.clone(), web: true, about_pano: false };
                let t = std::time::Instant::now();
                let r = super::answer(&s, &q);
                let ms = t.elapsed().as_millis();
                times.push(ms);
                match r {
                    Ok(a) => {
                        let ok = c.answer_has.iter().any(|w| a.to_lowercase().contains(&w.to_lowercase()));
                        if !c.answer_has.is_empty() {
                            checked += 1;
                            right += ok as usize;
                        }
                        let mark = if c.answer_has.is_empty() { " " } else if ok { "+" } else { "x" };
                        println!("{name}: {mark} {ms:>6} ms  {} -> {a}", c.say);
                    }
                    Err(e) => {
                        errors += 1;
                        println!("{name}: ! {ms:>6} ms  {} -> error: {e:#}", c.say);
                    }
                }
            }
            times.sort();
            let med = times.get(times.len() / 2).copied().unwrap_or(0);
            let p90 = times.get(times.len() * 9 / 10).copied().unwrap_or(0);
            report.push_str(&format!("{name}: right {right}/{checked}, errors {errors}, median {med} ms, slowest-10% {p90} ms\n"));
        }
        std::env::remove_var("PANORAM_SEARCH");
        println!("\n{report}");
    }
}
