//! What Pano actually did in a task, kept so its words match it.
//!
//! - Every step that reached the screen is recorded as it happens (agent.rs), and the open
//!   windows are listed before and after the task (desktop.rs `snapshot`).
//! - The AI's final reply is checked against that record before it's shown or said
//!   ([`honest`]): a claim to have moved, closed, minimized, typed or opened something that no
//!   step and no change of the windows backs up is replaced by what was really done. Windows that
//!   closed during the task and that the reply leaves out are added.
//! - "Why did you close my Chrome?" and "what did you just do?" are answered from the last task's
//!   record ([`what_i_did`]), never by the AI guessing.
//! - When windows closed, Pano offers to open them again ([`take_offer`]); Chrome, Edge and Brave
//!   come back with their tabs.

use crate::desktop::Win;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One step that reached the screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    /// A click: how many presses, where (screenshot pixels), and the screenshot's size.
    Click { count: u8, at: Option<(i64, i64)>, size: (u32, u32) },
    Drag,
    /// The pointer moved, with no press.
    Pointer,
    Scroll,
    Type,
    /// Keys pressed, as people write them ("Alt+F4").
    Key(String),
    /// A window brought to the front, by its title.
    Focus(String),
    /// A tool that isn't the mouse or keyboard (a spreadsheet fill, a connector): its name.
    Tool(String),
}

/// A finished task: its steps and the windows before and after.
#[derive(Clone, Debug)]
pub struct Record {
    pub done: Vec<Done>,
    pub before: Vec<Win>,
    pub after: Vec<Win>,
    pub ended: Instant,
}

impl Record {
    /// Windows that were open before and are gone now.
    pub fn closed(&self) -> Vec<&Win> {
        self.before.iter().filter(|b| !self.after.iter().any(|a| a.id == b.id)).collect()
    }

    /// Windows that were showing before and are minimized now.
    pub fn minimized(&self) -> Vec<&Win> {
        self.before.iter().filter(|b| !b.minimized && self.after.iter().any(|a| a.id == b.id && a.minimized)).collect()
    }

    /// Windows that moved or changed size while showing.
    fn moved(&self) -> bool {
        self.before.iter().any(|b| self.after.iter().any(|a| a.id == b.id && !a.minimized && !b.minimized && a.rect != b.rect))
    }

    fn opened(&self) -> bool {
        self.after.iter().any(|a| !self.before.iter().any(|b| b.id == a.id))
    }

    fn input(&self) -> bool {
        self.done.iter().any(|d| !matches!(d, Done::Tool(_)))
    }

    fn keys(&self, any: &[&str]) -> bool {
        self.done.iter().any(|d| matches!(d, Done::Key(k) if any.iter().any(|a| k.eq_ignore_ascii_case(a))))
    }
}

/// Something a reply says Pano did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Claim {
    Moved,
    Closed,
    Minimized,
    Maximized,
    Typed,
    Opened,
}

fn claims(reply: &str) -> Vec<Claim> {
    let r = reply.to_lowercase().replace(['\u{2019}', '\u{2018}'], "'").replace(['*', '_'], "");
    let has = |p: &str| regex::Regex::new(p).map(|re| re.is_match(&r)).unwrap_or(false);
    // Past tense, said of itself: "I moved", "I've closed", "Done! I've moved…", a sentence that
    // starts with the verb ("Closed the tab."), or "is now minimized". The same verb said of
    // something else isn't a claim: "the task started 21 minutes ago", "the error you entered".
    const SELF: &str = r"(?:\bi(?:'ve| have)?\s+|(?:^|[.!?:]\s+))(?:(?:also|just|now|already|then)\s+)*";
    let mut out = vec![];
    for (c, verbs, states) in [
        (Claim::Moved, "moved|dragged|repositioned|relocated|snapped", "moved"),
        (Claim::Closed, "closed|quit", "closed"),
        (Claim::Minimized, "minimi[sz]ed", "minimi[sz]ed"),
        (Claim::Maximized, "maximi[sz]ed|resized", "maximi[sz]ed|resized"),
        (Claim::Typed, "typed|entered|wrote", "typed|entered|written"),
        (Claim::Opened, "opened|launched|started|switched to|brought up", "open|opened"),
    ] {
        if has(&format!(r"{SELF}(?:{verbs})\b|\b(?:is|are)\s+now\s+(?:{states})\b")) {
            out.push(c);
        }
    }
    out
}

