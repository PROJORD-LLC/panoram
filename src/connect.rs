//! Connecting an AI service by voice (plan part M, step 2), right after the terms.
//!
//! Pano lists the choices and you say one. Signing in to Projord opens Projord's sign-in page in
//! your browser, and the account comes back to Panoram by itself (account.rs `device_start`);
//! Projord's AI then answers, counted against the account's usage. For your own key, Pano opens the service's page for
//! making one in your browser; you copy it and say "I've copied my key", and Pano reads it from
//! the clipboard once, checks it with the service, and keeps it. For a model on this computer,
//! Pano finds the program running it, or offers to download the free model (free_model.rs). Nothing is typed or
//! clicked in Panoram.

use crate::config::Provider;
use anyhow::{bail, Result};
use std::sync::Mutex;
use std::time::Duration;

/// What was said, as a choice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Service(Provider),
    /// "My own AI", "my own key", without saying whose.
    OwnKey,
    /// "On this computer".
    Local,
}

/// Step 1 (owner, Dec 21, 2026): the Projord account first, as it's simpler, or their own AI.
/// Draft wording; the owner will refine it.
pub const ASK: &str = "To get started, sign in to your Projord account, or connect your own AI. Which would you like?";

/// Step 2, only after "my own AI": the services for a key, and the free model on this computer.
pub const OWN: &str = "You can connect a key from Anthropic, OpenAI, Google Gemini or OpenRouter, or use a free model on this computer. Which one?";

/// What the speech model is told to expect while choosing an AI (whisper::hint).
pub const HEAR: &str = "Sign in to Projord. My own AI. My own key. This computer. OpenAI. Anthropic. Claude. Google Gemini. OpenRouter. I've copied my key. Done. Never mind. Actually, I want a different one.";

/// Step 1, not understood.
pub const UNCLEAR: &str = "Sorry, I didn't catch that. Would you like to sign in to your Projord account, or connect your own AI?";

/// Step 2, not understood.
pub const UNCLEAR_OWN: &str = "Sorry, I didn't catch which one. You can pick Anthropic, OpenAI, Google Gemini or OpenRouter, or the free model on this computer.";

/// After answering a question at step 1: what's needed next.
pub const NEXT_CHOICE: &str = "Would you like to sign in to your Projord account, or connect your own AI?";

/// "Sign in", "log in to Projord", "my Projord account": signing in to Projord. Checked before
/// the other choices, as the small model on this computer doesn't know this one yet.
pub fn wants_sign_in(heard: &str) -> bool {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    has(&[
        "sign in", "sign me in", "sign into", "sign me into", "signing in", "log in", "log me in", "log into", "log me into", "login", "logging in", "sign on", "projord", "pro jord",
        "progord", "pro george", "progeorge", "projor", "pro jor", "my account",
    ])
}

/// "Try again", "let's try that again": back to signing in, after it timed out, was turned down or
/// couldn't reach Projord (those lines offer to try again).
pub fn wants_retry(heard: &str) -> bool {
    let w = words(heard);
    ["try again", "try it again", "try that again", "retry", "give it another go", "another try"]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

/// "Sign in to Projord" while Pano is running: both the signing in and Projord named, so
/// "sign in to the website" stays a task.
pub fn wants_projord_sign_in(heard: &str) -> bool {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    has(&["sign in", "sign me in", "log in", "log me in", "login", "sign into", "log into", "sign me into", "log me into"])
        && has(&["projord", "pro jord", "progord", "pro george", "progeorge", "projor", "pro jor"])
}

/// "The first one", "the second", "the last one": which choice, counted in the order the step
/// lists them. Step 1 (`own` false): sign in, then their own AI. Step 2: Anthropic, OpenAI,
/// Google Gemini, OpenRouter, then this computer. Read here, as the order depends on the step.
pub fn ordinal(heard: &str, own: bool) -> Option<&'static str> {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    let n = if has(&["last one", "the last", "last option"]) {
        usize::MAX
    } else if has(&["first one", "the first", "first option", "number one", "option one"]) {
        0
    } else if has(&["second one", "the second", "second option", "number two", "option two"]) {
        1
    } else if has(&["third one", "the third", "third option", "number three", "option three"]) {
        2
    } else if has(&["fourth one", "the fourth", "fourth option", "number four", "option four"]) {
        3
    } else if has(&["fifth one", "the fifth", "fifth option", "number five", "option five"]) {
        4
    } else {
        return None;
    };
    let order: &[&'static str] = if own { &["anthropic", "openai", "gemini", "openrouter", "local"] } else { &["sign_in", "own_ai"] };
    order.get(n.min(order.len() - 1)).copied()
}

