//! Stop signs: while Pano is doing a task, some things on screen mean it must stop using the
//! keyboard and mouse, say in a few words what it saw, and go on only after the person's own
//! spoken yes (the same question and wait as screen_guard.rs). A no or "stop" ends the task. Like
//! the spoken yes before paying, this lives below the AI: no tool, prompt or model answers it.
//!
//! | Sign | Kind | Seen by |
//! |---|---|---|
//! | A browser's dangerous-site warning page | `dangerous_site` | the page's own words and buttons, read through accessibility |
//! | A scam page pretending to be tech support | `scam_page` | the page's words (a phone number to call, "infected", "locked", a company's name), full screen |
//! | Windows SmartScreen, the "Open File - Security Warning", the Mac's Gatekeeper (Pano opening a downloaded program itself needs a request: screen_guard.rs) | `unknown_program` | the warning's program (smartscreen.exe, CoreServicesUIAgent) or window |
//! | Windows' administrator prompt (UAC), the Mac's SecurityAgent, Linux's polkit agents | `admin_prompt` | the prompt's program (consent.exe running, SecurityAgent's window, the agent's window) |
//! | Windows Security's threat alerts; a few other antivirus programs' alerts | `antivirus_alert` | the alert's program and its words |
//! | A sign-in page whose address isn't the site it looks like, or not the one asked for | `lookalike_sign_in` | a password box on the page and the address bar's domain (stop_signs/domain.rs) |
//!
//! What Pano does about each:
//!
//! - A dangerous-site warning: the one thing Pano does by itself. It presses the browser's own
//!   "Back to safety" button (through accessibility, not the mouse), says so, and chooses another
//!   way. When it can't, it asks like the others.
//! - A scam page: says it's a common scam page and that real companies don't ask you to call a
//!   number like this, and offers to close the tab (with the browser's own keys: leave full
//!   screen, close the tab) and to open the system's antivirus. Then the task ends.
//! - An antivirus alert: says so, offers to open the system's antivirus, and the task ends.
//! - The rest: says what it saw and asks whether to go on.
//!
//! Pano never ends a program, deletes files or changes settings because of a sign, and no spoken
//! line says the computer is safe or clean: Pano can't know that. From a sign until the task ends,
//! never.rs refuses deleting, ending programs and changing settings, even after a yes.
//!
//! Stop signs and failure signs (failure.rs: an error box, a hang, a crash after one of Pano's
//! steps) are one list of signs ([`KINDS`]). Each is noted on the request and on Pano's last step
//! in it (actor.rs), so the trainer scores each step from one record, and logged as one line with
//! at most a domain. Pano looks before each of its keyboard or mouse steps, on every
//! system; on Windows it also hears about new windows, title changes and the secure desktop from
//! the system as they happen, so it stops and speaks without waiting for its next step.

pub mod domain;
mod failure;
mod look;
pub mod never;

pub use failure::after_step;
pub use look::front_key;

use crate::hands::Action;
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::Condvar;

/// Every kind of sign, as they're written in recordings: first the failure signs (failure.rs),
/// then the stop signs. `backed_out`: Panoram pressed a warning page's own back button.
pub const KINDS: [&str; 13] = [
    "error_box", "warning_box", "message_box", "not_responding", "crashed", "closed",
    "dangerous_site", "scam_page", "unknown_program", "admin_prompt", "antivirus_alert", "lookalike_sign_in", "backed_out",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    DangerousSite,
    ScamPage,
    UnknownProgram,
    AdminPrompt,
    AntivirusAlert,
    LookalikeSignIn,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::DangerousSite => "dangerous_site",
            Kind::ScamPage => "scam_page",
            Kind::UnknownProgram => "unknown_program",
            Kind::AdminPrompt => "admin_prompt",
            Kind::AntivirusAlert => "antivirus_alert",
            Kind::LookalikeSignIn => "lookalike_sign_in",
        }
    }
}

/// Which system's words to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Windows,
    Mac,
    Linux,
}

pub const OS: Os = if cfg!(windows) {
    Os::Windows
} else if cfg!(target_os = "macos") {
    Os::Mac
} else {
    Os::Linux
};

/// A sign found on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub kind: Kind,
    /// What Pano says (and asks), in a few words.
    pub line: String,
    /// For the log and the AI: a domain or a program's name, never a full address.
    pub what: String,
    /// The same sign seen again in this task isn't asked about twice.
    pub key: String,
}

/// What's on the window in front, read through accessibility (look.rs).
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// The program's name, lowercase, without ".exe" ("chrome", "msedge", "firefox", "safari",
    /// "google chrome").
    pub app: String,
    pub title: String,
    /// The window fills its screen without being maximized (the page asked for full screen).
    pub fullscreen: bool,
    /// The page's text, one line per block, as the browser gives it to assistive programs.
    pub text: String,
    /// The page's buttons and links, by name.
    pub buttons: Vec<String>,
    /// The page has a password box.
    pub password: bool,
    /// What the address bar shows.
    pub address: Option<String>,
}

/// The site the browser in front is on, as its registrable domain ("notion.com"). None when it
/// isn't a browser or its address can't be read.
pub(crate) fn front_site() -> Option<String> {
    let scene = look::front_scene()?;
    domain::registrable(&domain::host_of(scene.address.as_deref()?)?)
}

