//! The one door for risky actions: every way Panoram or the AI could send, pay, delete, give
//! access, sign in, upload, enter a secret or do anything else hard to take back goes through
//! here. The rule, in plain words, is in [docs/ACTIONS.md](../docs/ACTIONS.md); this module is
//! where the code meets it.
//!
//! - Presses on the screen (hands.rs): [`press`]. Refused unless the AI asked first
//!   ([`request`], the [`REQUEST_TOOL`]) and the user said yes out loud; secrets never typed.
//! - Direct commands (a connected service's tools): the call itself is the
//!   named request, so [`ask_for_call`] / [`ask_for_background`] put the same spoken question
//!   before it runs; [`command_needs_yes`] decides which do.
//! - The fast game player and learned models, which can't ask: [`fast_press_ok`] (clicks) and
//!   [`fast_key_press_ok`] (a learned model's keys); before projord-game plays a game anti-cheat
//!   watches: [`ask_to_play_watched`].
//!
//! What decides lives in screen_guard/ (presses, the kinds, permits, the question and the
//! user's answer) and guard.rs (which commands need a yes). Nothing else asks for a yes before
//! an AI action, and nothing else sends input for the AI: the `one_door` test below fails when a
//! new path does.

use crate::hands::Action;
use crate::ui_state::UiHandle;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

/// How long the door's question waits for the user; silence is a no.
pub const ASK_TIMEOUT: Duration = crate::screen_guard::ASK_TIMEOUT;

pub use crate::screen_guard::{fast_key_press_ok, fast_keys_ok, fast_press_ok, request, request_schema, set_repeating, REQUEST_DESC, REQUEST_TOOL};

/// Something was stopped or let go (lanes.rs): a lane waiting for the door, or for an answer,
/// looks again at once. One spoken question is up at a time; the next lane waits for it.
pub fn wake() {
    crate::screen_guard::wake()
}

/// Before any click, key or typing the AI asks for (hands.rs).
pub fn press(action: &Action, to_input: &dyn Fn((i64, i64)) -> (i32, i32), here: (i32, i32)) -> anyhow::Result<()> {
    crate::screen_guard::check(action, to_input, here)
}

/// What a direct command (a connected service's tool call) would do that needs a yes, or None.
pub fn command_needs_yes(tool: &str) -> Option<String> {
    crate::guard::needs_yes(tool)
}

/// The spoken question before a direct command the AI called in a task: the call is the request,
/// and only the user's own spoken yes lets it run.
pub fn ask_for_call(question: &str, doing: &str) -> anyhow::Result<()> {
    crate::screen_guard::ask_spoken(question, doing)
}

/// The same outside a task, for something the user asked for by voice that's hard to take back:
/// connecting a service the user named (connectors/mod.rs), deleting their Projord account
/// (care.rs, a delete: the account switches off at once and is deleted in 30 days).
pub fn ask_for_background(ui: &UiHandle, speak: &crate::voice::Speak, cancel: &Arc<AtomicBool>, question: &str, doing: &str, timeout: Duration) -> anyhow::Result<()> {
    crate::screen_guard::ask_spoken_from(ui, speak, cancel, question, doing, timeout)
}

/// A service's sign-in page just opened (connectors/mod.rs): Pano offers to click through it. A
/// yes covers that sign-in, not one press; what it leaves out still asks
/// (screen_guard/permit.rs `SignInPass`). A sign-in anywhere else gets the same yes through
/// [`request`]. `over` is set, and [`wake`] called, when the sign-in ends.
pub fn offer_sign_in(service: &str, address: &str, over: &Arc<AtomicBool>) -> anyhow::Result<String> {
    crate::screen_guard::offer_sign_in(service, address, over)
}