fn words(heard: &str) -> String {
    let lower = heard.to_lowercase();
    let w: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    format!(" {} ", w.join(" "))
}

/// The choice in what was said, if any.
pub fn choice(heard: &str) -> Option<Choice> {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    let service = if has(&["openrouter", "open router"]) {
        Some(Provider::OpenRouter)
    } else if has(&["anthropic", "claude", "clod", "cloud key"])
        // However the speech model spells it: "antheropic", "anthropics", "anthro pic".
        || w.split_whitespace().any(|x| x.starts_with("anthro") || x.starts_with("anthero") || x.starts_with("antro"))
    {
        Some(Provider::Anthropic)
    } else if has(&["openai", "open ai", "chatgpt", "chat gpt", "gpt"]) {
        Some(Provider::OpenAI)
    } else if has(&["gemini", "google"]) {
        Some(Provider::Gemini)
    } else {
        None
    };
    if let Some(p) = service {
        return Some(Choice::Service(p));
    }
    if has(&["this computer", "my computer", "local", "locally", "ollama", "olama", "lm studio", "llama", "free", "offline"]) {
        return Some(Choice::Local);
    }
    if has(&["my own key", "own key", "a key", "my key", "api key", "my own", "own ai", "my ai", "use mine", "connect mine"]) {
        return Some(Choice::OwnKey);
    }
    None
}

/// What the set phrases below find in what was said, as a label from
/// projord-ai/training/understand/SPEC.md.
pub fn rules_label(heard: &str) -> Option<&'static str> {
    match choice(heard) {
        Some(Choice::Service(p)) => Some(match p {
            Provider::Anthropic => "anthropic",
            Provider::OpenAI => "openai",
            Provider::Gemini => "gemini",
            _ => "openrouter",
        }),
        Some(Choice::Local) => Some("local"),
        Some(Choice::OwnKey) => Some("own_ai"),
        None if wants_other(heard) => Some("other"),
        None if is_cancel(heard) => Some("cancel"),
        None if says_copied(heard) => Some("copied"),
        None if says_done(heard) => Some("done"),
        None => None,
    }
}

/// What was meant, with the small model on this computer (understand.rs) behind the phrases.
pub fn meant(heard: &str) -> Option<&'static str> {
    crate::understand::meant(crate::understand::Step::Connect, heard, rules_label(heard))
}

/// "What's an API key?", "is it free?".
pub const ABOUT_KEYS: &str = "A key is like a password that lets me use an AI service on your account. You make one on the service's website, and you pay them for what I use, usually a few cents at a time. Google Gemini has a free tier to start with. Your key is kept on this computer and only sent to that service.";

/// "What's Ollama?", "is the free one any good?".
pub const ABOUT_LOCAL: &str = "The free option runs a model right on your computer, so what it works on stays there. I can download it for you, or use one you already run in Ollama or LM Studio. It's slower and makes more mistakes than the online services, and it works best on a strong computer with a graphics card.";

/// "Actually, a different one" / "go back" / "change it": back to the choices, without naming one.
pub fn wants_other(heard: &str) -> bool {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    has(&[
        "different one", "another one", "other one", "a different", "something else", "go back", "change it", "change my mind",
        "changed my mind", "switch", "not that one", "wrong one", "start over", "other options", "the options", "what are my options",
        "what were the options", "which ones", "choose again", "pick again",
    ])
}

pub const OTHER: &str = "Sure. You can sign in to your Projord account, or connect your own AI. Which would you like?";


/// Said to anything else while waiting for a copied key: no AI is connected yet to answer it.
pub fn waiting_key_line(p: Provider) -> String {
    format!(
        "I can answer once an AI is connected. Copy your {} key from the page I opened, and let me know when you have it.",
        name(p)
    )
}


