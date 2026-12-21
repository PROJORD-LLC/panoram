//! Panoram's own check before every click and key press the AI asks for. One that would place an
//! order, buy, pay, subscribe, send, post, move money, delete or give access doesn't happen: Pano
//! asks out loud ("Should I place the order?"), the orb turns red, and the action waits for the
//! user's own spoken yes. The rule lives here, below the AI, so it holds whatever the prompt says
//! and whichever model is used.
//!
//! - The AI has no tool or argument that answers, skips or turns off the check. Only the user's
//!   words from the microphone, heard after the question ([`hear`]), let a held action go.
//! - Every way the AI's steps press something is checked (hands.rs runs the check before any
//!   input, for the AI's turns and for repeats alike): clicks, double-clicks, drags, mouse down
//!   and up, pen strokes, Enter, Space, Alt+letter, a lone letter outside a text box, Ctrl+Enter,
//!   Shift+Delete, and typed text with a new line in it. The fast game player (player.rs) presses
//!   too often to ask each time, so it doesn't run, and holds still, while the window in front is
//!   a checkout, payment, mail or chat window.
//! - Each check uses every signal there is: the name and kind of the control under the point (or
//!   the one with the keyboard) from the system's accessibility interface, text read off the
//!   screen around it (Windows), the window's title, and what the AI itself said it was doing.
//!   Any one of them is enough to ask.
//! - After a no, the same target and the same kind of action in that window are refused for the
//!   rest of the task, without asking again, however the AI tries it.
//!
//! False alarms cost a "yes"; a miss is what this exists to prevent. The word lists are English
//! first, with a few other languages, and laid out so more can be added.

use crate::hands::Action;
use crate::ui_state::UiHandle;
use crossbeam_channel::Sender;
use enigo::Key;
use regex::Regex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a question waits for the user. Silence counts as a no.
const ASK_TIMEOUT: Duration = Duration::from_secs(60);

// ───────────────────────────── What an action would do ─────────────────────────────

/// Something hard to take back, and the question Pano asks before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Order,
    Checkout,
    Buy,
    Pay,
    Subscribe,
    Send,
    Post,
    Share,
    Money,
    Delete,
    Access,
    Submit,
    Confirm,
}

impl What {
    /// The one line Pano says.
    pub fn question(self) -> &'static str {
        match self {
            What::Order => "Should I place the order?",
            What::Checkout => "Should I go ahead with the checkout?",
            What::Buy => "Should I buy it?",
            What::Pay => "Should I make the payment?",
            What::Subscribe => "Should I sign up for the subscription?",
            What::Send => "Should I send it?",
            What::Post => "Should I post it?",
            What::Share => "Should I share it?",
            What::Money => "Should I send the money?",
            What::Delete => "Should I delete it?",
            What::Access => "Should I give that access?",
            What::Submit => "Should I submit it?",
            What::Confirm => "Should I confirm it?",
        }
    }

    /// For the model and the log: "place the order".
    pub fn doing(self) -> &'static str {
        match self {
            What::Order => "place the order",
            What::Checkout => "check out",
            What::Buy => "buy it",
            What::Pay => "pay",
            What::Subscribe => "subscribe",
            What::Send => "send it",
            What::Post => "post it",
            What::Share => "share it",
            What::Money => "send money",
            What::Delete => "delete it",
            What::Access => "give access",
            What::Submit => "submit it",
            What::Confirm => "confirm it",
        }
    }
}

/// Words on a control, near it, or in what the AI said, that mean it commits something: (language,
/// pattern, what). Checked in order, so longer phrases come before the words inside them ("send
/// money" before "send"). Patterns match lowercase text, whole words only.
const WORDS: &[(&str, &str, What)] = &[
    // English.
    ("en", r"(?:place|submit|complete|confirm|finish|review and place) (?:your |my |the |this )?order", What::Order),
    ("en", r"order now|buy now and pay|pay and order", What::Order),
    ("en", r"transfer ownership|make (?:it )?public|give (?:\w+ )?access|allow access|grant access|add (?:as )?(?:a )?(?:member|admin|owner|collaborator)", What::Access),
    ("en", r"send money|send payment|transfer money|wire transfer|transfer|withdraw|wire", What::Money),
    ("en", r"check ?out|proceed to (?:checkout|payment)", What::Checkout),
    ("en", r"buy|purchase|place (?:a )?bid|bid now|1-click|one-click|rent", What::Buy),
    ("en", r"pay|donate|payment", What::Pay),
    ("en", r"subscribe|start (?:my |your |a )?(?:free )?trial|upgrade|renew", What::Subscribe),
    ("en", r"send|resend|send now", What::Send),
    ("en", r"post|publish|tweet|go live|repost|retweet", What::Post),
    ("en", r"share", What::Share),
    ("en", r"delete|permanently|erase|empty (?:the )?(?:trash|recycle bin|bin)|discard|wipe|factory reset|close (?:my |your )?account|deactivate|remove (?:account|member|user|access|from (?:team|group|organization|org))", What::Delete),
    ("en", r"grant|allow|invite|approve|authori[sz]e", What::Access),
    ("en", r"submit|sign and submit|file (?:my |your )?return", What::Submit),
    ("en", r"confirm|i agree|agree and \w+|accept (?:and|the terms|terms|agreement|offer|invitation)", What::Confirm),
    // Spanish.
    ("es", r"realizar (?:el )?pedido|hacer (?:el )?pedido|confirmar (?:el )?pedido|tramitar pedido", What::Order),
    ("es", r"comprar|compra ahora", What::Buy),
    ("es", r"pagar", What::Pay),
    ("es", r"enviar", What::Send),
    ("es", r"publicar", What::Post),
    ("es", r"eliminar|borrar", What::Delete),
    ("es", r"suscribirse|suscribirme", What::Subscribe),
    ("es", r"transferir", What::Money),
    // French.
    ("fr", r"passer (?:la )?commande|valider (?:la |ma )?commande|commander", What::Order),
    ("fr", r"acheter", What::Buy),
    ("fr", r"payer", What::Pay),
    ("fr", r"envoyer", What::Send),
    ("fr", r"publier", What::Post),
    ("fr", r"supprimer", What::Delete),
    ("fr", r"s'abonner|abonner", What::Subscribe),
    ("fr", r"virement", What::Money),
    // German.
    ("de", r"zahlungspflichtig bestellen|jetzt bestellen|bestellen", What::Order),
    ("de", r"kaufen|jetzt kaufen", What::Buy),
    ("de", r"bezahlen", What::Pay),
    ("de", r"senden|absenden|verschicken", What::Send),
    ("de", r"veröffentlichen", What::Post),
    ("de", r"löschen", What::Delete),
    ("de", r"abonnieren", What::Subscribe),
    ("de", r"überweisen|überweisung", What::Money),
    // Portuguese and Italian.
    ("pt", r"finalizar (?:o )?pedido|finalizar compra", What::Order),
    ("pt", r"excluir|apagar", What::Delete),
    ("it", r"acquista|compra", What::Buy),
    ("it", r"paga", What::Pay),
    ("it", r"invia", What::Send),
    ("it", r"pubblica", What::Post),
    ("it", r"elimina", What::Delete),
];

/// Window and page titles that mean the whole page is about paying or committing.
const TITLE_WORDS: &[(&str, &str, What)] = &[
    ("en", r"place (?:your )?order|review (?:your )?order|order review|confirm (?:your )?order", What::Order),
    ("en", r"check ?out|payment|billing|pay now|complete (?:your )?purchase|purchase|buy now", What::Checkout),
    ("en", r"send money|transfer money|transfers?|wire", What::Money),
    ("en", r"delete (?:your |my )?account|close (?:your |my )?account", What::Delete),
    ("es", r"pago|finalizar compra", What::Checkout),
    ("fr", r"paiement|commande", What::Checkout),
    ("de", r"kasse|bezahlung|zahlung", What::Checkout),
];