/// Before pairing a model on this computer (local.rs): from then on Panoram sends that program
/// what the AI is given (the conversation, the screen), and trusts the program listening there.
/// Pano asks by the model's name, out loud, and only the person's spoken yes pairs it. `listen`
/// gives the next thing said (None: nothing said in time, or Panoram stopped). An answer that's
/// neither yes nor no is asked once more. Some(true) only for a yes; None when nothing was said.
pub fn ask_to_pair(ui: &UiHandle, say: &dyn Fn(&str), question: &str, listen: &mut dyn FnMut() -> Option<String>) -> Option<bool> {
    for _ in 0..2 {
        ui.notice(question.to_string(), crate::ui_state::Tone::Confirm, &[]);
        say(&crate::voice::toned(crate::intonation::Tone::Careful, question));
        let heard = listen()?;
        ui.user(heard.clone());
        if let Some(yes) = crate::screen_guard::answer(&heard) {
            ui.log(format!("Pairing {}: {}", question, if yes { "yes" } else { "no" }));
            return Some(yes);
        }
    }
    Some(false)
}

/// Before projord-game plays a game that anti-cheat watches (game.rs): playing is the person's
/// choice and risk, so it asks once, naming what it found, and only their spoken yes lets it play
/// that game in that window. Panoram's overlay still never loads into such a game (ingame.rs).
pub fn ask_to_play_watched(game: &str, found: &str) -> anyhow::Result<()> {
    crate::screen_guard::ask_spoken(
        &format!("{game} has anti-cheat ({found}). It may flag or ban your account if I play. Should I play anyway?"),
        &format!("play {game}, which anti-cheat watches"),
    )
}

/// Before the AI opens a page whose address it built (agent.rs `open_page`): asked about only
/// when the address carries something Panoram saw (on the screen, on the clipboard, in a file
/// read this task) that the user didn't say, and it isn't on this computer. Links the user asked
/// for, and links clicked on a page, aren't asked about (owner, Dec 23).
pub fn open_page(url: &str) -> anyhow::Result<()> {
    if crate::guard::on_this_computer(url) {
        return Ok(());
    }
    let words = crate::screen_guard::user_words();
    let clipboard = crate::connect::clipboard_text().unwrap_or_default();
    let screen = crate::screen_guard::read::read_window().unwrap_or_default();
    let files = crate::screen_guard::reads().join("\n");
    let seen = [("the screen", screen.as_str()), ("the clipboard", clipboard.as_str()), ("a file", files.as_str())];
    let Some(from) = crate::guard::carries(url, &words, &seen) else { return Ok(()) };
    let host = url.split_once("://").map(|(_, r)| r).unwrap_or(url).split(['/', '?', '#']).next().unwrap_or(url).trim_start_matches("www.").to_string();
    crate::screen_guard::ask_spoken(&format!("Should I open a page on {host}? Its address carries something from {from}."), &format!("open a page on {host}"))
}

/// Text read from a file in this task (sheets.rs `read_file`), for [`open_page`].
pub fn note_read(text: &str) {
    crate::screen_guard::note_read(text)
}

/// What a write into a file or a sheet would do (owner, Dec 23: the door judges the action in
/// context, not the program).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Write {
    /// Rows or cells added where there was nothing.
    pub adds: u64,
    /// Cells with something in them that would be replaced.
    pub overwrites: u64,
    /// Rows, sheets or files removed.
    pub removes: u64,
    /// Whether it can be undone afterwards (a backup copy, or the program's own undo).
    pub can_undo: bool,
}

/// The question a write needs before it goes ahead, or None when it's ordinary: adding where there
/// was nothing, in a way that can be undone. Replacing or removing anything, or a write that
/// can't be undone, is asked about, with how much it touches.
pub fn write_question(w: &Write, place: &str) -> Option<String> {
    let rows = |n: u64| if n == 1 { "1 row".to_string() } else { format!("{n} rows") };
    let cells = |n: u64| if n == 1 { "1 cell".to_string() } else { format!("{n} cells") };
    if w.overwrites > 0 {
        return Some(format!("This replaces what's in {} in {place}. Should I go ahead?", cells(w.overwrites)));
    }
    if w.removes > 0 {
        return Some(format!("This removes {} from {place}. Should I go ahead?", rows(w.removes)));
    }
    if !w.can_undo {
        return Some(format!("I can't undo this one. Should I add {} to {place}?", rows(w.adds)));
    }
    None
}