pub const CANCELLED: &str = "Okay, I'll leave the AI service as it is.";

/// "Never mind", "cancel", "stop": leaving connecting a service from settings.
pub fn is_cancel(heard: &str) -> bool {
    let w = words(heard);
    ["never mind", "nevermind", "cancel", "stop", "forget it", "not now", "leave it", "skip"]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

/// "Skip", "later", "not now": pausing setup at the AI step (owner, Dec 21, 2026). Setup can't be
/// skipped, since Pano needs an AI; Pano turns off and picks up at the same step next time.
pub fn wants_pause(heard: &str) -> bool {
    let w = words(heard);
    ["skip", "later", "not now", "not right now", "another time", "some other time", "not today", "pause"]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

/// Said when setup pauses, just before Pano turns off.
pub const PAUSED: &str = "Okay. We can finish this next time you turn me on.";

/// "I've copied my key", "done", "got it".
pub fn says_copied(heard: &str) -> bool {
    let w = words(heard);
    [
        "copied", "copy it", "got it", "done", "ready", "i have it", "i've got it", "pasted", "it's copied", "all set", "here it is",
        "here you go", "i've got the key", "i have the key", "got the key", "finished",
    ]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

/// "Done" after installing a model program.
/// "Approved", "I'm signed in", "done": they think the sign-in is finished, so check now.
pub fn says_signed_in(heard: &str) -> bool {
    let w = words(heard);
    [
        "approved", "approve", "approve it", "signed in", "logged in", "i m in", "im in", "i m signed", "done", "finished", "did it", "all set",
        "pressed it", "clicked it", "it worked", "ok", "okay",
    ]
    .iter()
    .any(|p| w.contains(&format!(" {p} ")))
}

/// They said they'd finished signing in, but Projord hasn't heard yet.
pub fn sign_in_not_yet(code: &str) -> (String, String) {
    let line = "Not yet. Sign in, and if it shows this code, press Approve.";
    with_code(line.to_string(), line.to_string(), code)
}

pub fn says_done(heard: &str) -> bool {
    let w = words(heard);
    ["done", "ready", "installed", "it's running", "try again", "check again", "okay", "ok"].iter().any(|p| w.contains(&format!(" {p} ")))
}

/// Said after opening a service's key page.
pub fn key_page_line(p: Provider) -> String {
    let tip = match p {
        Provider::Anthropic => "Add credits under Billing first: a Claude subscription doesn't include it.",
        Provider::OpenAI => "Add a payment method under Billing first: ChatGPT Plus doesn't include it.",
        Provider::Gemini => "There's a free tier to start with.",
        Provider::OpenRouter => "Add credits for the best models.",
        Provider::Local | Provider::Projord => "",
    };
    format!(
        "I've opened {}'s page for making a key in your browser. {tip} Copy the key, and let me know when you have it.",
        name(p)
    )
}

/// The service's name as said aloud.
pub fn name(p: Provider) -> &'static str {
    match p {
        Provider::Anthropic => "Anthropic",
        Provider::OpenAI => "OpenAI",
        Provider::Gemini => "Google",
        Provider::OpenRouter => "OpenRouter",
        Provider::Local => "this computer",
        Provider::Projord => "Projord",
    }
}

/// Whether text looks like a key for this service (before asking the service).
pub fn looks_like_key(p: Provider, key: &str) -> bool {
    let k = key.trim();
    if k.len() < 20 || k.len() > 300 || k.chars().any(char::is_whitespace) {
        return false;
    }
    match p {
        Provider::Anthropic => k.starts_with("sk-ant-"),
        Provider::OpenRouter => k.starts_with("sk-or-"),
        Provider::OpenAI => k.starts_with("sk-") && !k.starts_with("sk-ant-") && !k.starts_with("sk-or-"),
        Provider::Gemini => k.starts_with("AIza"),
        Provider::Local | Provider::Projord => false,
    }
}

/// Opens a page in the browser (a service's key page, or where to get a model program).
/// On Windows this asks the shell to open it in the default browser (ShellExecute), the same way a
/// link clicked anywhere else opens: `explorer <url>` doesn't reliably open a browser on Windows 11.
/// False when no browser took it (none installed, or none set as the default).
pub fn open_page(url: &str) -> bool {
    open_page_titled(url, None)
}

/// Projord's sign-in page. Opened again while a tab of it is already showing, no browser window
/// changes title, so the window showing Projord's page is the one brought forward.
pub fn open_sign_in_page(url: &str) -> bool {
    open_page_titled(url, Some("Projord"))
}

/// `title`: part of the page's title, to find its window by.
fn open_page_titled(url: &str, title: Option<&'static str>) -> bool {
    if !crate::input_gate::allowed() {
        return false;
    }
    // The bar keeps off the page for a while (uncover.rs).
    crate::uncover::page_opened();
    #[cfg(not(windows))]
    let _ = title;
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(url));
        let before = browser_windows();
        // SAFETY: both strings are NUL-terminated UTF-16 that live until the call returns.
        let done = unsafe {
            ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), target.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL)
        };
        // Above 32 means it opened. Otherwise (31: nothing set to open web pages) no browser will.
        if done as isize <= 32 {
            return false;
        }
        bring_browser_forward(before, title);
        true
    }
    #[cfg(not(windows))]
    {
        // Both hand the page over and return at once; they fail when nothing can open it.
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener).arg(url).status().is_ok_and(|s| s.success())
    }
}