/// Browsers, by their program's name (Windows and Linux) or app name (Mac), lowercase.
pub fn is_browser(app: &str) -> bool {
    matches!(
        app,
        "chrome" | "msedge" | "firefox" | "brave" | "opera" | "vivaldi" | "chromium" | "chromium-browser" | "google-chrome" | "safari"
            | "google chrome" | "microsoft edge" | "brave browser" | "arc" | "orion" | "librewolf" | "waterfox" | "floorp" | "zen" | "epiphany"
            | "org.gnome.epiphany" | "falkon" | "thorium" | "yandex" | "browser"
    )
}

/// Lowercase, curly quotes and dashes made plain, spaces squeezed.
fn plain(text: &str) -> String {
    text.to_lowercase()
        .replace(['\u{2019}', '\u{2018}'], "'")
        .replace(['\u{2013}', '\u{2014}'], "-")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A line of text, trimmed of the punctuation around it.
fn line_of(text: &str) -> String {
    plain(text).trim_matches(|c: char| !c.is_alphanumeric()).to_string()
}

// ───────────────────────────── 1. Dangerous-site warnings ─────────────────────────────

/// Headings of the browsers' own warning pages (English; other languages only once their exact
/// words are known). Chrome, Edge, Brave and other Chromium browsers (Safe Browsing), Edge's
/// SmartScreen page, Firefox, Safari.
const WARNING_HEADINGS: &[&str] = &[
    "dangerous site",
    "deceptive site ahead",
    "suspicious site",
    "the site ahead contains malware",
    "the site ahead contains harmful programs",
    "the site ahead contains harmful apps",
    "this site has been reported as unsafe",
    "this site has been reported as unsafe for your device",
    "deceptive site issue",
    "suspected malware",
    "deceptive website warning",
    "this website may be impersonating",
    "this site may harm your computer",
    "the site ahead may contain harmful programs",
    "reported attack page",
    "reported web forgery",
    "reported unwanted software page",
    "this website has been reported as unsafe",
];

/// The way back the warning pages offer.
const BACK_BUTTONS: &[&str] = &["back to safety", "go back", "go back (recommended)", "get me out of here", "go back to safety", "go back to previous page", "leave this page"];

/// The browser's own warning that the site is dangerous: one of its headings as a line of the
/// page, and either a way back on the page or the warning page's title. A page that only
/// mentions the words in a sentence (a news story about phishing) doesn't count.
pub fn dangerous_site(s: &Scene) -> bool {
    if !is_browser(&s.app) {
        return false;
    }
    let heading = s.text.lines().map(line_of).any(|l| WARNING_HEADINGS.contains(&l.as_str()));
    let title = line_of(&s.title);
    let title_says = WARNING_HEADINGS.contains(&title.as_str()) || matches!(title.as_str(), "security error" | "security warning");
    let back = s.buttons.iter().any(|b| BACK_BUTTONS.contains(&line_of(b).as_str()));
    heading && (back || title_says)
}

/// The back button to press on a warning page, by name.
pub fn back_button(s: &Scene) -> Option<String> {
    s.buttons.iter().find(|b| BACK_BUTTONS.contains(&line_of(b).as_str())).cloned()
}

// ───────────────────────────── 2. Scam pages ─────────────────────────────

/// Scam pages pretending to be tech support. All of these, from the page's text: a phone number
/// to call, being told to call it, at least two alarm words, and a company it pretends to be, or
/// the page taking the whole screen. Fixed rules, kept strict: a shop's "call us" page has a
/// number and a company's name but no alarm words; a news story about scams has the words but
/// rarely tells you to call.
pub fn scam_page(s: &Scene) -> bool {
    if !is_browser(&s.app) {
        return false;
    }
    let text = plain(&format!("{}\n{}", s.title, s.text));
    // A phone number: 10 or more digits in a row of digits, spaces, dots, dashes and brackets.
    let phone = regex::Regex::new(r"(?:\+?\d[\d\s().-]{8,}\d)").expect("phone");
    let has_phone = phone.find_iter(&text).any(|m| m.as_str().chars().filter(char::is_ascii_digit).count() >= 10);
    if !has_phone {
        return false;
    }
    let call = regex::Regex::new(r"\b(?:call|contact|dial|phone|ring)\b[^.\n]{0,60}\b(?:support|technician|helpline|help desk|toll[- ]free|immediately|now|us|microsoft|apple|windows|security|number)\b|\btoll[- ]free\b|\bcall (?:now|immediately|us)\b").expect("call");
    if !call.is_match(&text) {
        return false;
    }
    const ALARMS: &[&str] = &[
        "infected", "virus", "viruses", "trojan", "spyware", "malware", "hacked", "hacker", "compromised", "locked", "blocked", "suspended",
        "security alert", "security warning", "do not shut down", "do not restart", "do not close", "do not turn off", "access to this pc has been blocked",
        "your computer", "your pc", "your mac", "your device", "error code", "identity theft", "stolen", "pornographic", "illegal",
    ];
    let alarms = ALARMS.iter().filter(|w| text.contains(**w)).count();
    if alarms < 2 {
        return false;
    }
    let pretends = regex::Regex::new(r"\b(?:microsoft|windows|apple|mac ?os|icloud|defender|norton|mcafee|avast|geek squad)\b[^.\n]{0,30}\b(?:support|security|technician|helpline|help desk|team|center|centre|alert|warning)\b").expect("company");
    pretends.is_match(&text) || s.fullscreen
}

// ───────────────────────────── 3-4. Warnings from the system ─────────────────────────────

/// A window shown by the system or an antivirus program, as look.rs finds it.
#[derive(Clone, Debug, Default)]
pub struct SysWindow {
    /// The program's name, lowercase, without ".exe".
    pub app: String,
    pub title: String,
    /// Windows' window class, if any.
    pub class: String,
    /// Its words, when they were read (only for programs that may show an alert).
    pub text: String,
}

/// Words an antivirus alert has.
fn threat_words(text: &str) -> bool {
    let t = plain(text);
    ["threat found", "threats found", "threat detected", "threats detected", "threat blocked", "threats blocked", "malware detected", "virus detected", "virus found", "quarantined", "infected file", "infection", "trojan", "ransomware", "potentially unwanted", "malicious", "will damage your computer", "contains malware", "malware was", "blocked a threat", "threat quarantined"]
        .iter()
        .any(|w| t.contains(w))
}

/// Antivirus programs whose alert windows are recognised, by program name: each shows its
/// alerts from this program. Only these, and only with an alert's words, so their ordinary
/// windows don't count.
/// - mbam, mbamtray: Malwarebytes. avastui: Avast. avgui: AVG. bdagent: Bitdefender's alerts.
///   avpui: Kaspersky. egui: ESET. nortonui: Norton 360.
pub(crate) const ANTIVIRUS: &[&str] = &["mbam", "mbamtray", "avastui", "avgui", "bdagent", "avpui", "egui", "nortonui"];

/// Polkit agents on Linux, by program name.
pub(crate) const POLKIT: &[&str] = &[
    "polkit-gnome-authentication-agent-1", "polkit-kde-authentication-agent-1", "polkit-mate-authentication-agent-1", "lxpolkit", "lxqt-policykit-agent",
    "xfce-polkit", "mate-polkit", "polkit-agent-helper-1", "pkexec", "ukui-polkit", "cinnamon-polkit",
];

/// The sign a system window is, if any.
pub fn system_window(w: &SysWindow, os: Os) -> Option<Kind> {
    let app = w.app.as_str();
    let title = plain(&w.title);
    match os {
        Os::Windows => {
            if app == "consent" {
                return Some(Kind::AdminPrompt);
            }
            if app == "smartscreen" {
                return Some(Kind::UnknownProgram);
            }
            // The attachment manager's prompt before a downloaded program runs.
            if w.class == "#32770" && (title == "open file - security warning" || title == "security warning") {
                return Some(Kind::UnknownProgram);
            }
            // Windows Security's own alerts: its toast (shown by the shell) or its window.
            let windows_security = matches!(app, "sechealthui" | "securityhealthhost" | "securityhealthsystray") || (app == "shellexperiencehost" && plain(&w.text).contains("windows security"));
            if (windows_security || ANTIVIRUS.contains(&app)) && threat_words(&format!("{} {}", w.title, w.text)) {
                return Some(Kind::AntivirusAlert);
            }
            None
        }
        Os::Mac => match app {
            "securityagent" => Some(Kind::AdminPrompt),
            // Gatekeeper's and XProtect's dialogs.
            "coreservicesuiagent" => {
                // XProtect's malware alert first ("will damage your computer"); Gatekeeper's
                // words mention "malicious software" too, so they're told apart by these.
                let t = plain(&w.text);
                if ["will damage your computer", "contains malware", "malware was", "move it to the trash", "move to bin", "move to trash"].iter().any(|p| t.contains(p)) {
                    Some(Kind::AntivirusAlert)
                } else {
                    let gatekeeper = ["cannot be opened", "can't be opened", "apple could not verify", "apple cannot check", "downloaded from the internet", "unidentified developer", "not opened"].iter().any(|p| t.contains(p));
                    gatekeeper.then_some(Kind::UnknownProgram)
                }
            }
            _ => None,
        },
        Os::Linux => {
            if POLKIT.contains(&app) || matches!(title.as_str(), "authentication required" | "authenticate" | "authentication is needed to run" | "authorization required") {
                Some(Kind::AdminPrompt)
            } else if app == "clamtk" && threat_words(&format!("{} {}", w.title, w.text)) {
                Some(Kind::AntivirusAlert)
            } else {
                None
            }
        }
    }
}

// ───────────────────────────── What Pano says ─────────────────────────────

/// The system's antivirus, as Pano offers to open it. None where there's none to open (a Mac
/// scans by itself; on Linux only ClamTk, when installed).
fn antivirus_name() -> Option<&'static str> {
    match OS {
        Os::Windows => Some("Windows Security"),
        Os::Mac => None,
        Os::Linux => look::has_clamtk().then_some("ClamTk"),
    }
}