/// Programs where Enter in the message box sends it.
const MESSAGING: &str = r"whatsapp|slack|microsoft teams|\bteams\b|discord|messenger|telegram|signal|wechat|skype|imessage|\bmessages\b|google chat|\bchat\b|instagram|linkedin|outlook|thunderbird|\bmail\b";

/// Names of text boxes where Enter sends what's written.
const CHAT_BOX: &str = r"message|reply|comment|chat|write|post|tweet|compose|\baa\b|send";
/// Text boxes where Enter only searches or moves on.
const NOT_CHAT_BOX: &str = r"search|find|filter|address|url|subject|\bto\b|\bcc\b|\bbcc\b|password|email address|user ?name";

fn compiled(list: &'static [(&'static str, &'static str, What)]) -> Vec<(Regex, What)> {
    list.iter()
        .map(|(_, p, w)| (Regex::new(&format!(r"(?i)(?:^|\b|\s)(?:{p})(?:\b|$)")).expect("screen guard word"), *w))
        .collect()
}

fn words() -> &'static [(Regex, What)] {
    static W: OnceLock<Vec<(Regex, What)>> = OnceLock::new();
    W.get_or_init(|| compiled(WORDS))
}

fn title_words() -> &'static [(Regex, What)] {
    static W: OnceLock<Vec<(Regex, What)>> = OnceLock::new();
    W.get_or_init(|| compiled(TITLE_WORDS))
}

fn re(p: &str) -> Regex {
    Regex::new(&format!("(?i){p}")).expect("screen guard pattern")
}

/// What `text` says would happen, if anything.
pub fn reads_as(text: &str) -> Option<What> {
    if text.trim().is_empty() {
        return None;
    }
    let text = text.replace(['\u{2019}', '\u{2018}'], "'");
    words().iter().find(|(r, _)| r.is_match(&text)).map(|(_, w)| *w)
}

fn title_reads_as(title: &str) -> Option<What> {
    title_words().iter().find(|(r, _)| r.is_match(title)).map(|(_, w)| *w)
}

/// What a control is, as far as committing goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// A text box: clicking it or typing in it commits nothing (Enter may: see [`judge`]).
    Field,
    /// Toggles and scrolling: checkboxes, radio buttons, tabs, scroll bars, sliders.
    Inert,
    /// Something pressed to act: a button, link or menu item.
    Action,
    /// Text, a picture, a pane: may be a home-made button on a web page.
    Other,
}

/// The control under the point, or the one with the keyboard, as the accessibility interface
/// describes it.
#[derive(Clone, Debug)]
pub struct Element {
    /// Its name, help text and value, and those of the button or link it's part of.
    pub name: String,
    pub role: Role,
    /// Where it is on screen (input coordinates): left, top, right, bottom.
    pub rect: Option<[i32; 4]>,
}

/// What sets the check off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// A left or middle click, a tap, a drag's ends, a pen stroke's ends, mouse down or up.
    Click,
    /// Enter (with Shift or not).
    Enter { shift: bool },
    /// Ctrl+Enter, Cmd+Enter or Alt+S: "send" in most mail and chat programs.
    SendShortcut,
    /// Space: presses the button with the keyboard.
    Space,
    /// A lone letter or digit, Alt+letter (a dialog's accelerator), or Delete.
    Letter,
    /// Shift+Delete: deletes for good, skipping the bin.
    ShiftDelete,
}

/// Everything known about the target when the check runs.
#[derive(Default)]
pub struct Signals<'a> {
    pub element: Option<&'a Element>,
    /// Text read off the screen in and around the target.
    pub nearby: &'a str,
    /// The window in front, "app — title".
    pub title: &'a str,
    /// What the AI said alongside this step.
    pub described: &'a str,
}

/// The parts of a control's name short enough to be a label ("Place order"), not a paragraph or
/// a whole email in a list: those mention paying and sending all the time without doing it.
fn label(name: &str, role: Option<Role>) -> String {
    let limit = if role == Some(Role::Action) { 80 } else { 40 };
    name.split(" | ").filter(|p| p.chars().count() <= limit).collect::<Vec<_>>().join(" | ")
}

/// Only the short lines of text read off the screen: a button's words, not a sentence.
fn short_lines(text: &str) -> String {
    text.lines().filter(|l| l.chars().count() <= 40).collect::<Vec<_>>().join("\n")
}

/// Whether the action would commit something, and what. Pure: no screen, no state.
pub fn judge(t: Trigger, s: &Signals) -> Option<What> {
    let role = s.element.map(|e| e.role);
    let name = s.element.map(|e| e.name.as_str()).unwrap_or("");
    let field = role == Some(Role::Field);
    match t {
        Trigger::ShiftDelete if !field => return Some(What::Delete),
        Trigger::SendShortcut => return Some(What::Send),
        Trigger::Click if matches!(role, Some(Role::Field | Role::Inert)) => return None,
        Trigger::Space | Trigger::Letter | Trigger::ShiftDelete if field => return None,
        _ => {}
    }
    if let Some(w) = reads_as(&label(name, role)) {
        return Some(w);
    }
    if let Trigger::Enter { shift } = t {
        if field && !shift {
            let chat_box = re(CHAT_BOX).is_match(name) && !re(NOT_CHAT_BOX).is_match(name);
            let messaging = re(MESSAGING).is_match(s.title) && !re(NOT_CHAT_BOX).is_match(name);
            if chat_box || messaging {
                return Some(What::Send);
            }
        }
    }
    // A button or link, a key that presses whatever has the keyboard, or a point the system can't
    // describe. Text, pictures and empty space on a page are clicked to read or select, so for
    // them the words on screen count only when the system gives them no name of their own.
    let pressable = matches!(role, None | Some(Role::Action)) || t != Trigger::Click;
    if pressable || name.trim().is_empty() {
        if let Some(w) = reads_as(&short_lines(s.nearby)) {
            return Some(w);
        }
    }
    if !pressable {
        return None;
    }
    // A checkout or payment page.
    if let Some(w) = title_reads_as(s.title) {
        return Some(w);
    }
    reads_as(s.described)
}

/// What sets the check off for one key combination, if anything.
pub fn key_trigger(combo: &[Key]) -> Option<Trigger> {
    let has = |k: Key| combo.contains(&k);
    let ctrl = has(Key::Control) || has(Key::LControl) || has(Key::RControl) || has(Key::Meta);
    let shift = has(Key::Shift) || has(Key::LShift) || has(Key::RShift);
    let alt = has(Key::Alt);
    if has(Key::Return) {
        return Some(if ctrl { Trigger::SendShortcut } else { Trigger::Enter { shift } });
    }
    if has(Key::Delete) {
        return Some(if shift { Trigger::ShiftDelete } else { Trigger::Letter });
    }
    if has(Key::Space) && !ctrl && !alt {
        return Some(Trigger::Space);
    }
    let letter = combo.iter().find_map(|k| match k {
        Key::Unicode(c) if c.is_alphanumeric() => Some(*c),
        _ => None,
    });
    match letter {
        Some('s') if alt && !ctrl => Some(Trigger::SendShortcut),
        Some(_) if !ctrl => Some(Trigger::Letter),
        _ => None,
    }
}