/// When no browser opened the sign-in page: the address and code, for a phone or another computer.
pub fn no_browser_line(verify_url: &str, code: &str) -> (String, String) {
    let page = verify_url.split('?').next().unwrap_or(verify_url).trim_start_matches("https://").trim_start_matches("http://");
    let line = |p: &str| {
        format!("I couldn't open a browser. On your phone, go to {p} and enter this code.")
    };
    // The address said as it reads; the code shown under the words, as a connection's icon is.
    with_code(line(page), line(&page.replace('.', " dot ").replace('/', " slash ")), code)
}

/// A line shown with `code` in its box on its own row below, and said without it: Pano says
/// exactly the words it shows, and the code isn't one of them (overlay::code).
fn with_code(shown: String, said: String, code: &str) -> (String, String) {
    (format!("{shown}\n{}", crate::overlay::code(code)), said)
}

#[cfg(windows)]
const BROWSERS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "chromium", "iexplore", "waterfox", "librewolf"];

/// The browsers' windows, front first: (id, title).
#[cfg(windows)]
fn browser_windows() -> Vec<(u32, String)> {
    let Ok(all) = xcap::Window::all() else { return vec![] };
    all.into_iter()
        .filter(|w| {
            let app = w.app_name().unwrap_or_default().to_lowercase();
            let stem = std::path::Path::new(app.trim()).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            BROWSERS.iter().any(|b| stem == *b || stem.contains(b))
        })
        .filter_map(|w| Some((w.id().ok()?, w.title().unwrap_or_default())))
        .filter(|(_, t)| !t.trim().is_empty())
        .collect()
}

/// A page opened in a browser that's already running lands in a tab behind the window in front,
/// as Windows won't let the browser take the front itself: it looked as if nothing opened. Bring
/// forward the browser window that changed (a new window, or a new tab's title), or else the
/// front one, once the page has had a moment to load.
#[cfg(windows)]
fn bring_browser_forward(before: Vec<(u32, String)>, title: Option<&'static str>) {
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let until = start + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let now = browser_windows();
            if let Some((id, _)) = now.iter().find(|w| !before.contains(w)) {
                let _ = crate::desktop::raise(*id);
                return;
            }
            // The page was already open, so nothing changed: its window, once the browser has
            // had a moment to switch to the tab.
            if let Some(t) = title.filter(|_| start.elapsed() > std::time::Duration::from_millis(600)) {
                if let Some((id, _)) = now.iter().find(|(_, wt)| wt.contains(t)) {
                    let _ = crate::desktop::raise(*id);
                    return;
                }
            }
        }
        if let Some((id, _)) = browser_windows().first() {
            let _ = crate::desktop::raise(*id);
        }
    });
}