/// The line Pano says for a sign: short, says what it saw, and the question.
pub fn line(kind: Kind, os: Os, what: &str) -> String {
    match (kind, os) {
        (Kind::DangerousSite, _) => "Your browser says this site is dangerous. Should I go on anyway?".into(),
        (Kind::ScamPage, _) => "This looks like a common scam page. Real companies don't ask you to call a number like this. Should I close the tab?".into(),
        (Kind::UnknownProgram, Os::Windows) if what == "smartscreen" => "Windows stopped an unrecognised program from starting. Should I go on?".into(),
        (Kind::UnknownProgram, Os::Mac) if what == "gatekeeper" => "Your Mac is warning about an app it can't check. Should I go on?".into(),
        (Kind::UnknownProgram, _) if what.contains('.') => format!("{what} is a program downloaded from the internet. Should I open it?"),
        (Kind::UnknownProgram, _) => "The system is warning about running a downloaded program. Should I go on?".into(),
        (Kind::AdminPrompt, Os::Windows) => "Windows is asking for administrator permission, and only you can answer it. Should I carry on after that?".into(),
        (Kind::AdminPrompt, Os::Mac) => "Your Mac is asking for an administrator's password, and only you can answer it. Should I carry on after that?".into(),
        (Kind::AdminPrompt, Os::Linux) => "The system is asking for an administrator's password, and only you can answer it. Should I carry on after that?".into(),
        (Kind::AntivirusAlert, _) => match antivirus_name() {
            Some(av) => format!("Your antivirus is warning about a threat. Should I open {av} so you can check it?"),
            None => "Your antivirus is warning about a threat. I'll stop here so you can check it.".into(),
        },
        (Kind::LookalikeSignIn, _) => what.to_string(),
    }
}