/// A write the AI asked for: goes ahead at once when it's ordinary ([`write_question`]), and
/// otherwise only on the user's spoken yes, as for any direct command.
pub fn write(w: &Write, place: &str) -> anyhow::Result<()> {
    match write_question(w, place) {
        None => Ok(()),
        Some(q) => crate::screen_guard::ask_spoken(&q, &format!("change {place}")),
    }
}

/// [`write`] outside a task (a saved task started by voice or by its trigger: saved.rs), asked
/// out loud through Panoram's window and voice.
pub fn write_from(ui: &UiHandle, speak: &crate::voice::Speak, cancel: &Arc<AtomicBool>, w: &Write, place: &str) -> anyhow::Result<()> {
    match write_question(w, place) {
        None => Ok(()),
        Some(q) => crate::screen_guard::ask_spoken_from(ui, speak, cancel, &q, &format!("change {place}"), ASK_TIMEOUT),
    }
}

/// The question moving files needs (copies.rs): a move removes each source, and replacing files
/// already at the destination removes what was there. None for a copy into free names.
pub fn files_question(removes: u64, replaces: u64, place: &str) -> Option<String> {
    let files = |n: u64| if n == 1 { "1 file".to_string() } else { format!("{n} files") };
    let place = std::path::Path::new(place).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| place.to_string());
    match (removes, replaces) {
        (0, 0) => None,
        (m, 0) => Some(format!("This moves {} into {place}, removing them where they are now. Should I go ahead?", files(m))),
        (0, r) => Some(format!("This replaces {} in {place}. Should I go ahead?", files(r))),
        (m, r) => Some(format!("This moves {} into {place}, removing them where they are now, and replaces {} there. Should I go ahead?", files(m), files(r))),
    }
}

/// Before moving or replacing files in a task, on the user's spoken yes.
pub fn files(removes: u64, replaces: u64, place: &str) -> anyhow::Result<()> {
    match files_question(removes, replaces, place) {
        None => Ok(()),
        Some(q) => crate::screen_guard::ask_spoken(&q, &format!("move files into {place}")),
    }
}

/// [`files`] outside a task (saved.rs).
pub fn files_from(ui: &UiHandle, speak: &crate::voice::Speak, cancel: &Arc<AtomicBool>, removes: u64, replaces: u64, place: &str) -> anyhow::Result<()> {
    match files_question(removes, replaces, place) {
        None => Ok(()),
        Some(q) => crate::screen_guard::ask_spoken_from(ui, speak, cancel, &q, &format!("move files into {place}"), ASK_TIMEOUT),
    }
}

/// Setting up something that keeps happening by itself (a `standing_rule`): a saved task's
/// trigger, an automation that sends (saved.rs). The question names exactly what it covers, and
/// only the user's spoken yes sets it up.
pub fn ask_standing(question: &str, doing: &str) -> anyhow::Result<()> {
    crate::screen_guard::ask_spoken(question, doing)
}

/// Calls to a connected service that a yes already covers: an automation's standing rule
/// (saved.rs, the one caller, checked by `one_door`) or one batch question ([`ask_batch`]).
/// Each covers one call with exactly these arguments, once.
static PASSES: std::sync::Mutex<Vec<(String, String, String)>> = std::sync::Mutex::new(Vec::new());

fn pass_key(service: &str, tool: &str, args: &serde_json::Value) -> (String, String, String) {
    (service.to_lowercase(), tool.to_string(), serde_json::to_string(args).unwrap_or_default())
}

/// An automation's run, after saved.rs checked the send is exactly what its standing yes named.
pub fn standing_pass(service: &str, tool: &str, args: &serde_json::Value) {
    PASSES.lock().unwrap_or_else(|e| e.into_inner()).push(pass_key(service, tool, args));
}

/// Takes back a pass that wasn't used.
pub fn standing_revoke(service: &str, tool: &str, args: &serde_json::Value) {
    let k = pass_key(service, tool, args);
    let mut p = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = p.iter().position(|x| *x == k) {
        p.remove(i);
    }
}

/// Whether a yes already covers this exact call (connectors/mod.rs `call_remote`), using it up.
pub fn take_pass(service: &str, tool: &str, args: &serde_json::Value) -> bool {
    let k = pass_key(service, tool, args);
    let mut p = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    match p.iter().position(|x| *x == k) {
        Some(i) => {
            p.remove(i);
            true
        }
        None => false,
    }
}