/// The text on the clipboard, once. Not logged anywhere.
pub fn clipboard_text() -> Option<String> {
    let t = arboard::Clipboard::new().ok()?.get_text().ok().map(|t| t.trim().to_string())?;
    // Whatever it is, it never reaches the log if it's a key.
    if looks_like_key(Provider::Anthropic, &t) || looks_like_key(Provider::OpenAI, &t) || looks_like_key(Provider::Gemini, &t) || looks_like_key(Provider::OpenRouter, &t) {
        crate::logs::hide(&t);
    }
    Some(t)
}

/// The key is saved: it comes off the clipboard, where any program could read it. Only if the
/// clipboard still holds that key (something copied since is left alone).
pub fn forget_copied_key(key: &str) {
    crate::logs::hide(key);
    let Ok(mut c) = arboard::Clipboard::new() else { return };
    if c.get_text().is_ok_and(|t| t.trim() == key.trim()) {
        let _ = c.clear();
    }
}

/// Asks the service whether the key works (by listing its models; OpenRouter: its key page).
pub fn check_key(p: Provider, key: &str) -> Result<()> {
    crate::agreement::require()?;
    if p == Provider::OpenRouter {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into();
        let res = agent
            .get(&format!("{}/key", crate::config::OPENROUTER_URL))
            .header("Authorization", &format!("Bearer {}", key.trim()))
            .call()?;
        if !res.status().is_success() {
            bail!("OpenRouter didn't accept the key ({})", res.status());
        }
        return Ok(());
    }
    crate::models::check(p, key.trim())
}

/// A connection made by voice, for the window to keep in config.json.
#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    Key(Provider, String),
    Local(String),
    /// Signed in to Projord (the sign-in itself is kept by account.rs).
    Projord,
}

static DELIVERED: Mutex<Option<Connection>> = Mutex::new(None);

pub fn deliver(c: Connection) {
    if let Ok(mut d) = DELIVERED.lock() {
        *d = Some(c);
    }
}

pub fn take_delivered() -> Option<Connection> {
    DELIVERED.lock().ok().and_then(|mut d| d.take())
}

/// Keeps a connection in the settings.
pub fn apply(cfg: &mut crate::config::Config, c: &Connection) {
    match c {
        Connection::Key(p, key) => {
            cfg.keys.insert(*p, key.trim().to_string());
            cfg.provider = *p;
        }
        Connection::Local(url) => {
            cfg.local_url = url.clone();
            cfg.provider = Provider::Local;
            // A server Panoram started (the free model, a model file it found, Ollama or LM
            // Studio): started again each time Panoram opens (local.rs).
            crate::local::remember(cfg, url);
        }
        // Projord's AI follows from being signed in with no AI of your own (config.rs).
        Connection::Projord => {}
    }
    cfg.chose_start = true;
}

/// Said (green) once connected.
pub fn connected_line(c: &Connection) -> String {
    match c {
        Connection::Key(p, _) => format!("Connected to {}.", crate::config::Provider::label(*p)),
        Connection::Local(_) => "Connected to the model on this computer.".to_string(),
        Connection::Projord => "You're signed in, so I'll use Projord's AI.".to_string(),
    }
}

// --- Lines for signing in to Projord ---------------------------------------------------------------

/// Said once the sign-in page is open. `code` as shown, `spoken` as said.
pub fn sign_in_page_line(code: &str) -> (String, String) {
    let line = "I've opened the sign-in page. Sign in, and if it shows this code, press Approve.";
    with_code(line.to_string(), line.to_string(), code)
}

/// "Open it again", "I closed the page", "where's the page": the sign-in page is opened again.
pub fn wants_page_again(heard: &str) -> bool {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    // words() splits at apostrophes: "can't" is "can t".
    has(&["again", "reopen", "re open", "closed it", "closed the", "lost it", "lost the", "can t find", "cannot find", "didn t open", "did not open", "where is", "where s"])
        && has(&["open", "page", "it", "tab", "browser", "sign in", "website", "site", "link"])
        && !has(&["code", "say", "repeat"])
}

pub const SIGN_IN_PAGE_AGAIN: &str = "Opened it again.";

/// Said to anything else while waiting for the sign-in.
pub fn waiting_sign_in_line(code: &str) -> (String, String) {
    let line = "Waiting for you to sign in with this code. I can open the page again, or we can connect another way.";
    with_code(line.to_string(), line.to_string(), code)
}