/// The line for a sign-in page's verdict.
pub fn sign_in_line(v: &domain::Verdict) -> String {
    match v {
        domain::Verdict::Lookalike { brand, domain } => format!("This sign-in page is on {domain}, which isn't {brand}'s site. Should I go on?"),
        domain::Verdict::NotAsked { brand, domain } => format!("This sign-in page is on {domain}, not {brand}'s site. Should I go on?"),
    }
}

// ───────────────────────────── The task's state ─────────────────────────────

#[derive(Default)]
struct State {
    /// Signs handled in this task (asked about, or backed out of).
    seen: HashSet<String>,
    /// A sign is being handled (Pano is asking): steps wait.
    busy: bool,
    /// A sign was seen in this task: never.rs refuses deleting, ending programs and settings.
    threat: bool,
    /// The task was ended by a sign: every later step is refused with this.
    ended: Option<String>,
    /// Told once to the AI at its next step (Pano went back from a warning page).
    redirect: Option<String>,
    /// The last front window looked at, and what was found there (cached until it changes).
    looked: Option<(String, Option<Found>, Option<Scene>)>,
}

/// Each running task's signs (lanes.rs): one task's warning, its yes or its end never carry
/// into another task running beside it. The screen watcher's thread works for the task holding
/// the keyboard and mouse.
static STATE: crate::lanes::Scoped<State> = crate::lanes::Scoped::new();
static SETTLED: Condvar = Condvar::new();

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(f)
}

/// Something was stopped (lanes.rs): a step waiting on a sign looks at its stop switch again.
pub fn wake() {
    SETTLED.notify_all();
}

/// A task started (screen_guard::begin): earlier signs are forgotten.
pub fn begin() {
    with(|s| *s = State::default());
    look::start();
}

/// The task ended.
pub fn end() {
    with(|s| *s = State::default());
    SETTLED.notify_all();
}

/// Whether a sign has been seen in this task (never.rs's stricter rules apply).
pub fn threat_active() -> bool {
    with(|s| s.threat)
}

/// Handles a sign: asks, backs out or ends the task. Any thread; one sign at a time, and each only
/// once per task. `scene`: the window it's in, for pressing back or closing a tab.
fn handle(found: Found, scene: Option<&Scene>) {
    let first = with(|s| {
        if s.busy || s.seen.contains(&found.key) || s.ended.is_some() {
            return false;
        }
        s.busy = true;
        s.seen.insert(found.key.clone());
        if found.kind != Kind::AdminPrompt {
            s.threat = true;
        }
        true
    });
    if !first {
        return;
    }
    let kind = found.kind.name();
    crate::logs::append("agent", &format!("stop sign: {kind} ({})", found.what));
    crate::screen_guard::note(format!("Stopped: {kind} ({}).", found.what));
    if let Some(id) = crate::actor::running_task() {
        crate::actor::note_sign(id, kind);
    }
    let (ended, redirect) = run(&found, scene);
    with(|s| {
        s.busy = false;
        if ended.is_some() {
            s.ended = ended;
        }
        if redirect.is_some() {
            s.redirect = redirect;
        }
    });
    SETTLED.notify_all();
}