/// One question for many calls of one tool (a batch of records to create, mails to send), naming
/// how many; the yes covers exactly those calls, each once (connectors/batch.rs).
pub fn ask_batch(question: &str, doing: &str, service: &str, tool: &str, calls: &[serde_json::Value]) -> anyhow::Result<()> {
    crate::screen_guard::ask_spoken(question, doing)?;
    let mut p = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    p.extend(calls.iter().map(|a| pass_key(service, tool, a)));
    Ok(())
}

/// Takes back what's left of a batch's passes once it ends.
pub fn end_batch(service: &str, tool: &str, calls: &[serde_json::Value]) {
    for a in calls {
        standing_revoke(service, tool, a);
    }
}

/// After `buy`'s yes, the checkout page's own Pay press goes through once (connectors/builtin.rs).
pub fn allow_checkout(order: &str) {
    crate::tone::note(crate::tone::Moment::Money);
    crate::screen_guard::allow_checkout(order)
}

/// After `shop_checkout`'s yes (shop/pay.rs), the store's checkout presses go through, on that
/// store's site (`store`, "partsgeek.com"); placing the order isn't among them.
pub fn allow_store_checkout(store: &str, about: &str) {
    crate::screen_guard::allow_store(store, about, crate::screen_guard::CHECKOUT_KINDS)
}

/// After `shop_buy`'s yes to the final total, placing that order goes through once on the store's
/// site: one yes for one purchase.
pub fn allow_store_order(store: &str, about: &str) {
    crate::tone::note(crate::tone::Moment::Money);
    crate::screen_guard::allow_store(store, about, crate::screen_guard::ORDER_KINDS)
}

/// Whether the page in front shows any of `texts` (a total, as stores write it). None when the
/// page can't be read.
pub fn page_shows(texts: &[String]) -> Option<bool> {
    let page = crate::screen_guard::read::read_window()?;
    Some(texts.iter().any(|t| page.contains(t.as_str())))
}

/// `fill_payment` with the person's saved card (way 3): their password manager fills it. Only on
/// the store's site, under the yes to that purchase.
pub fn fill_saved_card(manager: &str) -> anyhow::Result<()> {
    crate::screen_guard::fill_saved_card(manager)
}

/// `fill_payment` from a single-use card token (way 2): Panoram's code types the values into the
/// payment form; the AI never sees them. Only on the store's site, under the yes to that purchase.
pub fn fill_card_token(values: &[&str]) -> anyhow::Result<()> {
    crate::screen_guard::fill_card_fields(values)
}

#[cfg(test)]
mod tests {
    use super::{files_question, write_question, Write};

    #[test]
    fn moving_files_asks_with_how_many() {
        assert_eq!(files_question(0, 0, "C:/Backup"), None, "a copy into free names is ordinary");
        assert_eq!(files_question(12, 0, "C:/Backup").unwrap(), "This moves 12 files into Backup, removing them where they are now. Should I go ahead?");
        assert_eq!(files_question(0, 1, "/home/a/Backup").unwrap(), "This replaces 1 file in Backup. Should I go ahead?");
    }

    #[test]
    fn a_pass_covers_one_exact_call_once() {
        let args = serde_json::json!({ "to": "dana@x.com", "subject": "Report" });
        super::standing_pass("Gmail", "send", &args);
        assert!(!super::take_pass("Gmail", "send", &serde_json::json!({ "to": "eve@x.com", "subject": "Report" })));
        assert!(super::take_pass("gmail", "send", &args));
        assert!(!super::take_pass("Gmail", "send", &args), "used up");
    }