/// Whether the record backs a claim.
fn backed(c: Claim, r: &Record) -> bool {
    let any = |f: &dyn Fn(&Done) -> bool| r.done.iter().any(f);
    match c {
        Claim::Moved => r.moved() || any(&|d| matches!(d, Done::Drag | Done::Pointer) || matches!(d, Done::Tool(t) if t == MOVED_SELF || t == "play")),
        Claim::Closed => !r.closed().is_empty() || r.keys(&["Alt+F4", "Ctrl+W", "Win+W", "Ctrl+F4", "Ctrl+Shift+W", "Ctrl+Q"]),
        Claim::Minimized => !r.minimized().is_empty(),
        Claim::Maximized => r.moved(),
        Claim::Typed => any(&|d| matches!(d, Done::Type)),
        // A tool that ran started something of Pano's own (the game player, ongoing mode, a
        // connector): "I've started playing Minecraft for you" after the player ran was replaced
        // with "I didn't actually open anything" (Dec 26, 2026).
        Claim::Opened => r.opened() || r.input() || any(&|d| matches!(d, Done::Tool(_))),
    }
}

fn not_done(c: Claim) -> &'static str {
    match c {
        Claim::Moved => "move anything",
        Claim::Closed => "close anything",
        Claim::Minimized => "minimize anything",
        Claim::Maximized => "resize anything",
        Claim::Typed => "type anything",
        Claim::Opened => "open anything",
    }
}

/// "the top-right corner of the screen", from a point in a screenshot.
fn place(at: (i64, i64), size: (u32, u32)) -> &'static str {
    let (w, h) = (size.0.max(1) as i64, size.1.max(1) as i64);
    let col = (at.0 * 3 / w).clamp(0, 2);
    let row = (at.1 * 3 / h).clamp(0, 2);
    match (row, col) {
        (0, 0) => "the top-left corner of the screen",
        (0, 1) => "the top of the screen",
        (0, 2) => "the top-right corner of the screen",
        (1, 0) => "the left side of the screen",
        (1, 1) => "the middle of the screen",
        (1, 2) => "the right side of the screen",
        (2, 0) => "the bottom-left corner of the screen",
        (2, 1) => "the bottom of the screen",
        _ => "the bottom-right corner of the screen",
    }
}

fn times(n: usize) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