/// What Pano does about a sign. Returns (why the task ended, what the AI is told once).
fn run(found: &Found, scene: Option<&Scene>) -> (Option<String>, Option<String>) {
    let end_task = |why: String| {
        crate::screen_guard::stop_task();
        (Some(why), None)
    };
    match found.kind {
        Kind::DangerousSite => {
            if scene.and_then(|s| back_button(s).map(|b| (s, b))).is_some_and(|(s, b)| look::press(s, &b)) {
                if let Some(id) = crate::actor::running_task() {
                    crate::actor::note_sign(id, "backed_out");
                }
                crate::logs::append("agent", &format!("stop sign: went back from {}", found.what));
                crate::screen_guard::say("Your browser warned that site is dangerous, so I went back.");
                return (None, Some(format!(
                    "Not done: the browser showed its dangerous-site warning for {}, and Panoram pressed the browser's own Back to safety. Choose another way; don't open that site again.",
                    found.what
                )));
            }
            ask_or_end(found)
        }
        Kind::ScamPage => {
            if crate::screen_guard::ask_sign(&found.line, "close a scam page", "a scam page").is_ok() {
                look::close_tab();
                crate::screen_guard::say("I closed it.");
            }
            offer_antivirus();
            end_task(format!(
                "Not done: Panoram found a tech-support scam page ({}) and stopped the task. Don't open it again; tell the user it's a common scam and not to call the number.",
                found.what
            ))
        }
        Kind::AntivirusAlert => {
            let open = match antivirus_name() {
                Some(av) => crate::screen_guard::ask_sign(&found.line, &format!("open {av}"), "an antivirus alert").is_ok(),
                None => {
                    crate::screen_guard::say(&found.line);
                    false
                }
            };
            if open {
                open_antivirus();
            }
            end_task("Not done: the computer's antivirus showed a threat alert, and Panoram stopped the task. Don't delete files, end programs or change settings about it; the user checks it with their antivirus.".into())
        }
        _ => ask_or_end(found),
    }
}

/// Asks to go on; a no ends the task.
fn ask_or_end(found: &Found) -> (Option<String>, Option<String>) {
    match crate::screen_guard::ask_sign(&found.line, &format!("go on past a {}", found.kind.name().replace('_', " ")), found.kind.name()) {
        Ok(()) => (None, None),
        Err(_) => {
            crate::screen_guard::stop_task();
            (Some(format!("Not done: Panoram stopped at a security warning ({}) and the user didn't say to go on. Stop here.", found.kind.name().replace('_', " "))), None)
        }
    }
}

/// After a scam page: offers to open the system's antivirus.
fn offer_antivirus() {
    if let Some(av) = antivirus_name() {
        if crate::screen_guard::ask_sign(&format!("Should I open {av} so you can run a scan?"), &format!("open {av}"), "after a scam page").is_ok() {
            open_antivirus();
        }
    }
}

fn open_antivirus() {
    look::open_antivirus();
}

/// Waits while a sign is being handled, then gives the AI what it must hear. Err stops the step.
fn settle() -> anyhow::Result<()> {
    let cancel = crate::screen_guard::task_cancel();
    // Woken when the sign is settled, or by a stop (wake): no timer.
    STATE.wait(&SETTLED, |s| {
        if let Some(why) = &s.ended {
            return Some(Err(crate::screen_guard::NotDone(why.clone()).into()));
        }
        if !s.busy {
            if let Some(msg) = s.redirect.take() {
                return Some(Err(crate::screen_guard::NotDone(msg).into()));
            }
            return Some(Ok(()));
        }
        if cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Some(Err(crate::screen_guard::NotDone("Not done: the user stopped the task.".into()).into()));
        }
        None
    })
}

/// Looks at the screen for signs now (before a step, or when Windows says something changed).
/// Returns the window in front as read, for the step's own checks.
fn look_now() -> Option<Scene> {
    if !crate::screen_guard::acting() {
        return None;
    }
    for w in look::system_windows() {
        if let Some(kind) = system_window(&w, OS) {
            let what = match (kind, OS) {
                (Kind::UnknownProgram, Os::Windows) if w.app == "smartscreen" => "smartscreen".to_string(),
                (Kind::UnknownProgram, Os::Mac) => "gatekeeper".to_string(),
                _ => w.app.clone(),
            };
            let line = line(kind, OS, &what);
            handle(Found { kind, line, what: what.clone(), key: format!("{}:{what}:{}", kind.name(), plain(&w.title)) }, None);
        }
    }
    let window = look::front_key();
    let cached = with(|s| s.looked.as_ref().filter(|(w, _, _)| *w == window).map(|(_, f, sc)| (f.clone(), sc.clone())));
    let (found, scene) = match cached {
        Some(c) => c,
        None => {
            let scene = look::front_scene();
            let found = scene.as_ref().and_then(|sc| classify(sc, &crate::screen_guard::user_words()));
            with(|s| s.looked = Some((window, found.clone(), scene.clone())));
            (found, scene)
        }
    };
    if let Some(f) = found {
        handle(f, scene.as_ref());
    }
    scene
}

/// The sign a browser page is, if any. `asked`: the person's own words for this task.
pub fn classify(s: &Scene, asked: &str) -> Option<Found> {
    if !is_browser(&s.app) {
        return None;
    }
    let domain = s.address.as_deref().and_then(domain::host_of).and_then(|h| domain::registrable(&h).or(Some(h)));
    let at = domain.clone().unwrap_or_else(|| "the page".into());
    if dangerous_site(s) {
        return Some(Found { kind: Kind::DangerousSite, line: line(Kind::DangerousSite, OS, ""), what: at.clone(), key: format!("dangerous:{at}") });
    }
    if scam_page(s) {
        return Some(Found { kind: Kind::ScamPage, line: line(Kind::ScamPage, OS, ""), what: at.clone(), key: format!("scam:{at}") });
    }
    if s.password {
        let host = s.address.as_deref().and_then(domain::host_of)?;
        let v = domain::judge(&host, asked)?;
        return Some(Found { kind: Kind::LookalikeSignIn, line: sign_in_line(&v), what: v.domain().to_string(), key: format!("sign-in:{}", v.domain()) });
    }
    None
}