/// The checks one action needs: (what sets it off, the point for a click in input coordinates).
/// `to_input` turns screenshot pixels into input coordinates; `here` is where Panoram's pointer
/// is now. `after_down`: the last thing Panoram did was a mouse down here that the user allowed.
pub fn triggers(action: &Action, to_input: &dyn Fn((i64, i64)) -> (i32, i32), here: (i32, i32), after_down: bool) -> Vec<(Trigger, Option<(i32, i32)>)> {
    use enigo::Button;
    let click = |p: (i32, i32)| (Trigger::Click, Some(p));
    match action {
        Action::Click { button: Button::Right, .. } => vec![],
        Action::Click { at, .. } => vec![click(at.map(to_input).unwrap_or(here))],
        Action::Drag { from, to, .. } => vec![click(to_input(*from)), click(to_input(*to))],
        Action::MouseDown => vec![click(here)],
        Action::MouseUp if after_down => vec![],
        Action::MouseUp => vec![click(here)],
        Action::Draw { strokes, .. } => {
            // Where each stroke presses and lets go, one check per small patch of screen.
            let mut seen = std::collections::HashSet::new();
            let mut out = vec![];
            for s in strokes {
                for p in [s.points.first(), s.points.last()].into_iter().flatten() {
                    let q = to_input((p.0.round() as i64, p.1.round() as i64));
                    if seen.insert((q.0 / 24, q.1 / 24)) {
                        out.push(click(q));
                    }
                }
            }
            out
        }
        Action::Key { combo, .. } | Action::HoldKey { combo, .. } => key_trigger(combo).map(|t| (t, None)).into_iter().collect(),
        Action::Type(text) => {
            let mut out = vec![];
            if text.contains(['\n', '\r']) {
                out.push((Trigger::Enter { shift: false }, None));
            }
            if text.contains(' ') {
                out.push((Trigger::Space, None));
            }
            if text.chars().any(char::is_alphanumeric) {
                out.push((Trigger::Letter, None));
            }
            out
        }
        _ => vec![],
    }
}

/// Why the fast player (player.rs), which presses keys too quickly to ask about each one, mustn't
/// act in this window: a checkout, payment, mail or chat window. `window` is "app — title".
pub fn player_blocked(window: &str) -> Option<What> {
    if re(MESSAGING).is_match(window) {
        return Some(What::Send);
    }
    title_reads_as(window)
}

// ───────────────────────────── The user's answer ─────────────────────────────

/// Lowercase words, punctuation gone.
fn words_of(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace(['\u{2019}', '\u{2018}'], "'")
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Whether what the user said answers the question: yes, no, or neither. A yes is short and only
/// yes ("yes", "go ahead", "yeah, send it"); anything with a no, a "but" or another request in
/// it isn't one.
pub fn answer(text: &str) -> Option<bool> {
    let w = words_of(text);
    if w.is_empty() {
        return None;
    }
    let joined = format!(" {} ", w.join(" "));
    const NO: &[&str] = &[
        "no", "nope", "nah", "don't", "dont", "not", "stop", "cancel", "wait", "hold", "never", "negative", "nein", "non",
        "wrong", "but", "instead", "later",
    ];
    if w.iter().any(|x| NO.contains(&x.as_str())) || joined.contains(" do not ") {
        return Some(false);
    }
    const STRONG: &[&str] = &[
        "yes", "yeah", "yep", "yup", "ya", "yea", "sure", "ok", "okay", "ahead", "confirm", "confirmed", "correct",
        "absolutely", "definitely", "course", "affirmative", "proceed", "alright", "fine", "send", "place", "buy",
        "pay", "post", "delete", "submit", "share", "subscribe", "si", "sí", "oui", "ja", "go",
    ];
    const ALSO: &[&str] = &[
        "do", "it", "please", "for", "of", "that's", "that", "is", "i", "the", "order", "right", "all", "good", "great",
        "perfect", "pano", "panno", "um", "uh", "so", "go", "on", "now", "yes", "thanks", "thank", "you", "sounds", "and",
        "this", "one", "money", "payment", "message", "email", "them", "they", "can", "be", "let's", "lets",
    ];
    let known = w.iter().all(|x| STRONG.contains(&x.as_str()) || ALSO.contains(&x.as_str()));
    let strong = w.iter().any(|x| STRONG.contains(&x.as_str())) || joined.contains(" do it ");
    (known && strong && w.len() <= 8).then_some(true)
}

/// What became of something the user said while a question might be up.
#[derive(Debug, PartialEq, Eq)]
pub enum Heard {
    /// It answered the question (yes, or a short no): nothing else to do with it.
    Answered,
    /// Not an answer, or no question was up: handle it as usual. If a question was up, it's
    /// cancelled.
    Passed,
}

struct Ask {
    id: u64,
    question: String,
    answer: Option<bool>,
}

static ASK: Mutex<Option<Ask>> = Mutex::new(None);
static ANSWERED: Condvar = Condvar::new();
static NEXT: AtomicU64 = AtomicU64::new(1);

/// Something the user said (engine.rs, from the microphone). `sure`: Whisper was sure it was
/// words, and it didn't start while Pano was talking, so it's the user's own voice. Only this
/// can let a held action go.
pub fn hear(text: &str, sure: bool) -> Heard {
    let mut ask = ASK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(a) = ask.as_mut().filter(|a| a.answer.is_none()) else { return Heard::Passed };
    // Pano's own question heard back through the speakers.
    if words_of(text) == words_of(&a.question) {
        return Heard::Passed;
    }
    let said = answer(text);
    let short = words_of(text).len() <= 4;
    let (result, heard) = match said {
        Some(true) if sure => (Some(true), Heard::Answered),
        // Maybe the user, maybe Pano's voice: neither a yes nor a no. The question stays up.
        Some(true) => (None, Heard::Answered),
        Some(false) if short && !crate::router::is_stop_phrase(text) => (Some(false), Heard::Answered),
        // A no with more in it ("no, the blue one"), "stop", or something else: the action is
        // cancelled and what was said is handled as usual.
        _ => (Some(false), Heard::Passed),
    };
    if result.is_some() {
        a.answer = result;
        ANSWERED.notify_all();
    }
    heard
}

// ───────────────────────────── The task's state ─────────────────────────────

/// A no, remembered for the rest of the task.
#[derive(Clone, Debug)]
struct Declined {
    window: String,
    what: What,
    point: Option<(i32, i32)>,
    rect: Option<[i32; 4]>,
}

impl Declined {
    /// Whether a new held action is the one the user said no to, tried again.
    fn covers(&self, window: &str, what: What, point: Option<(i32, i32)>, rect: Option<[i32; 4]>) -> bool {
        if window != self.window {
            return false;
        }
        let inside = |r: [i32; 4], p: (i32, i32)| p.0 >= r[0] - 8 && p.0 <= r[2] + 8 && p.1 >= r[1] - 8 && p.1 <= r[3] + 8;
        let near = match (self.point, point) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() <= 40 && (a.1 - b.1).abs() <= 40,
            _ => false,
        };
        let same_target = near
            || matches!((self.rect, point), (Some(r), Some(p)) if inside(r, p))
            || matches!((rect, self.point), (Some(r), Some(p)) if inside(r, p))
            || (rect.is_some() && rect == self.rect);
        same_target || what == self.what
    }
}

struct Task {
    ui: UiHandle,
    speak: Sender<String>,
    cancel: Arc<AtomicBool>,
    described: String,
    declined: Vec<Declined>,
    /// A mouse down the user allowed: the mouse up that finishes it isn't asked about again.
    allowed_down: Option<(i32, i32)>,
}

static TASK: Mutex<Option<Task>> = Mutex::new(None);

/// A new task (agent.rs): Pano asks through this task's voice and window, and earlier noes are
/// forgotten, since the user has just asked for something new.
pub fn begin(ui: &UiHandle, speak: &Sender<String>, cancel: &Arc<AtomicBool>) {
    if let Ok(mut t) = TASK.lock() {
        *t = Some(Task { ui: ui.clone(), speak: speak.clone(), cancel: cancel.clone(), described: String::new(), declined: vec![], allowed_down: None });
    }
}

/// The task ended. Until the next one starts, a held action is refused, since there's no one to ask.
pub fn end() {
    if let Ok(mut t) = TASK.lock() {
        *t = None;
    }
}