    #[test]
    fn writes_are_judged_by_what_they_do() {
        let add = Write { adds: 40, can_undo: true, ..Default::default() };
        assert_eq!(write_question(&add, "Sales.xlsx"), None, "adding rows that can be undone is ordinary");
        assert_eq!(write_question(&Write { can_undo: false, ..add.clone() }, "Sales.xlsx").unwrap(), "I can't undo this one. Should I add 40 rows to Sales.xlsx?");
        assert_eq!(write_question(&Write { overwrites: 12, ..add.clone() }, "Sales.xlsx").unwrap(), "This replaces what's in 12 cells in Sales.xlsx. Should I go ahead?");
        assert!(write_question(&Write { removes: 3, ..add }, "Sales.xlsx").unwrap().contains("removes 3 rows"));
    }

    /// Every source file, with its path relative to src/.
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let rel = p.strip_prefix(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap().to_string_lossy().replace('\\', "/");
                    out.push((rel, std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n")));
                }
            }
        }
        let mut out = vec![];
        walk(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut out);
        out
    }

    /// The one door: no file but this one reaches the deciding and asking functions, and only
    /// the files listed here send keyboard or mouse input or call a connected service's tool, each
    /// for the reason given. A new path fails this until it goes through the door (or, for input
    /// Panoram sends on its own behalf, is added here with its reason).
    #[test]
    fn one_door() {
        // Reached only through this module.
        let inner = ["screen_guard::check(", "screen_guard::ask_spoken(", "screen_guard::ask_spoken_from(", "screen_guard::request(", "screen_guard::allow_checkout(", "screen_guard::allow_store(", "screen_guard::fill_saved_card(", "screen_guard::fill_card_fields(", "screen_guard::offer_sign_in(", "guard::needs_yes("];
        // Where keyboard and mouse input is sent, and why that's safe.
        let input_ok: &[(&str, &str)] = &[
            ("hands.rs", "the AI's steps: door::press runs before every one"),
            ("player.rs", "the fast player: stops in checkout, mail and chat windows, keys that close or fill are refused, clicks go through door::fast_press_ok, and no key is pressed while door::fast_keys_ok says a purchase prompt is up"),
            ("skill.rs", "a learned model: only in its game's window, holding still while that window reads as a checkout, payment, mail or chat window; clicks go through door::fast_press_ok and keys through door::fast_key_press_ok"),
            ("game.rs", "projord-game: only in its game's window, holding still while that window reads as a checkout, payment, mail or chat window; clicks go through door::fast_press_ok and keys through door::fast_key_press_ok; a game anti-cheat watches only after door::ask_to_play_watched's spoken yes"),
            ("screen_guard/permit.rs", "the password manager's own fill shortcut, after the user's spoken yes"),
            ("stop_signs/look.rs", "Escape and closing a scam page's tab, Panoram's own safety step after the user's yes"),
            ("selftest.rs", "the self-test's Escape"),
            ("engine.rs", "reads where the pointer is; sends nothing"),
            ("actor.rs", "the input settings every sender uses"),
            ("takeover.rs", "`--takeover-check`, run by hand: one F24 key nothing uses"),
        ];
        for (file, text) in sources() {
            let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(&text);
            if !matches!(file.as_str(), "door.rs" | "guard.rs" | "screen_guard/mod.rs" | "screen_guard/what.rs" | "screen_guard/judge.rs" | "screen_guard/task.rs" | "screen_guard/permit.rs") {
                for call in inner {
                    let bare = code.lines().any(|l| !l.trim_start().starts_with("//") && l.contains(call));
                    assert!(!bare, "{file} calls {call} directly: go through crate::door");
                }
            }
            let sends = ["Enigo::new(", ".move_mouse(", "SendInput(", "CGEventPost(", "XTestFake"].iter().any(|s| code.contains(s));
            if sends && file != "door.rs" {
                assert!(input_ok.iter().any(|(f, _)| *f == file), "{file} sends keyboard or mouse input outside the door (src/door.rs)");
            }
            // An automation's standing pass is given only after saved.rs checked the send against
            // the rule its spoken yes set up.
            if code.contains("door::standing_pass(") {
                assert_eq!(file, "saved.rs", "{file} hands out an automation's pass: only saved.rs may, after checking its rule");
            }
            if code.contains(".call_tool(") {
                assert!(matches!(file.as_str(), "connectors/mod.rs" | "connectors/mcp.rs"), "{file} calls a connected service's tool outside call_remote, which asks first");
            }
        }
    }
}