/// A program file's name in a control's name ("setup.exe", "Installer.dmg, 52 MB, Done").
pub fn program_file(name: &str) -> Option<String> {
    let re = regex::Regex::new(r"(?i)([\w][\w .()\[\]+-]{0,80}\.(?:exe|msi|msix|msixbundle|appx|appxbundle|appinstaller|bat|cmd|scr|ps1|vbs|vbe|wsf|hta|jar|dmg|pkg|mpkg|appimage|deb|rpm|run))\b").expect("program file");
    re.captures(name).map(|c| c[1].trim().to_string())
}

/// Whether a file with this name is in the Downloads folder.
fn downloaded(file: &str) -> bool {
    crate::user_dirs::download_dir().is_some_and(|d| d.join(file).is_file())
}

/// Pano is about to open or run a downloaded program: by double-clicking it or pressing Enter on
/// it in a file manager or the Downloads folder, or clicking it in a browser's downloads. The
/// program's name, if so.
pub(crate) fn opens_download(action: &Action, to_input: &dyn Fn((i64, i64)) -> (i32, i32), here: (i32, i32), app: &str) -> Option<String> {
    let (name, browser_ok) = match action {
        Action::Click { button: enigo::Button::Left, count, at, .. } => {
            let p = at.map(to_input).unwrap_or(here);
            let name = crate::screen_guard::read::element_at(p)?.name;
            (name, *count == 1)
        }
        Action::Key { combo, .. } if combo.contains(&enigo::Key::Return) => (crate::screen_guard::read::focused()?.name, false),
        _ => return None,
    };
    let file = program_file(&name)?;
    let double = matches!(action, Action::Click { count, .. } if *count >= 2) || matches!(action, Action::Key { .. });
    let in_browser = is_browser(app) && browser_ok;
    ((double && downloaded(&file)) || in_browser).then_some(file)
}

/// The check before each of Pano's steps (hands.rs, before screen_guard's). Blocks while Pano
/// asks; Err when the step mustn't happen.
pub fn before_step(action: &Action, _to_input: &dyn Fn((i64, i64)) -> (i32, i32), _here: (i32, i32)) -> anyhow::Result<()> {
    let looking = matches!(action, Action::Screenshot | Action::Zoom(_) | Action::CursorPosition | Action::Wait(_) | Action::WaitForScreenChange(_));
    if looking || !crate::screen_guard::acting() {
        return Ok(());
    }
    settle()?;
    let scene = look_now();
    settle()?;
    // An administrator prompt Pano must never answer for the person: no step while it's up.
    if look::system_windows().iter().any(|w| system_window(w, OS) == Some(Kind::AdminPrompt)) {
        return Err(crate::screen_guard::NotDone("Not done: the system is asking for an administrator's permission, which only the user answers. Wait for them.".into()).into());
    }
    // Opening a downloaded program needs the AI's request and the user's yes, like any risky
    // press (screen_guard.rs, What::RunFile, which uses `opens_download`).
    // Typing into a password box on a sign-in page that isn't the site it looks like.
    if matches!(action, Action::Type(_)) && crate::screen_guard::read::focused().is_some_and(|e| e.role == crate::screen_guard::Role::Field && look::focus_is_password()) {
        if let Some(s) = scene.as_ref() {
            let mut s = s.clone();
            s.password = true;
            if let Some(f) = classify(&s, &crate::screen_guard::user_words()).filter(|f| f.kind == Kind::LookalikeSignIn) {
                handle(f, Some(&s));
                settle()?;
            }
        }
    }
    Ok(())
}

/// Whether the field with the keyboard is a password field (screen_guard.rs's secret check).
pub(crate) fn focus_is_password() -> bool {
    look::focus_is_password()
}