/// "a, b and c".
fn and(list: &[String]) -> String {
    match list {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What was done, as Pano would say it: "clicked twice near the top-right corner of the screen
/// and pressed Alt+F4". Empty when nothing reached the screen.
pub fn steps(done: &[Done]) -> String {
    let mut parts: Vec<String> = vec![];
    let mut i = 0;
    while i < done.len() {
        match &done[i] {
            Done::Click { at, size, .. } => {
                // Clicks in a row in the same part of the screen go together.
                let spot = at.map(|a| place(a, *size));
                let mut n = 0;
                while let Some(Done::Click { at: a2, size: s2, .. }) = done.get(i) {
                    if a2.map(|a| place(a, *s2)) != spot {
                        break;
                    }
                    n += 1;
                    i += 1;
                }
                parts.push(match spot {
                    Some(p) => format!("clicked {} near {p}", times(n)),
                    None => format!("clicked {}", times(n)),
                });
                continue;
            }
            Done::Drag => parts.push("dragged something".into()),
            Done::Pointer => parts.push("moved the pointer".into()),
            Done::Scroll => parts.push("scrolled".into()),
            Done::Type => parts.push("typed some text".into()),
            Done::Key(k) => parts.push(format!("pressed {k}")),
            Done::Focus(t) => parts.push(format!("switched to {t}")),
            Done::Tool(t) if t == "open_page" => parts.push("opened a page in the browser".into()),
            Done::Tool(t) if t == MOVED_SELF => parts.push("moved myself".into()),
            Done::Tool(t) => parts.push(format!("used {}", t.replace('_', " "))),
        }
        i += 1;
    }
    parts.dedup();
    if parts.len() > 4 {
        let n = parts.len() - 3;
        parts.truncate(3);
        parts.push(format!("{n} more step{}", if n == 1 { "" } else { "s" }));
    }
    and(&parts)
}

/// The programs in a list of windows, once each: "Visual Studio Code and Google Chrome".
fn names(wins: &[&Win]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for w in wins {
        let n = crate::desktop::friendly_app(&w.app);
        let n = if n.is_empty() { w.title.clone() } else { n };
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn mentions(reply: &str, name: &str) -> bool {
    let r = reply.to_lowercase();
    let n = name.to_lowercase();
    r.contains(&n) || n.split_whitespace().last().is_some_and(|last| last.len() > 3 && r.contains(last))
}

/// The reply checked against the record: `None` when it holds up, else what Pano says instead.
/// Also says which windows to offer to open again.
pub fn honest(reply: &str, r: &Record) -> Option<(String, Vec<Win>)> {
    let wrong: Vec<Claim> = claims(reply).into_iter().filter(|c| !backed(*c, r)).collect();
    // Windows that closed while Pano never touched the mouse or keyboard closed by someone else's
    // hand (a launcher closing as its game starts): not Pano's to report or offer back.
    let closed: Vec<&Win> = if r.input() { r.closed() } else { vec![] };
    let unsaid: Vec<String> = names(&closed).into_iter().filter(|n| !mentions(reply, n)).collect();
    if wrong.is_empty() && unsaid.is_empty() {
        return None;
    }
    let did = steps(&r.done);
    let gone = and(&names(&closed));
    let mut out = String::new();
    if let Some(c) = wrong.first() {
        out.push_str(&format!("Sorry, I didn't actually {}. ", not_done(*c)));
        if did.is_empty() {
            out.push_str("I didn't do anything on the screen.");
        } else if gone.is_empty() {
            out.push_str(&format!("I {did}."));
        } else {
            out.push_str(&format!("I {did}, and {gone} closed."));
        }
    } else {
        out.push_str(reply.trim());
        out.push_str(&format!(" Also, {gone} closed while I was working."));
    }
    let offer: Vec<Win> = closed.into_iter().cloned().collect();
    if !offer.is_empty() {
        out.push_str(if names(&offer.iter().collect::<Vec<_>>()).len() == 1 { " Should I open it again?" } else { " Should I open them again?" });
    }
    Some((out.trim().to_string(), offer))
}

/// How Pano moving itself on the screen (the bar, by voice) is named among a task's steps.
pub const MOVED_SELF: &str = "moved_itself";
static SELF_MOVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pano moved itself on the screen (engine.rs, engine/local.rs: "move to the top").
pub fn moved_self() {
    SELF_MOVES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// How many times Pano has moved itself since it started: a task notes it when it begins.
pub fn self_moves() -> u64 {
    SELF_MOVES.load(std::sync::atomic::Ordering::Relaxed)
}

// ───────────────────────────── The last task, and the offer ─────────────────────────────

static LAST: Mutex<Option<Record>> = Mutex::new(None);
static OFFER: Mutex<Option<(Instant, Vec<Win>)>> = Mutex::new(None);

/// How long the last task's record answers "what did you just do?".
const REMEMBER: Duration = Duration::from_secs(30 * 60);
/// How long an offer to open windows again waits for an answer.
const OFFER_FOR: Duration = Duration::from_secs(90);

/// A task ended (agent.rs).
pub fn finished(r: Record) {
    if let Ok(mut l) = LAST.lock() {
        *l = Some(r);
    }
}

/// Pano offered to open these windows again (agent.rs, or [`what_i_did`]).
pub fn offer(wins: Vec<Win>) {
    if let Ok(mut o) = OFFER.lock() {
        *o = (!wins.is_empty()).then(|| (Instant::now(), wins));
    }
}

/// Whether an offer to open windows again is waiting for an answer.
pub fn offer_waiting() -> bool {
    OFFER.lock().ok().is_some_and(|o| o.as_ref().is_some_and(|(at, _)| at.elapsed() < OFFER_FOR))
}

/// Whether what was said starts with a no ("No thanks.", "Nope", "Don't open them"), so it
/// answers the offer rather than saying something else that has a "not" in it.
pub fn leads_with_no(said: &str) -> bool {
    let text = crate::lang::canonical(said);
    let first = text.split(|c: char| c.is_whitespace() || c == ',').find(|w| !w.trim_matches(|c: char| !c.is_alphanumeric()).is_empty());
    first.is_some_and(|w| crate::screen_guard::answer(w) == Some(false))
}

/// The windows offered, taking the offer down.
pub fn take_offer() -> Vec<Win> {
    OFFER.lock().ok().and_then(|mut o| o.take()).filter(|(at, _)| at.elapsed() < OFFER_FOR).map(|(_, w)| w).unwrap_or_default()
}

/// Opens the programs of these windows again, once each. What Pano says.
pub fn reopen(wins: &[Win]) -> String {
    let mut started: Vec<String> = vec![];
    let mut failed: Vec<String> = vec![];
    let mut seen: Vec<String> = vec![];
    for w in wins {
        if seen.contains(&w.app) {
            continue;
        }
        seen.push(w.app.clone());
        let name = crate::desktop::friendly_app(&w.app);
        match crate::desktop::reopen(&w.app, &w.path) {
            Ok(()) => started.push(name),
            Err(_) => failed.push(name),
        }
    }
    match (started.is_empty(), failed.is_empty()) {
        (false, true) => format!("Opening {} again.", and(&started)),
        (false, false) => format!("Opening {} again. I couldn't start {}.", and(&started), and(&failed)),
        _ => format!("Sorry, I couldn't start {}.", and(&failed)),
    }
}

/// The answer to "why did you close my Chrome?" or "what did you just do?", from the last task's
/// record. Sets up the offer to open closed windows again.
pub fn what_i_did(question: &str) -> String {
    let last = LAST.lock().ok().and_then(|l| l.clone()).filter(|r| r.ended.elapsed() < REMEMBER);
    let Some(r) = last else {
        return "I haven't done anything on your screen lately.".to_string();
    };
    let did = steps(&r.done);
    let closed: Vec<&Win> = r.closed();
    let gone = and(&names(&closed));
    let mut out = if did.is_empty() {
        "In my last task, I didn't do anything on the screen.".to_string()
    } else {
        format!("In my last task, I {did}.")
    };
    if !gone.is_empty() {
        out.push_str(&format!(" {gone} closed then. I'm sorry about that."));
        let n = names(&closed).len();
        out.push_str(if n == 1 { " Should I open it again?" } else { " Should I open them again?" });
        offer(closed.into_iter().cloned().collect());
    } else if regex::Regex::new(r"(?i)\bclos|\bquit|\bgone\b").is_ok_and(|re| re.is_match(question)) {
        out.push_str(" As far as I can see, nothing closed while I was working.");
    }
    let minimized = names(&r.minimized());
    if !minimized.is_empty() {
        out.push_str(&format!(" {} got minimized.", and(&minimized)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: u32, app: &str, title: &str, minimized: bool) -> Win {
        Win { id, app: app.into(), path: String::new(), title: title.into(), minimized, rect: [0, 0, 800, 600], focused: false }
    }

    /// The owner's log: two clicks at the top-right corner closed VS Code and Chrome, and the
    /// AI said it had moved a window.
    fn incident() -> Record {
        let click = Done::Click { count: 1, at: Some((1343, 9)), size: (1366, 768) };
        Record {
            done: vec![click.clone(), click],
            before: vec![win(1, "Code", "panoram - Visual Studio Code", false), win(2, "chrome", "Projord account - Google Chrome", false), win(3, "explorer", "public", false)],
            after: vec![win(3, "explorer", "public", false)],
            ended: Instant::now(),
        }
    }

    /// Pano's own moves and the tools it starts count as done (Dec 26, 2026): the pointer moved,
    /// the game player started, ongoing mode switched on.
    #[test]
    fn pano_s_own_moves_and_tools_back_its_words() {
        let rec = |done: Vec<Done>| Record { done, before: vec![], after: vec![], ended: Instant::now() };
        assert_eq!(honest("I\u{2019}ve moved the pointer to the bottom right.", &rec(vec![Done::Pointer])).map(|r| r.0), None);
        assert_eq!(
            honest("I've started playing Minecraft for you, I am pressing W to move forward.", &rec(vec![Done::Tool("play".into())])).map(|r| r.0),
            None
        );
        assert_eq!(
            honest("I've switched to ongoing mode and will keep playing Minecraft for you.", &rec(vec![Done::Tool("keep_going".into())])).map(|r| r.0),
            None
        );
        // Nothing done at all still isn't backed.
        assert!(honest("Moved the pointer to the bottom-right corner.", &rec(vec![])).is_some());
    }

    /// Facts read off the screen aren't claims to have done anything: "the task started 21 minutes
    /// ago" was taken as Pano saying it opened something (Dec 26, 2026).
    #[test]
    fn what_the_screen_says_isnt_a_claim() {
        let rec = Record { done: vec![], before: vec![], after: vec![], ended: Instant::now() };
        for reply in [
            "I understand. You want confirmation that you\u{2019}re in the training session. Yes, the \u{201c}Panoram skill models\u{201d} task is showing a green \u{201c}Training\u{201d} status, which means it\u{2019}s currently active in your training run. It started 21 minutes ago and is processing base dataset videos from Hugging Face.",
            "You **are** in your training program. Your \"Panoram skill models\" task shows green Training status on your Projord Gate dashboard in Chrome (the task started 21 minutes ago and has 3 items waiting in the queue).",
        ] {
            assert_eq!(honest(reply, &rec).map(|r| r.0), None, "{reply}");
        }
    }

    #[test]
    fn a_claim_the_steps_dont_back_is_replaced() {
        let reply = "Done! I've moved the Claude Code window to the top-right corner out of the way of Visual Studio Code.";
        let (said, offer) = honest(reply, &incident()).expect("rewritten");
        assert!(said.starts_with("Sorry, I didn't actually move anything."), "{said}");
        assert!(said.contains("clicked twice near the top-right corner of the screen"), "{said}");
        assert!(said.contains("Visual Studio Code and Google Chrome closed"), "{said}");
        assert!(said.ends_with("Should I open them again?"), "{said}");
        assert_eq!(offer.len(), 2);
    }

    #[test]
    fn a_true_reply_stands() {
        let r = Record { done: vec![Done::Type, Done::Key("Enter".into())], before: vec![], after: vec![], ended: Instant::now() };
        assert_eq!(honest("I typed your note.", &r), None);
        assert_eq!(honest("The error says the file is missing.", &r), None);
        // A move that really happened: a window's place changed.
        let mut moved = incident();
        moved.done = vec![Done::Drag];
        moved.after = moved.before.clone();
        moved.after[0].rect = [100, 0, 900, 600];
        assert_eq!(honest("I moved VS Code to the right.", &moved), None);
        // Nothing done at all, but a claim to have typed.
        let none = Record { done: vec![], before: vec![], after: vec![], ended: Instant::now() };
        let (said, _) = honest("I typed it for you.", &none).unwrap();
        assert_eq!(said, "Sorry, I didn't actually type anything. I didn't do anything on the screen.");
        // A page opened with open_page, with no mouse or keyboard step.
        let page = Record { done: vec![Done::Tool("open_page".into())], before: vec![], after: vec![], ended: Instant::now() };
        assert_eq!(honest("I opened the full article.", &page), None);
        assert_eq!(steps(&page.done), "opened a page in the browser");
    }

    /// The owner's log (Dec 26): asked "Am I in the training?", three true answers were replaced
    /// by "Sorry, I didn't actually open anything" because they said the task "started 21 minutes
    /// ago", and the Minecraft Launcher closing as the game started was offered back.
    #[test]
    fn plain_answers_stand() {
        let launcher_closed = Record {
            done: vec![],
            before: vec![win(1, "Minecraft", "Minecraft Launcher", false), win(2, "chrome", "Projord Gate", false)],
            after: vec![win(2, "chrome", "Projord Gate", false)],
            ended: Instant::now(),
        };
        for reply in [
            "I understand. You want confirmation that you\u{2019}re in the training session. Yes, the \u{201c}Panoram skill models\u{201d} task is showing a green \u{201c}Training\u{201d} status. It started 21 minutes ago and is processing base dataset videos from Hugging Face.",
            "You **are** in your training program. Your \"Panoram skill models\" task shows green Training status (the task started 21 minutes ago and has 3 items waiting in the queue).",
            "Yes, you are in training. It\u{2019}s currently reading 15 base dataset videos, started about 21 minutes ago, and has 3 items in its queue.",
            "The error you entered earlier was written to the log.",
        ] {
            assert_eq!(honest(reply, &launcher_closed), None, "{reply}");
        }
        // Said of itself, it's still a claim: in the curly-quote form models write, and as "is now".
        assert!(honest("I\u{2019}ve opened the dashboard for you.", &launcher_closed).is_some());
        assert!(honest("Done! Chrome is now minimized.", &launcher_closed).is_some());
        assert!(honest("Opened it.", &launcher_closed).is_some());
    }

    /// The offer's no leads; a sentence that only has a "not" in it is something else.
    #[test]
    fn a_no_to_the_offer_leads() {
        for said in ["No.", "No thanks.", "Nope", "Don't open them.", "Not now.", "Never mind"] {
            assert!(leads_with_no(said), "{said}");
        }
        for said in ["I'm not asking you to do anything on the screen. I'm simply asking if I'm in the training program.", "I never asked you to do anything on the screen.", "Yes please."] {
            assert!(!leads_with_no(said), "{said}");
        }
    }

    #[test]
    fn closed_windows_the_reply_leaves_out_are_added() {
        let mut r = incident();
        r.done = vec![Done::Key("Ctrl+W".into())];
        let (said, _) = honest("Closed the tab.", &r).unwrap();
        assert!(said.starts_with("Closed the tab. Also, Visual Studio Code and Google Chrome closed while I was working."), "{said}");
    }

    #[test]
    fn says_what_it_did() {
        finished(incident());
        let said = what_i_did("Why did you close my Chrome?");
        assert!(said.starts_with("In my last task, I clicked twice near the top-right corner of the screen."), "{said}");
        assert!(said.contains("Visual Studio Code and Google Chrome closed then. I'm sorry about that. Should I open them again?"), "{said}");
        assert!(offer_waiting());
        assert_eq!(take_offer().len(), 2);
        assert!(!offer_waiting());
    }

    #[test]
    fn describes_steps_plainly() {
        let s = steps(&[
            Done::Click { count: 1, at: Some((10, 700)), size: (1000, 750) },
            Done::Type,
            Done::Key("Enter".into()),
        ]);
        assert_eq!(s, "clicked once near the bottom-left corner of the screen, typed some text and pressed Enter");
        assert_eq!(steps(&[]), "");
    }
}