pub const SIGN_IN_EXPIRED: &str = "The sign-in page timed out. We can try again, or you can choose another way.";
pub const SIGN_IN_DENIED: &str = "The sign-in was turned down on the page. We can try again, or you can choose another way.";
pub const SIGN_IN_FAILED: &str = "I can't reach Projord to sign in right now. Try again in a moment, or choose another way.";
pub const SIGN_IN_CANCELLED: &str = "Okay, I won't sign in.";
pub const ALREADY_SIGNED_IN: &str = "You're already signed in to Projord.";
/// Signed in while your own AI is connected: it keeps answering (config.rs `without_own_ai`).
pub const SIGNED_IN_OWN_AI: &str = "You're signed in to Projord. I'll keep using your own AI.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_that_signing_in_is_done() {
        for s in ["Approved.", "I approved it", "I'm signed in", "I'm in.", "Done", "Logged in"] {
            assert!(says_signed_in(s), "{s}");
        }
        for s in ["Where's the page?", "Never mind", "What's the weather"] {
            assert!(!says_signed_in(s), "{s}");
        }
        let (shown, said) = sign_in_not_yet("WDJB-MJHT");
        assert_eq!(crate::overlay::without_codes(&shown), said);
    }

    #[test]
    fn no_browser_gives_the_address() {
        let (shown, said) = no_browser_line("https://accounts.projord.com/device?code=WDJB-MJHT", "WDJB-MJHT");
        assert!(shown.contains("go to accounts.projord.com/device and enter this code."), "{shown}");
        assert!(shown.ends_with(&format!("\n{}", crate::overlay::code("WDJB-MJHT"))), "{shown}");
        assert!(said.contains("accounts dot projord dot com slash device") && !said.contains("WDJB"), "{said}");
    }

    #[test]
    fn opens_the_sign_in_page_again() {
        for s in ["Can you open it again?", "Open the page again", "I closed the tab", "Where's the page?", "It didn't open.", "Reopen it"] {
            assert!(wants_page_again(s), "{s}");
        }
        for s in ["What's the code again?", "Say it again", "Never mind", "Okay", "I'm signing in now"] {
            assert!(!wants_page_again(s), "{s}");
        }
    }

    #[test]
    fn understands_the_choices() {
        assert_eq!(choice("Gemini."), Some(Choice::Service(Provider::Gemini)));
        assert_eq!(choice("My own Gemini key"), Some(Choice::Service(Provider::Gemini)));
        assert_eq!(choice("Let's use Claude."), Some(Choice::Service(Provider::Anthropic)));
        assert_eq!(choice("OpenAI please"), Some(Choice::Service(Provider::OpenAI)));
        assert_eq!(choice("Open router."), Some(Choice::Service(Provider::OpenRouter)));
        assert_eq!(choice("The one on this computer."), Some(Choice::Local));
        assert_eq!(choice("Ollama"), Some(Choice::Local));
        assert_eq!(choice("My own key."), Some(Choice::OwnKey));
        assert_eq!(choice("What's the weather?"), None);
        // Switching while on another service's page, however the speech model spells it.
        assert_eq!(choice("Can we actually do antheropic?"), Some(Choice::Service(Provider::Anthropic)));
        assert_eq!(choice("Anthropics, please."), Some(Choice::Service(Provider::Anthropic)));
        // A move is Pano's own control (engine.rs base_command), never a choice here.
        assert_eq!(rules_label("Can you move out of that way?"), None);
        assert!(crate::router::bar_command("Can you move out of that way?", true).is_some(), "a move");
    }

    #[test]
    fn hears_signing_in_first() {
        for t in ["Sign in.", "Sign me in to Projord", "Log in", "My ProJord account", "Use Projord's AI"] {
            assert!(wants_sign_in(t), "{t}");
        }
        for t in ["This computer.", "My own Gemini key", "Never mind"] {
            assert!(!wants_sign_in(t), "{t}");
        }
        assert!(wants_projord_sign_in("Sign in to Projord."));
        assert!(wants_projord_sign_in("Log me into my ProJord account"));
        assert!(!wants_projord_sign_in("Sign in to the website"));
        assert!(!wants_projord_sign_in("What's Projord?"));
        assert_eq!(ordinal("The first one.", false), Some("sign_in"));
        assert_eq!(ordinal("The second one.", false), Some("own_ai"));
        assert_eq!(ordinal("The last one", false), Some("own_ai"));
        assert_eq!(ordinal("The first one.", true), Some("anthropic"));
        assert_eq!(ordinal("The last one", true), Some("local"));
        assert_eq!(ordinal("Gemini", false), None);
        let a = crate::account::Agreement {
            documents: vec![
                crate::account::Document { id: "terms".into(), name: "Terms of Service".into(), url: "https://projord.com/terms".into(), version: "2".into() },
                crate::account::Document { id: "privacy".into(), name: "Privacy Policy".into(), url: "https://projord.com/privacy".into(), version: "3".into() },
            ],
            agree_url: None,
        };
        assert!(agreement_line(&a).starts_with("Projord has updated its Terms of Service and Privacy Policy."));
        assert_eq!(agreement_links(&a)[1], ("Privacy Policy", "https://projord.com/privacy"));
        let (shown, said) = sign_in_page_line("WDJB-MJHT");
        // Pano says exactly the words it shows; the code is shown in its box, not said.
        for (shown, said) in [(shown, said), waiting_sign_in_line("WDJB-MJHT")] {
            assert!(shown.contains(&crate::overlay::code("WDJB-MJHT")), "{shown}");
            assert_eq!(crate::overlay::without_codes(&shown), said);
        }
    }

    #[test]
    fn hears_when_the_key_is_copied() {
        assert!(says_copied("I've copied my key."));
        assert!(says_copied("Okay, got it."));
        assert!(says_copied("All set, here you go."));
        assert!(says_copied("I've got the key now"));
        assert!(wants_retry("Let's try that again."));
        assert!(!wants_retry("Gemini"));
        assert!(!wants_retry("What were the options again?"));
        assert!(!says_copied("Wait a second."));
    }

    #[test]
    fn checks_the_key_shape() {
        assert!(looks_like_key(Provider::Gemini, "AIzaSyA1234567890abcdefghijklmnop"));
        assert!(!looks_like_key(Provider::Gemini, "sk-ant-api03-1234567890abcdefghij"));
        assert!(looks_like_key(Provider::Anthropic, "sk-ant-api03-1234567890abcdefghij"));
        assert!(!looks_like_key(Provider::OpenAI, "sk-ant-api03-1234567890abcdefghij"));
        assert!(looks_like_key(Provider::OpenAI, "sk-proj-1234567890abcdefghijkl"));
        assert!(!looks_like_key(Provider::OpenAI, "hello there, this is not a key"));
    }
}