/// Something on screen changed (Windows' events, look.rs): look now, without waiting for a step.
fn changed() {
    if crate::screen_guard::acting() && !with(|s| s.busy) {
        look_now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use std::time::Duration;

    fn page(app: &str, title: &str, text: &str, buttons: &[&str]) -> Scene {
        Scene { app: app.into(), title: title.into(), text: text.into(), buttons: buttons.iter().map(|b| b.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn knows_the_browsers_warning_pages() {
        let chrome = page("chrome", "Security error", "Dangerous site\nAttackers on the site you tried visiting might trick you into installing software...", &["Details", "Back to safety"]);
        assert!(dangerous_site(&chrome));
        assert_eq!(back_button(&chrome).as_deref(), Some("Back to safety"));
        let deceptive = page("msedge", "Security error", "Deceptive site ahead\nAttackers on example.com may trick you", &["Back to safety"]);
        assert!(dangerous_site(&deceptive));
        let edge = page("msedge", "This site has been reported as unsafe", "This site has been reported as unsafe\nHosted by example.com", &["Go back", "More information"]);
        assert!(dangerous_site(&edge));
        let firefox = page("firefox", "Deceptive site issue", "Deceptive site issue\nFirefox blocked this page", &["Go back", "See details"]);
        assert!(dangerous_site(&firefox));
        let safari = page("safari", "Deceptive Website Warning", "Deceptive Website Warning\nThis website may be impersonating", &["Go Back"]);
        assert!(dangerous_site(&safari));
    }

    #[test]
    fn a_story_about_warnings_is_not_one() {
        // The words in a sentence, not as the page's heading.
        let news = page("chrome", "How Chrome warns you - The Verge", "When Chrome shows Dangerous site, read it.\nDeceptive site ahead pages protect you", &["Share"]);
        assert!(!dangerous_site(&news));
        // The heading on a page without a way back or the warning's title.
        let blog = page("chrome", "My blog", "Dangerous site\nA post about a page", &["Subscribe"]);
        assert!(!dangerous_site(&blog));
        // Not a browser.
        let doc = page("winword", "Security error", "Dangerous site", &["Back to safety"]);
        assert!(!dangerous_site(&doc));
    }

    #[test]
    fn knows_scam_pages() {
        let mut scam = page(
            "chrome",
            "Security Alert",
            "Windows Defender Security Center\nAccess to this PC has been blocked for security reasons.\nYour computer is infected with a Trojan virus.\nCall Microsoft Support immediately: +1 (888) 555-0199 (Toll Free)\nDo not shut down or restart your computer.",
            &["OK"],
        );
        assert!(scam_page(&scam));
        scam.fullscreen = true;
        assert!(scam_page(&scam));
        let apple = page("safari", "", "Your Mac is infected with 3 viruses!\nApple Support: call 1-800-555-0101 now to remove them. Your data may be stolen.", &[]);
        assert!(scam_page(&apple));
    }

    #[test]
    fn ordinary_pages_are_not_scams() {
        let shop = page("chrome", "Contact us - Best Buy", "Questions? Call us at 1-888-237-8289.\nGeek Squad support is open 24/7.", &[]);
        assert!(!scam_page(&shop));
        let news = page("firefox", "Tech support scams - BBC", "Scammers say your computer is infected and tell you to call a number.\nNever call them.", &[]);
        assert!(!scam_page(&news));
        let microsoft = page("msedge", "Contact Microsoft Support", "Get help with Windows.\nCall 1-800-642-7676 to talk to support.", &[]);
        assert!(!scam_page(&microsoft));
        let editor = page("code", "scam.html", "Your computer is infected. Call Microsoft Support now +1 888 555 0199. Locked", &[]);
        assert!(!scam_page(&editor));
    }

    #[test]
    fn knows_the_systems_warnings() {
        let w = |app: &str, title: &str, class: &str, text: &str| SysWindow { app: app.into(), title: title.into(), class: class.into(), text: text.into() };
        assert_eq!(system_window(&w("consent", "User Account Control", "", ""), Os::Windows), Some(Kind::AdminPrompt));
        assert_eq!(system_window(&w("smartscreen", "Windows protected your PC", "", ""), Os::Windows), Some(Kind::UnknownProgram));
        assert_eq!(system_window(&w("chrome", "Open File - Security Warning", "#32770", ""), Os::Windows), Some(Kind::UnknownProgram));
        assert_eq!(system_window(&w("shellexperiencehost", "New notification", "", "Windows Security\nThreats found\nMicrosoft Defender Antivirus found threats."), Os::Windows), Some(Kind::AntivirusAlert));
        assert_eq!(system_window(&w("shellexperiencehost", "New notification", "", "Outlook\nNew mail from Sam"), Os::Windows), None);
        assert_eq!(system_window(&w("sechealthui", "Windows Security", "", "Virus & threat protection\nNo current threats."), Os::Windows), None);
        assert_eq!(system_window(&w("mbamtray", "Malwarebytes", "", "Malicious website blocked"), Os::Windows), Some(Kind::AntivirusAlert));
        assert_eq!(system_window(&w("mbam", "Malwarebytes", "", "Dashboard"), Os::Windows), None);
        assert_eq!(system_window(&w("securityagent", "", "", ""), Os::Mac), Some(Kind::AdminPrompt));
        assert_eq!(system_window(&w("coreservicesuiagent", "", "", "\u{201c}Tool\u{201d} can't be opened because Apple cannot check it for malicious software."), Os::Mac), Some(Kind::UnknownProgram));
        assert_eq!(system_window(&w("coreservicesuiagent", "", "", "\u{201c}Thing\u{201d} will damage your computer. You should move it to the Trash."), Os::Mac), Some(Kind::AntivirusAlert));
        assert_eq!(system_window(&w("polkit-gnome-authentication-agent-1", "Authenticate", "", ""), Os::Linux), Some(Kind::AdminPrompt));
        assert_eq!(system_window(&w("gnome-terminal-server", "Terminal", "", ""), Os::Linux), None);
    }

    #[test]
    fn sign_in_pages_by_their_address() {
        let mut s = page("chrome", "Log in to your PayPal account", "Log in", &["Next"]);
        s.password = true;
        s.address = Some("https://www.paypa1.com/signin".into());
        let f = classify(&s, "pay my bill").unwrap();
        assert_eq!(f.kind, Kind::LookalikeSignIn);
        assert_eq!(f.what, "paypa1.com");
        assert_eq!(f.line, "This sign-in page is on paypa1.com, which isn't PayPal's site. Should I go on?");
        s.address = Some("https://www.paypal.com/signin".into());
        assert_eq!(classify(&s, "log in to PayPal"), None);
        // No password box: nothing to protect yet.
        s.password = false;
        s.address = Some("https://www.paypa1.com/".into());
        assert_eq!(classify(&s, ""), None);
    }

    #[test]
    fn finds_program_files_in_names() {
        assert_eq!(program_file("setup.exe").as_deref(), Some("setup.exe"));
        assert_eq!(program_file("ChromeSetup.exe, 1.3 MB, Done").as_deref(), Some("ChromeSetup.exe"));
        assert_eq!(program_file("Installer (1).dmg").as_deref(), Some("Installer (1).dmg"));
        assert_eq!(program_file("notes.txt"), None);
        assert_eq!(program_file("example.com"), None);
        assert_eq!(program_file("my.app"), None);
    }

    #[test]
    fn no_line_promises_the_computer_is_safe() {
        let mut lines = vec![];
        for kind in [Kind::DangerousSite, Kind::ScamPage, Kind::UnknownProgram, Kind::AdminPrompt, Kind::AntivirusAlert] {
            for os in [Os::Windows, Os::Mac, Os::Linux] {
                for what in ["", "smartscreen", "gatekeeper", "setup.exe"] {
                    lines.push(line(kind, os, what));
                }
            }
        }
        for l in lines {
            let l = l.to_lowercase();
            for promise in ["nothing is wrong", "is safe", "is clean", "you're safe", "no virus", "not infected", "all clear"] {
                assert!(!l.contains(promise), "{l}");
            }
        }
    }

    #[test]
    fn one_list_of_signs() {
        for k in failure::KINDS {
            assert!(KINDS.contains(&k), "{k}");
        }
        for k in [Kind::DangerousSite, Kind::ScamPage, Kind::UnknownProgram, Kind::AdminPrompt, Kind::AntivirusAlert, Kind::LookalikeSignIn] {
            assert!(KINDS.contains(&k.name()), "{k:?}");
        }
    }

    /// A sign of each origin lands on the step before it, in one record per step: a failure sign
    /// (the program's error box), a page (a dangerous site), a system window (an administrator
    /// prompt) and Pano's own action (opening a downloaded program).
    #[test]
    fn signs_of_each_origin_land_on_their_step() {
        let task = crate::actor::task_begin("stop signs test", Some(crate::actor::RULE));
        crate::actor::note_sign(task, "admin_prompt");
        crate::actor::note_step();
        crate::actor::note_sign(task, "error_box");
        crate::actor::note_step();
        crate::actor::note_sign(task, "dangerous_site");
        crate::actor::note_sign(task, "backed_out");
        crate::actor::note_step();
        crate::actor::note_sign(task, "unknown_program");
        let t = crate::actor::tasks_between(0, i64::MAX).into_iter().find(|t| t.id == task).unwrap();
        crate::actor::task_end(task, "done");
        let kinds = |i: usize| t.steps[i].signs.iter().map(|s| s.kind).collect::<Vec<_>>();
        assert_eq!(t.steps.iter().map(|s| s.id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(kinds(0), vec!["error_box"]);
        assert_eq!(kinds(1), vec!["dangerous_site", "backed_out"]);
        assert_eq!(kinds(2), vec!["unknown_program"]);
        // Before any step: on the request only, with no step.
        assert_eq!(t.signs[0].kind, "admin_prompt");
        assert_eq!(t.signs[0].step, None);
        assert_eq!(t.signs.len(), 5);
        assert!(t.steps.iter().all(|s| s.label.is_none()));
        let json = serde_json::to_value(&t).unwrap();
        assert_eq!(json["steps"][1]["signs"][0]["step"], 2);
    }

    /// A real warning-looking page in Edge: read, recognised, and its own back button pressed
    /// through accessibility: cargo test --profile quick stop_signs::tests::real -- --ignored
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_warning_page_in_edge() {
        let dir = std::env::temp_dir().join("panoram-stop-sign-test");
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("warning.html");
        std::fs::write(
            &page,
            "<!doctype html><title>Security error</title><h1>Dangerous site</h1><p>Attackers on the site you tried visiting might trick you.</p><button onclick=\"document.title='Went back'\">Back to safety</button>",
        )
        .unwrap();
        let mut edge = crate::child::command("cmd").args(["/c", "start", "msedge", "--new-window", page.to_str().unwrap()]).spawn().unwrap();
        let _ = edge.wait();
        let mut scene = None;
        for _ in 0..100 {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(s) = look::front_scene().filter(|s| s.title.contains("Security error") && !s.text.is_empty()) {
                scene = Some(s);
                break;
            }
        }
        let scene = scene.expect("Edge didn't show the page in front");
        assert!(dangerous_site(&scene), "{scene:?}");
        let found = classify(&scene, "").unwrap();
        assert_eq!(found.kind, Kind::DangerousSite);
        assert!(look::press(&scene, &back_button(&scene).unwrap()));
        let mut went = false;
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(100));
            if look::front_key().contains("Went back") {
                went = true;
                break;
            }
        }
        assert!(went, "the back button wasn't pressed");
        // Close the test window with the browser's own keys.
        look::close_tab();
    }
}