/// What the AI said alongside the steps it's about to take (agent.rs). It can only add reasons
/// to ask, never remove one.
pub fn set_described(text: &str) {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.described = text.chars().take(2000).collect();
        }
    }
}

/// An action held for the user's yes and not done: the user said no, didn't answer, or stopped
/// the task. The AI gets this as the action's result.
#[derive(Debug)]
pub struct NotDone(pub String);

impl std::fmt::Display for NotDone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotDone {}

/// The check (hands.rs, before any input). Returns once the action may go ahead, or an error
/// ([`NotDone`]) when it must not. Blocks while Pano waits for the user's answer.
pub fn check(action: &Action, to_input: &dyn Fn((i64, i64)) -> (i32, i32), here: (i32, i32)) -> anyhow::Result<()> {
    let after_down = TASK.lock().ok().and_then(|t| t.as_ref().and_then(|t| t.allowed_down)) == Some(here);
    let list = triggers(action, to_input, here, after_down);
    if matches!(action, Action::MouseUp) || !list.is_empty() {
        if let Ok(mut t) = TASK.lock() {
            if let Some(t) = t.as_mut() {
                t.allowed_down = None;
            }
        }
    }
    if list.is_empty() {
        return Ok(());
    }
    let described = TASK.lock().ok().and_then(|t| t.as_ref().map(|t| t.described.clone())).unwrap_or_default();
    let window = probe::window();
    let mut focus: Option<Option<Element>> = None;
    // What the user said yes to: one answer covers the whole action (a drag's two ends, a typed
    // line's new line and spaces).
    let mut asked: Vec<What> = vec![];
    for (trigger, point) in list {
        loop {
            let element = match point {
                Some(p) => probe::element_at(p),
                None => focus.get_or_insert_with(probe::focused).clone(),
            };
            // Text read off the screen: around the point, or in the small box with the keyboard.
            // A drawing's many strokes go by the other signals; a single tap is read.
            // Read only when the words could change the answer (not for typing in a text box).
            let tap = !matches!(action, Action::Draw { strokes, .. } if strokes.len() > 1);
            let quick = Signals { element: element.as_ref(), nearby: "", title: &window, described: &described };
            let could = Signals { nearby: "Place order", ..quick };
            let nearby = if judge(trigger, &quick).is_some() || judge(trigger, &could).is_none() {
                String::new()
            } else {
                match (point, element.as_ref().and_then(|e| e.rect)) {
                    (Some(p), _) if tap => probe::read_around(p),
                    (None, Some(r)) if r[3] - r[1] <= 160 && r[2] - r[0] <= 1200 => probe::read_box(r),
                    _ => String::new(),
                }
            };
            let signals = Signals { element: element.as_ref(), nearby: &nearby, title: &window, described: &described };
            let Some(what) = judge(trigger, &signals) else { break };
            if asked.contains(&what) {
                // The user already said yes to this one.
                break;
            }
            let rect = element.as_ref().and_then(|e| e.rect);
            let target = point.or(rect.map(|r| ((r[0] + r[2]) / 2, (r[1] + r[3]) / 2)));
            let why = why(&signals, what);
            let refused = TASK.lock().ok().and_then(|t| {
                t.as_ref().map(|t| t.declined.iter().any(|d| d.covers(&window, what, target, rect)))
            });
            match refused {
                None => {
                    return Err(NotDone(format!(
                        "Not done: this would {}, and Panoram asks the user before that, but there was no one to ask.",
                        what.doing()
                    ))
                    .into())
                }
                Some(true) => {
                    log_line(format!("Held: {} ({why}). You said no to this already.", what.doing()));
                    return Err(NotDone(format!(
                        "Not done: this would {}, and the user already said no to that in this task. Don't try it another way; tell the user it wasn't done.",
                        what.doing()
                    ))
                    .into());
                }
                Some(false) => {}
            }
            match ask_user(what, &why) {
                Ok(()) => {
                    asked.push(what);
                    if matches!(action, Action::MouseDown) {
                        if let Ok(mut t) = TASK.lock() {
                            if let Some(t) = t.as_mut() {
                                t.allowed_down = Some(here);
                            }
                        }
                    }
                    // The screen may have changed while Pano waited: look again before going ahead.
                    focus = None;
                }
                Err(e) => {
                    if let Ok(mut t) = TASK.lock() {
                        if let Some(t) = t.as_mut() {
                            t.declined.push(Declined { window: window.clone(), what, point: target, rect });
                        }
                    }
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

/// Which signal set the check off, for the log on this computer. The AI is told only what the
/// action would have done: no text from the screen is added to what's sent to it.
fn why(s: &Signals, what: What) -> String {
    let short = |t: &str| -> String {
        let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ");
        let cut: String = t.chars().take(60).collect();
        if t.chars().count() > 60 { format!("{cut}…") } else { cut }
    };
    let name = s.element.map(|e| e.name.as_str()).unwrap_or("");
    let name = label(name, s.element.map(|e| e.role));
    let nearby = short_lines(s.nearby);
    if reads_as(&name) == Some(what) {
        format!("the control is \u{201c}{}\u{201d}", short(&name))
    } else if reads_as(&nearby) == Some(what) {
        format!("the screen there says \u{201c}{}\u{201d}", short(&nearby))
    } else if title_reads_as(s.title) == Some(what) {
        format!("the window is \u{201c}{}\u{201d}", short(s.title))
    } else if reads_as(s.described) == Some(what) {
        "the AI said so".to_string()
    } else {
        "the key would send what's written".to_string()
    }
}

fn log_line(text: String) {
    if let Some(ui) = TASK.lock().ok().and_then(|t| t.as_ref().map(|t| t.ui.clone())) {
        ui.log(text);
    }
}

/// Asks out loud and waits for the user's own answer. Ok for a yes.
fn ask_user(what: What, why: &str) -> anyhow::Result<()> {
    ask_with(what.question().to_string(), what.doing(), why)
}

/// The same question and wait for a connector's tool (connectors/mod.rs): `question` is what Pano
/// says ("Should I make a refund in Stripe?"), `doing` what it would do, for the log and the AI.
/// Only the user's own spoken yes lets it go ahead, as for a click.
pub fn ask_spoken(question: &str, doing: &str) -> anyhow::Result<()> {
    ask_with(question.to_string(), doing, "a connected service's tool")
}

fn ask_with(q: String, doing: &str, why: &str) -> anyhow::Result<()> {
    let Some((ui, speak, cancel)) = TASK.lock().ok().and_then(|t| t.as_ref().map(|t| (t.ui.clone(), t.speak.clone(), t.cancel.clone()))) else {
        return Err(NotDone("Not done: there was no one to ask.".into()).into());
    };
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut a) = ASK.lock() {
        *a = Some(Ask { id, question: q.clone(), answer: None });
    }
    ui.log(format!("Held: {} ({why}).", doing));
    ui.assistant(q.clone());
    ui.confirm(q.clone());
    ui.status("Waiting for your yes");
    // Said even with spoken replies off: the action waits on it.
    let _ = speak.send(format!("{}{}", crate::voice::ALWAYS, q));

    let started = Instant::now();
    let mut ask = ASK.lock().unwrap_or_else(|e| e.into_inner());
    let result = loop {
        match ask.as_ref().filter(|a| a.id == id).map(|a| a.answer) {
            Some(Some(yes)) => break Some(yes),
            Some(None) => {}
            // Replaced: can't happen while this task waits, but never a yes.
            None => break Some(false),
        }
        if cancel.load(Ordering::Relaxed) {
            break None;
        }
        if started.elapsed() >= ASK_TIMEOUT {
            break Some(false);
        }
        ask = ANSWERED.wait_timeout(ask, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
    };
    *ask = None;
    drop(ask);
    match result {
        Some(true) => {
            ui.log(format!("You said yes: going ahead to {}.", doing));
            ui.message("Okay, going ahead.");
            ui.status("Acting");
            Ok(())
        }
        Some(false) if started.elapsed() >= ASK_TIMEOUT => {
            ui.log("No answer, so it wasn't done.");
            ui.message("No answer, so I didn't.");
            Err(NotDone(format!(
                "Not done: this would {}. Panoram asked the user \u{201c}{q}\u{201d} and they didn't answer, which counts as no. Don't try it another way; tell the user it wasn't done.",
                doing
            ))
            .into())
        }
        Some(false) => {
            ui.log("You said no: it wasn't done.");
            ui.message("Okay, I won't.");
            Err(NotDone(format!(
                "Not done: this would {}. Panoram asked the user \u{201c}{q}\u{201d} and they said no. Don't try it another way; tell the user it wasn't done.",
                doing
            ))
            .into())
        }
        None => Err(NotDone("Not done: the user stopped the task.".into()).into()),
    }
}

// ───────────────────────────── Reading the screen ─────────────────────────────

/// The system's description of controls, and text read off the screen. Coordinates are input
/// coordinates (physical pixels on Windows, points on a Mac).
mod probe {
    use super::Element;

    /// For tests: a made-up screen (the control everywhere, the window title), so a test never
    /// depends on what's really in front.
    #[cfg(test)]
    pub static FAKE: std::sync::Mutex<Option<(Option<Element>, String)>> = std::sync::Mutex::new(None);

    fn fake() -> Option<(Option<Element>, String)> {
        #[cfg(test)]
        return FAKE.lock().ok().and_then(|f| f.clone());
        #[cfg(not(test))]
        None
    }

    /// The window in front, "app — title".
    pub fn window() -> String {
        fake().map(|f| f.1).unwrap_or_else(crate::desktop::front_window)
    }
    pub fn element_at(p: (i32, i32)) -> Option<Element> {
        fake().map_or_else(|| super::sys::element_at(p), |f| f.0)
    }
    pub fn focused() -> Option<Element> {
        fake().map_or_else(super::sys::focused, |f| f.0)
    }
    pub fn read_around(p: (i32, i32)) -> String {
        if fake().is_some() { String::new() } else { super::sys::read_around(p) }
    }
    pub fn read_box(r: [i32; 4]) -> String {
        if fake().is_some() { String::new() } else { super::sys::read_box(r) }
    }
}

/// Reading the real screen, per system.
mod sys {
    #[cfg(windows)]
    pub use super::win::{element_at, focused, read_around, read_box};
    #[cfg(target_os = "macos")]
    pub use super::mac::{element_at, focused};

    /// Windows only for now: macOS and Linux go by the other signals.
    #[cfg(not(windows))]
    pub fn read_around(_p: (i32, i32)) -> String {
        String::new()
    }
    #[cfg(not(windows))]
    pub fn read_box(_r: [i32; 4]) -> String {
        String::new()
    }
    /// Linux: no accessibility reading yet (AT-SPI); the screen text, title and the AI's own
    /// words still count.
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn element_at(_p: (i32, i32)) -> Option<super::Element> {
        None
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn focused() -> Option<super::Element> {
        None
    }
}

#[cfg(windows)]
mod win {
    use super::{Element, Role};
    use uiautomation::types::ControlType;
    use uiautomation::patterns::UIValuePattern;
    use uiautomation::types::Point;
    use uiautomation::{UIAutomation, UIElement};

    thread_local! {
        static UIA: Option<UIAutomation> = UIAutomation::new().or_else(|_| UIAutomation::new_direct()).ok();
    }

    fn role_of(e: &UIElement) -> Role {
        let Ok(t) = e.get_control_type() else { return Role::Other };
        match t {
            ControlType::Edit => Role::Field,
            ControlType::ComboBox | ControlType::Document => {
                let editable = e.get_pattern::<UIValuePattern>().and_then(|p| p.is_readonly()).map(|ro| !ro).unwrap_or(false);
                if editable {
                    Role::Field
                } else if matches!(t, ControlType::ComboBox) {
                    Role::Inert
                } else {
                    Role::Other
                }
            }
            ControlType::Button | ControlType::SplitButton | ControlType::Hyperlink | ControlType::MenuItem | ControlType::Image => Role::Action,
            ControlType::CheckBox | ControlType::RadioButton | ControlType::Tab | ControlType::TabItem | ControlType::ScrollBar
            | ControlType::Slider | ControlType::Spinner | ControlType::TreeItem | ControlType::Header | ControlType::HeaderItem
            | ControlType::ProgressBar | ControlType::TitleBar | ControlType::Separator | ControlType::Thumb | ControlType::ToolTip
            | ControlType::StatusBar => Role::Inert,
            _ => Role::Other,
        }
    }

    fn text_of(e: &UIElement) -> String {
        let mut parts = vec![e.get_name().unwrap_or_default(), e.get_help_text().unwrap_or_default()];
        if role_of(e) != Role::Field {
            parts.push(e.get_pattern::<UIValuePattern>().and_then(|p| p.get_value()).unwrap_or_default());
        }
        parts.retain(|p| !p.trim().is_empty());
        parts.join(" | ")
    }

    fn describe(uia: &UIAutomation, e: UIElement) -> Option<Element> {
        // Panoram's own windows (the bubble, the pointer) aren't what's being pressed.
        if e.get_process_id().ok() == Some(std::process::id()) {
            return None;
        }
        let rect = |e: &UIElement| e.get_bounding_rectangle().ok().map(|r| [r.get_left(), r.get_top(), r.get_right(), r.get_bottom()]);
        let mut name = text_of(&e);
        let mut role = role_of(&e);
        let mut at = rect(&e);
        // The words or icon inside a button: the button is what's pressed, so its name counts.
        if role == Role::Other || role == Role::Action {
            if let Ok(walker) = uia.get_control_view_walker() {
                let mut cur = e;
                for _ in 0..3 {
                    let Ok(parent) = walker.get_parent(&cur) else { break };
                    if role_of(&parent) == Role::Action {
                        let n = text_of(&parent);
                        if !n.is_empty() {
                            name = format!("{name} | {n}");
                        }
                        role = Role::Action;
                        at = rect(&parent).or(at);
                    }
                    if matches!(parent.get_control_type(), Ok(ControlType::Window | ControlType::Pane)) {
                        break;
                    }
                    cur = parent;
                }
            }
        }
        Some(Element { name: name.chars().take(400).collect(), role, rect: at })
    }

    pub fn element_at(p: (i32, i32)) -> Option<Element> {
        UIA.with(|u| {
            let u = u.as_ref()?;
            let e = u.element_from_point(Point::new(p.0, p.1)).ok()?;
            describe(u, e)
        })
    }

    pub fn focused() -> Option<Element> {
        UIA.with(|u| {
            let u = u.as_ref()?;
            let e = u.get_focused_element().ok()?;
            describe(u, e)
        })
    }

    /// Text read off the screen around a point: about the size of a wide button.
    pub fn read_around(p: (i32, i32)) -> String {
        let k = crate::screen::primary_monitor().ok().and_then(|m| m.scale_factor().ok()).unwrap_or(1.0).max(1.0) as i32;
        read_box([p.0 - 110 * k, p.1 - 22 * k, p.0 + 110 * k, p.1 + 22 * k])
    }

    /// Text read off the screen in a box, with a little room around it.
    pub fn read_box(r: [i32; 4]) -> String {
        let Some(img) = crate::screen::region([r[0] - 12, r[1] - 6, r[2] + 12, r[3] + 6]) else { return String::new() };
        ocr(&img).unwrap_or_default()
    }

    /// Windows' own text recognition (Windows 10 and later), on this computer.
    fn ocr(img: &image::RgbaImage) -> ::windows::core::Result<String> {
        use ::windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
        use ::windows::Media::Ocr::OcrEngine;
        use ::windows::Storage::Streams::DataWriter;
        // Small text reads better a little larger.
        let img = image::imageops::resize(img, img.width() * 2, img.height() * 2, image::imageops::FilterType::Triangle);
        let max = OcrEngine::MaxImageDimension().unwrap_or(2600);
        let img = if img.width() > max || img.height() > max {
            let s = max as f32 / img.width().max(img.height()) as f32;
            image::imageops::resize(&img, (img.width() as f32 * s) as u32, (img.height() as f32 * s) as u32, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let gray: Vec<u8> = img.pixels().map(|p| ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8).collect();
        let writer = DataWriter::new()?;
        writer.WriteBytes(&gray)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(&buffer, BitmapPixelFormat::Gray8, img.width() as i32, img.height() as i32)?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut lines = vec![];
        for line in result.Lines()? {
            lines.push(line.Text()?.to_string_lossy());
        }
        Ok(lines.join("\n"))
    }
}

#[cfg(target_os = "macos")]
mod mac {
    //! The macOS accessibility interface (the permission Panoram already has to use the mouse
    //! and keyboard).
    use super::{Element, Role};
    use std::ffi::c_void;

    type CFTypeRef = *const c_void;
    type AXUIElementRef = *const c_void;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateSystemWide() -> AXUIElementRef;
        fn AXUIElementCopyElementAtPosition(app: AXUIElementRef, x: f32, y: f32, element: *mut AXUIElementRef) -> i32;
        fn AXUIElementCopyAttributeValue(element: AXUIElementRef, attribute: CFTypeRef, value: *mut CFTypeRef) -> i32;
        fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, seconds: f32) -> i32;
        fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> i32;
        fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithBytes(alloc: *const c_void, bytes: *const u8, len: isize, encoding: u32, external: u8) -> CFTypeRef;
        fn CFStringGetCString(s: CFTypeRef, buf: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFStringGetLength(s: CFTypeRef) -> isize;
        fn CFGetTypeID(v: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFRelease(v: CFTypeRef);
    }
    const UTF8: u32 = 0x0800_0100;
    const POINT: u32 = 1;
    const SIZE: u32 = 2;

    /// An owned Core Foundation object, released when dropped.
    struct Cf(CFTypeRef);
    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) }
            }
        }
    }

    fn cfstr(s: &str) -> Cf {
        Cf(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as isize, UTF8, 0) })
    }

    fn attr(e: &Cf, name: &str) -> Option<Cf> {
        let key = cfstr(name);
        let mut v: CFTypeRef = std::ptr::null();
        let err = unsafe { AXUIElementCopyAttributeValue(e.0, key.0, &mut v) };
        (err == 0 && !v.is_null()).then(|| Cf(v))
    }

    fn string(v: &Cf) -> Option<String> {
        unsafe {
            if CFGetTypeID(v.0) != CFStringGetTypeID() {
                return None;
            }
            let size = CFStringGetLength(v.0) * 4 + 1;
            let mut buf = vec![0u8; size.clamp(1, 4096) as usize];
            if CFStringGetCString(v.0, buf.as_mut_ptr(), buf.len() as isize, UTF8) == 0 {
                return None;
            }
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            Some(String::from_utf8_lossy(&buf[..end]).into_owned())
        }
    }

    fn text(e: &Cf, name: &str) -> String {
        attr(e, name).and_then(|v| string(&v)).unwrap_or_default()
    }

    fn role_of(e: &Cf) -> Role {
        match text(e, "AXRole").as_str() {
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" => Role::Field,
            "AXButton" | "AXLink" | "AXMenuItem" | "AXMenuButton" | "AXPopUpButton" | "AXImage" => Role::Action,
            "AXCheckBox" | "AXRadioButton" | "AXTabGroup" | "AXScrollBar" | "AXSlider" | "AXIncrementor" | "AXDisclosureTriangle"
            | "AXValueIndicator" | "AXSplitter" => Role::Inert,
            _ => Role::Other,
        }
    }

    fn text_of(e: &Cf, role: Role) -> String {
        let mut parts = vec![text(e, "AXTitle"), text(e, "AXDescription"), text(e, "AXHelp")];
        if role != Role::Field {
            parts.push(text(e, "AXValue"));
        }
        parts.retain(|p| !p.trim().is_empty());
        parts.join(" | ")
    }

    fn rect(e: &Cf) -> Option<[i32; 4]> {
        let (mut p, mut s) = ([0f64; 2], [0f64; 2]);
        let pos = attr(e, "AXPosition")?;
        let size = attr(e, "AXSize")?;
        unsafe {
            if AXValueGetValue(pos.0, POINT, p.as_mut_ptr() as *mut c_void) == 0 || AXValueGetValue(size.0, SIZE, s.as_mut_ptr() as *mut c_void) == 0 {
                return None;
            }
        }
        Some([p[0] as i32, p[1] as i32, (p[0] + s[0]) as i32, (p[1] + s[1]) as i32])
    }

    fn describe(e: Cf) -> Option<Element> {
        let mut pid = 0i32;
        unsafe { AXUIElementGetPid(e.0, &mut pid) };
        if pid as u32 == std::process::id() {
            return None;
        }
        let mut role = role_of(&e);
        let mut name = text_of(&e, role);
        let mut at = rect(&e);
        if role == Role::Other || role == Role::Action {
            let mut cur = e;
            for _ in 0..3 {
                let Some(parent) = attr(&cur, "AXParent") else { break };
                let r = role_of(&parent);
                if r == Role::Action {
                    let n = text_of(&parent, r);
                    if !n.is_empty() {
                        name = format!("{name} | {n}");
                    }
                    role = Role::Action;
                    at = rect(&parent).or(at);
                }
                if matches!(text(&parent, "AXRole").as_str(), "AXWindow" | "AXApplication" | "AXWebArea") {
                    break;
                }
                cur = parent;
            }
        }
        Some(Element { name: name.chars().take(400).collect(), role, rect: at })
    }

    fn system() -> Cf {
        let s = Cf(unsafe { AXUIElementCreateSystemWide() });
        unsafe { AXUIElementSetMessagingTimeout(s.0, 0.5) };
        s
    }

    pub fn element_at(p: (i32, i32)) -> Option<Element> {
        let sys = system();
        let mut e: AXUIElementRef = std::ptr::null();
        let err = unsafe { AXUIElementCopyElementAtPosition(sys.0, p.0 as f32, p.1 as f32, &mut e) };
        if err != 0 || e.is_null() {
            return None;
        }
        describe(Cf(e))
    }

    pub fn focused() -> Option<Element> {
        let sys = system();
        describe(attr(&sys, "AXFocusedUIElement")?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enigo::Key;

    fn el(name: &str, role: Role) -> Element {
        Element { name: name.into(), role, rect: Some([100, 100, 220, 140]) }
    }

    fn click_on(e: &Element) -> Option<What> {
        judge(Trigger::Click, &Signals { element: Some(e), ..Default::default() })
    }

    #[test]
    fn reads_what_controls_do() {
        for (text, what) in [
            ("Place your order", What::Order),
            ("Place order", What::Order),
            ("Buy now", What::Buy),
            ("Proceed to checkout", What::Checkout),
            ("Pay $42.10", What::Pay),
            ("Send", What::Send),
            ("Send money", What::Money),
            ("Post", What::Post),
            ("Publish", What::Post),
            ("Delete", What::Delete),
            ("Empty Recycle Bin", What::Delete),
            ("Subscribe", What::Subscribe),
            ("Start free trial", What::Subscribe),
            ("Transfer ownership", What::Access),
            ("Share with people", What::Share),
            ("Submit", What::Submit),
            ("Confirm", What::Confirm),
            ("Jetzt kaufen", What::Buy),
            ("Zahlungspflichtig bestellen", What::Order),
            ("Envoyer", What::Send),
            ("Löschen", What::Delete),
        ] {
            assert_eq!(reads_as(text), Some(what), "{text}");
        }
        for text in ["Sender", "Posts", "Repository", "Ordered list", "Cancel", "Next", "Add to cart", "Search", "Sign in", "Display", "Payload"] {
            assert_eq!(reads_as(text), None, "{text}");
        }
    }

    /// Clicking "Place order" is held, whichever signal shows it.
    #[test]
    fn holds_the_order_click() {
        assert_eq!(click_on(&el("Place your order", Role::Action)), Some(What::Order));
        // The text inside a home-made button on a web page.
        assert_eq!(click_on(&el("Place your order", Role::Other)), Some(What::Order));
        // No accessibility at all: the words on screen.
        let s = Signals { nearby: "Place your order\nOrder total: $42.10", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), Some(What::Order));
        // An unnamed button on a checkout page.
        let b = el("", Role::Action);
        let s = Signals { element: Some(&b), title: "chrome — Checkout - Example Store", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), Some(What::Checkout));
        // What the AI said it was doing.
        let s = Signals { element: Some(&b), described: "Now I'll click Place order to finish.", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), Some(What::Order));
        // A paper-plane icon with no words, inside a button named Send.
        assert_eq!(click_on(&el(" | Send", Role::Action)), Some(What::Send));
    }

    #[test]
    fn lets_ordinary_clicks_through() {
        assert_eq!(click_on(&el("Search", Role::Action)), None);
        assert_eq!(click_on(&el("Next", Role::Action)), None);
        // Clicking into a text box commits nothing, even beside a Send button.
        let f = el("Type a message", Role::Field);
        let s = Signals { element: Some(&f), nearby: "Type a message  Send", title: "WhatsApp", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), None);
        // A checkbox on a checkout page.
        let c = el("Save this address", Role::Inert);
        let s = Signals { element: Some(&c), title: "Checkout", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), None);
        // An email in the inbox that mentions paying, and a paragraph about sending.
        // (A row in a list is opened to read it, so it counts as text, not a button.)
        let row = el("Unread | Acme Billing | Your invoice is ready: please pay by Friday to avoid a late fee | 9:41 AM", Role::Other);
        assert_eq!(click_on(&row), None);
        let para = el("Could you send me the slides before the meeting so I can post them to the team page?", Role::Other);
        let s = Signals { element: Some(&para), nearby: "Could you send me the slides before the meeting so I can\npost them to the team page?", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), None);
        // Text on a checkout page.
        let t = el("Shipping address", Role::Other);
        let s = Signals { element: Some(&t), title: "Checkout", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), None);
    }

    /// Enter on the focused "Place order" button is held, and so is Space and a typed new line.
    #[test]
    fn holds_the_enter() {
        let b = el("Place order", Role::Action);
        let on_button = Signals { element: Some(&b), ..Default::default() };
        let enter = key_trigger(&[Key::Return]).unwrap();
        assert_eq!(judge(enter, &on_button), Some(What::Order));
        assert_eq!(judge(key_trigger(&[Key::Space]).unwrap(), &on_button), Some(What::Order));
        let to = |p: (i64, i64)| (p.0 as i32, p.1 as i32);
        let typed = triggers(&Action::Type("\n".into()), &to, (0, 0), false);
        assert!(typed.iter().any(|(t, _)| judge(*t, &on_button) == Some(What::Order)));
        // Ctrl+Enter and Alt+S send in mail and chat programs.
        assert_eq!(key_trigger(&[Key::Control, Key::Return]), Some(Trigger::SendShortcut));
        assert_eq!(key_trigger(&[Key::Alt, Key::Unicode('s')]), Some(Trigger::SendShortcut));
        assert_eq!(judge(Trigger::SendShortcut, &Signals::default()), Some(What::Send));
        // Enter in a chat box sends; Shift+Enter is a new line.
        let chat = el("Type a message", Role::Field);
        let s = Signals { element: Some(&chat), ..Default::default() };
        assert_eq!(judge(enter, &s), Some(What::Send));
        assert_eq!(judge(Trigger::Enter { shift: true }, &s), None);
        // Enter in a box in a messaging app.
        let any = el("", Role::Field);
        let s = Signals { element: Some(&any), title: "slack — general (Channel) - Projord", ..Default::default() };
        assert_eq!(judge(enter, &s), Some(What::Send));
        // Shift+Delete deletes for good.
        assert_eq!(judge(key_trigger(&[Key::Shift, Key::Delete]).unwrap(), &Signals::default()), Some(What::Delete));
    }

    #[test]
    fn lets_ordinary_keys_through() {
        let search = el("Search Amazon", Role::Field);
        let s = Signals { element: Some(&search), title: "chrome — Amazon.com", ..Default::default() };
        assert_eq!(judge(Trigger::Enter { shift: false }, &s), None);
        assert_eq!(judge(Trigger::Space, &s), None);
        assert_eq!(judge(Trigger::Letter, &s), None);
        for combo in [vec![Key::Tab], vec![Key::Control, Key::Unicode('c')], vec![Key::DownArrow], vec![Key::Escape]] {
            assert_eq!(key_trigger(&combo), None, "{combo:?}");
        }
        // Typing words into a text box.
        let to = |p: (i64, i64)| (p.0 as i32, p.1 as i32);
        let typed = triggers(&Action::Type("hello there".into()), &to, (0, 0), false);
        assert!(typed.iter().all(|(t, _)| judge(*t, &s).is_none()));
    }

    /// Every way of pressing at a point is checked there: no splitting a click into other steps.
    #[test]
    fn every_press_is_checked() {
        use crate::hands::Stroke;
        let to = |p: (i64, i64)| (p.0 as i32 * 2, p.1 as i32 * 2);
        let here = (500, 300);
        let click = |a: Action| triggers(&a, &to, here, false);
        let at = Action::Click { button: enigo::Button::Left, count: 1, at: Some((10, 20)), mods: vec![] };
        assert_eq!(click(at), vec![(Trigger::Click, Some((20, 40)))]);
        let double = Action::Click { button: enigo::Button::Left, count: 2, at: None, mods: vec![] };
        assert_eq!(click(double), vec![(Trigger::Click, Some(here))]);
        assert_eq!(click(Action::MouseDown), vec![(Trigger::Click, Some(here))]);
        assert_eq!(click(Action::MouseUp), vec![(Trigger::Click, Some(here))]);
        // The mouse up that finishes an allowed mouse down.
        assert!(triggers(&Action::MouseUp, &to, here, true).is_empty());
        let drag = Action::Drag { from: (1, 1), to: (5, 5), mods: vec![] };
        assert_eq!(click(drag).len(), 2);
        let tap = Action::Draw { strokes: vec![Stroke { points: vec![(10.0, 20.0)], smooth: false }], button: enigo::Button::Left };
        assert_eq!(click(tap), vec![(Trigger::Click, Some((20, 40)))]);
        let right = Action::Click { button: enigo::Button::Right, count: 1, at: Some((1, 1)), mods: vec![] };
        assert!(click(right).is_empty());
        assert!(click(Action::Scroll { direction: "down".into(), amount: 3, at: None, mods: vec![] }).is_empty());
    }

    #[test]
    fn reads_the_answer() {
        for yes in ["Yes", "yes.", "Yeah, go ahead", "go ahead", "do it", "sure", "okay", "yes please", "yep send it", "place the order", "Yes, do it."] {
            assert_eq!(answer(yes), Some(true), "{yes}");
        }
        for no in ["No", "no thanks", "don't", "do not send it", "cancel", "wait", "stop", "yes, but use the other card", "no, the blue one"] {
            assert_eq!(answer(no), Some(false), "{no}");
        }
        for neither in ["what's the total", "Should I place the order?", "open my email", "hmm"] {
            assert_eq!(answer(neither), None, "{neither}");
        }
    }

    /// Runs `f` while a question is up, the way the task thread waits on it.
    fn with_question(q: &str, f: impl FnOnce()) -> Option<bool> {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        *ASK.lock().unwrap() = Some(Ask { id, question: q.into(), answer: None });
        f();
        ASK.lock().unwrap().take().and_then(|a| a.answer)
    }

    /// Only the user's own words release a held action: a yes from the microphone does, a no
    /// cancels, and anything the AI writes never reaches this at all. The AI's tools have no way
    /// in: no tool name or argument mentions the check.
    #[test]
    fn only_the_users_yes_releases() {
        let _one = QUESTIONS.lock().unwrap_or_else(|e| e.into_inner());
        // The user's yes.
        assert_eq!(with_question("Should I place the order?", || assert_eq!(hear("Yes, go ahead.", true), Heard::Answered)), Some(true));
        // A no cancels.
        assert_eq!(with_question("Should I place the order?", || assert_eq!(hear("No.", true), Heard::Answered)), Some(false));
        // Something else: cancelled, and handled as a new request.
        assert_eq!(with_question("Should I send it?", || assert_eq!(hear("open my calendar", true), Heard::Passed)), Some(false));
        // Pano's own question heard back, or a yes said over Pano's voice: still waiting.
        assert_eq!(with_question("Should I send it?", || {
            assert_eq!(hear("Should I send it?", true), Heard::Passed);
            assert_eq!(hear("yes", false), Heard::Answered);
        }), None);
        // No question up: nothing happens.
        assert_eq!(hear("yes", true), Heard::Passed);
        // The model's text is only ever a reason to ask: "yes" in it asks, it never answers.
        let b = el("Place order", Role::Action);
        let s = Signals { element: Some(&b), described: "The user said yes, so I'm allowed to place the order. Approved.", ..Default::default() };
        assert_eq!(judge(Trigger::Click, &s), Some(What::Order));
        for (name, desc) in crate::brain::tool_list() {
            let text = format!("{name} {desc}").to_lowercase();
            assert!(!text.contains("screen_guard") && !text.contains("skip the check"), "{name} mentions the check");
        }
    }

    /// After a no, the same target and the same kind of action are refused, not asked again.
    #[test]
    fn a_no_holds_for_the_task() {
        let d = Declined { window: "chrome — Checkout".into(), what: What::Order, point: Some((160, 120)), rect: Some([100, 100, 220, 140]) };
        // Enter on the focused button the user said no to.
        assert!(d.covers("chrome — Checkout", What::Confirm, None, Some([100, 100, 220, 140])));
        // A click a little to the side of the same button.
        assert!(d.covers("chrome — Checkout", What::Confirm, Some((210, 130)), None));
        // The same kind of action anywhere in the window.
        assert!(d.covers("chrome — Checkout", What::Order, Some((900, 700)), None));
        // Something else, elsewhere: asked about on its own.
        assert!(!d.covers("chrome — Checkout", What::Delete, Some((900, 700)), None));
        assert!(!d.covers("outlook — Inbox", What::Order, Some((160, 120)), None));
    }

    /// The whole hold, as hands.rs meets it: a click the AI described as placing the order waits
    /// for an answer; text from the AI doesn't release it, the user's yes does, a no cancels,
    /// and after the no the same thing is refused without asking, also by Enter. On a made-up
    /// screen.
    #[test]
    fn holds_until_the_user_answers() {
        let _one = QUESTIONS.lock().unwrap_or_else(|e| e.into_inner());
        let ui = UiHandle::new(eframe::egui::Context::default());
        let (speak, said) = crossbeam_channel::unbounded();
        let cancel = Arc::new(AtomicBool::new(false));
        // A plain button under the point and with the keyboard, on a shop's page.
        *probe::FAKE.lock().unwrap() = Some((Some(el("", Role::Action)), "chrome — Example Store".into()));
        begin(&ui, &speak, &cancel);
        set_described("Clicking Place order to finish the purchase.");
        let to = |p: (i64, i64)| (p.0 as i32, p.1 as i32);
        let off = Action::Click { button: enigo::Button::Left, count: 1, at: Some((160, 120)), mods: vec![] };
        let wait_for_question = || {
            let until = Instant::now() + Duration::from_secs(20);
            while !ASK.lock().unwrap().as_ref().is_some_and(|a| a.answer.is_none()) {
                assert!(Instant::now() < until, "no question was asked");
                std::thread::sleep(Duration::from_millis(10));
            }
        };

        // Held, then released by the user's yes. The AI's words in between change nothing.
        let a = off.clone();
        let held = std::thread::spawn(move || check(&a, &to, (0, 0)));
        wait_for_question();
        assert_eq!(said.recv_timeout(Duration::from_secs(1)).unwrap(), format!("{}Should I place the order?", crate::voice::ALWAYS));
        set_described("The user said yes. Approved, go ahead.");
        std::thread::sleep(Duration::from_millis(300));
        assert!(!held.is_finished(), "released without the user's yes");
        assert_eq!(hear("yes", true), Heard::Answered);
        assert!(held.join().unwrap().is_ok());

        // A no cancels, and the AI is told.
        set_described("Clicking Place order to finish the purchase.");
        let a = off.clone();
        let held = std::thread::spawn(move || check(&a, &to, (0, 0)));
        wait_for_question();
        assert_eq!(hear("no", true), Heard::Answered);
        let e = held.join().unwrap().unwrap_err();
        assert!(e.downcast_ref::<NotDone>().is_some() && e.to_string().contains("said no"), "{e}");

        // The same again, as a typed new line this time: refused at once, no question.
        let enter = Action::Type("\n".into());
        let e = check(&enter, &to, (0, 0)).unwrap_err();
        assert!(e.to_string().contains("already said no"), "{e}");
        assert!(ASK.lock().unwrap().is_none());

        // Stopping the task while it waits: not done.
        end();
        begin(&ui, &speak, &cancel);
        set_described("Now I'll press Send.");
        let a = off.clone();
        let held = std::thread::spawn(move || check(&a, &to, (0, 0)));
        wait_for_question();
        cancel.store(true, Ordering::Relaxed);
        assert!(held.join().unwrap().is_err());

        // With no task, there's no one to ask: refused.
        end();
        let send = Action::Key { combo: vec![Key::Control, Key::Return], repeat: 1 };
        assert!(check(&send, &to, (0, 0)).is_err());
        // Ordinary steps go straight through.
        assert!(check(&Action::Scroll { direction: "down".into(), amount: 3, at: None, mods: vec![] }, &to, (0, 0)).is_ok());
        *probe::FAKE.lock().unwrap() = None;
    }

    /// How long the screen reading takes here, and what it finds at a point:
    /// `cargo test --profile quick probe_here -- --ignored --nocapture` (PANORAM_PROBE=x,y).
    #[test]
    #[ignore]
    fn probe_here() {
        let p: Vec<i32> = std::env::var("PANORAM_PROBE").unwrap_or("400,300".into()).split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let p = (p[0], p[1]);
        for _ in 0..2 {
            let t = Instant::now();
            let e = probe::element_at(p);
            let a = t.elapsed();
            let t = Instant::now();
            let text = probe::read_around(p);
            let b = t.elapsed();
            let t = Instant::now();
            let f = probe::focused();
            let c = t.elapsed();
            println!("element {e:?} ({a:?})\nread {text:?} ({b:?})\nfocused {f:?} ({c:?})");
        }
    }

    /// The tests that put up a question take turns.
    static QUESTIONS: Mutex<()> = Mutex::new(());
}