// --- Lines for agreeing again to Projord's updated pages ----------------------------------------------

/// Asked when Projord's Terms or Privacy Policy changed and need agreeing to again. The pages
/// themselves are the links in the bar.
pub fn agreement_line(a: &crate::account::Agreement) -> String {
    let names: Vec<String> = a.documents.iter().map(|d| d.name.clone()).collect();
    let names = match names.as_slice() {
        [] => "terms".to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!("Projord has updated its {names}. They're linked here. To keep using Projord's AI, say \u{201c}I agree\u{201d}. If you'd rather not, just tell me.")
}

pub const AGREED: &str = "Thanks, that's recorded.";
pub const AGREEMENT_DECLINED: &str = "Okay. I won't use Projord's AI until you agree. You can keep going with your own AI key or a model on this computer, or delete your Projord account at accounts.projord.com.";
pub const AGREEMENT_UNCLEAR: &str = "To keep using Projord's AI, say \u{201c}I agree\u{201d}. If you'd rather not, just tell me.";
pub const AGREEMENT_FAILED: &str = "I couldn't reach Projord to record that. Say \u{201c}I agree\u{201d} again in a moment.";

/// The pages as links for the bar (the only clickable words there).
pub fn agreement_links(a: &crate::account::Agreement) -> crate::ui_state::Links {
    let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    Box::leak(a.documents.iter().map(|d| (leak(&d.name), leak(&d.url))).collect::<Vec<_>>().into_boxed_slice())
}
