//! The rest of what the window did, by voice (plan part M): deleting your data (after a spoken
//! yes), showing what it learned from corrections, and what this session has cost. The window
//! carries out deleting (main.rs), since it holds the settings. Deleting the Projord account itself, and keeping it again, are here too
//! ([`delete_account`], [`keep_account`]): the account is deleted only after the door's spoken yes.

use std::sync::Mutex;

/// Something only the window can carry out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Request {
    DeleteData,
}

static REQUESTS: Mutex<Vec<Request>> = Mutex::new(Vec::new());

pub fn queue(r: Request) {
    if let Ok(mut q) = REQUESTS.lock() {
        q.push(r);
    }
}

pub fn take_requests() -> Vec<Request> {
    REQUESTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

fn phrase(text: &str) -> String {
    let lower = text.to_lowercase().replace('\u{2019}', "'");
    const FILLER: &[&str] = &[
        "hey", "pano", "panno", "panoram", "please", "can", "could", "would", "you", "now", "ok", "okay", "just",
        "so", "um", "uh", "the", "a", "me",
    ];
    lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

/// What was asked for, if it's one of these.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    DeleteData,
    Lessons,
    /// "Forget what you've learned": clears the store of corrections, after a spoken yes.
    Forget,
    /// "Forget that": forgets the lesson learned last, at once (it's one, and the user named it).
    ForgetLast,
    Spending,
    /// "Delete my account": the Projord account, after the door's spoken yes (door.rs).
    DeleteAccount,
    /// "Keep my account": undoes deleting it, within its 30 days.
    KeepAccount,
    /// "Add my email", "add a passkey": that page of the account, opened signed in.
    AddEmail,
    AddPasskey,
    /// "Add my other computer": one waiting nearby joins this account, after the door's spoken yes.
    AddComputer,
}

pub fn ask(text: &str) -> Option<Ask> {
    let p = phrase(text);
    let p = p.as_str();
    if matches!(
        p,
        "delete my data" | "delete data" | "delete all my data" | "erase my data" | "forget my data"
            | "delete my usage data" | "delete everything you sent" | "forget everything you sent"
    ) {
        return Some(Ask::DeleteData);
    }
    if matches!(
        p,
        "delete my account" | "delete account" | "delete my projord account" | "delete projord account"
            | "delete my whole account" | "delete my account for good" | "delete my account completely"
            | "erase my account" | "erase my projord account" | "remove my account" | "remove my projord account"
            | "close my account" | "close my projord account" | "get rid of my account" | "get rid of my projord account"
            | "deactivate my account" | "deactivate my projord account" | "i want to delete my account" | "i want to delete my projord account"
            | "i'd like to delete my account" | "how do i delete my account" | "how can i delete my account"
    ) {
        return Some(Ask::DeleteAccount);
    }
    if matches!(
        p,
        "keep my account" | "keep account" | "keep my projord account" | "i want to keep my account"
            | "i'd like to keep my account" | "don't delete my account" | "do not delete my account"
            | "undo deleting my account" | "undo account deletion" | "undo deleting account" | "cancel account deletion"
            | "cancel deleting my account" | "cancel my account deletion" | "restore my account" | "restore my projord account"
            | "bring back my account" | "bring my account back" | "reactivate my account" | "reactivate my projord account"
            | "i changed my mind keep my account" | "stop deleting my account"
    ) {
        return Some(Ask::KeepAccount);
    }
    if matches!(
        p,
        "add my email" | "add email" | "add an email" | "add my email address" | "add an email address" | "add email address"
            | "add my email to my account" | "add email to my account" | "add an email to my account" | "add my email to my projord account"
            | "add email to my projord account" | "put my email on my account" | "i want to add my email" | "i want to add my email to my account"
    ) {
        return Some(Ask::AddEmail);
    }
    if matches!(
        p,
        "add passkey" | "add my passkey" | "make passkey" | "create passkey" | "set up passkey" | "add passkey to my account"
            | "add passkey to my projord account" | "i want to add passkey" | "i want passkey"
    ) {
        return Some(Ask::AddPasskey);
    }
    if matches!(
        p,
        "add my other computer" | "add my new computer" | "add another computer" | "add new computer" | "add other computer"
            | "add my laptop" | "add my other laptop" | "add my new laptop" | "add my other computer to my account"
            | "add my new computer to my account" | "add another computer to my account" | "add computer to my account"
            | "add my laptop to my account" | "connect my other computer" | "connect my new computer" | "link my other computer"
            | "link my new computer" | "approve my other computer" | "approve my new computer" | "approve other computer"
    ) {
        return Some(Ask::AddComputer);
    }
    if matches!(
        p,
        "show my lessons" | "show lessons" | "open lessons" | "open my lessons" | "lessons" | "my lessons"
            | "what have you learned" | "what did you learn" | "show what you learned" | "open lessons folder" | "show my corrections" | "open my corrections"
            // "you" is dropped as filler: "what do you remember" is "what do remember".
            | "what do remember" | "what have learned" | "what did learn" | "what are remembering" | "show what remember"
    ) {
        return Some(Ask::Lessons);
    }
    if matches!(p, "forget that" | "forget that one" | "forget last one" | "forget last lesson" | "forget what just learned" | "forget last thing learned") {
        return Some(Ask::ForgetLast);
    }
    if matches!(
        p,
        // "you" and "me" are dropped as filler: "forget what you learned" is "forget what learned".
        "forget what you've learned" | "forget what learned" | "forget what have learned" | "forget what you'd learned"
            | "forget everything you've learned" | "forget everything learned" | "forget all you've learned"
            | "forget what you've learned from" | "forget what learned from" | "forget everything learned from"
            | "forget my lessons" | "forget your lessons" | "forget all lessons" | "forget all your lessons"
            | "forget my corrections" | "delete my lessons" | "delete your lessons" | "clear my lessons"
            | "clear your lessons" | "unlearn everything"
    ) {
        return Some(Ask::Forget);
    }
    if matches!(
        p,
        "how much have i spent" | "how much did i spend" | "how much has this cost" | "how much did this cost"
            | "what have i spent" | "spending" | "how much am i spending" | "what's this costing"
            | "what is this costing" | "cost" | "costs" | "usage" | "how much have i used"
    ) {
        return Some(Ask::Spending);
    }
    None
}

/// The question before deleting.
pub const DELETE_QUESTION: &str = "Delete what this computer sent to Projord? Your terms agreement and training recordings stay.";
pub const DELETE_CANCELLED: &str = "Okay, nothing was deleted.";

/// The question before forgetting what was learned from corrections (corrections.rs), or None
/// when there's nothing to forget.
pub fn forget_question() -> Option<String> {
    let (lessons, names) = crate::corrections::counts();
    // Whole lines, so each language's table has them (lang/text): the counts are their values.
    let question = match (lessons, names) {
        (0, 0) => return None,
        (1, 0) => "That forgets 1 lesson. Forget it?".to_string(),
        (l, 0) => format!("That forgets {l} lessons. Forget them?"),
        (0, 1) => "That forgets 1 name I'd learned to hear. Forget it?".to_string(),
        (0, n) => format!("That forgets {n} names I'd learned to hear. Forget them?"),
        (1, 1) => "That forgets 1 lesson and 1 name I'd learned to hear. Forget them?".to_string(),
        (1, n) => format!("That forgets 1 lesson and {n} names I'd learned to hear. Forget them?"),
        (l, 1) => format!("That forgets {l} lessons and 1 name I'd learned to hear. Forget them?"),
        (l, n) => format!("That forgets {l} lessons and {n} names I'd learned to hear. Forget them?"),
    };
    Some(match crate::corrections::trash_name() {
        Some(_) => question,
        None => format!("{} {}", crate::lang::tr(NO_TRASH), crate::lang::tr(&question)),
    })
}
/// Said first where there's no trash to put the file in.
pub const NO_TRASH: &str = "There's no trash on this drive, so this is for good.";
/// After "forget that".
pub fn forget_last() -> String {
    match crate::corrections::forget_last() {
        Some(_) => "Okay, I've forgotten the last thing I learned.".to_string(),
        None => NOTHING_LEARNED.to_string(),
    }
}
pub const NOTHING_LEARNED: &str = "I haven't learned anything from your corrections yet.";
pub const FORGET_CANCELLED: &str = "Okay, I'll keep what I learned.";

/// A clear yes to forgetting.
pub fn confirms_forget(text: &str) -> bool {
    confirms_delete(text)
        || matches!(
            phrase(text).as_str(),
            "forget" | "forget them" | "forget it" | "yes forget" | "yes forget them" | "yes forget it" | "forget all"
                | "yeah forget them" | "sure forget them" | "go ahead forget them"
        )
}

/// Forgets what was learned, after the yes, and says so in a few words.
pub fn forget_learned() -> String {
    match crate::corrections::forget() {
        Ok(true) if cfg!(windows) => "Forgotten. The file is in the Recycle Bin.".to_string(),
        Ok(true) if cfg!(target_os = "macos") => "Forgotten. The file is in the Trash.".to_string(),
        Ok(true) if crate::corrections::trash_name().is_some() => "Forgotten. The file is in the trash.".to_string(),
        Ok(_) => "Forgotten.".to_string(),
        Err(e) => format!("I couldn't forget them: {e}. Nothing was deleted."),
    }
}

/// A clear yes to deleting.
pub fn confirms_delete(text: &str) -> bool {
    matches!(
        phrase(text).as_str(),
        "yes delete it" | "yes delete" | "delete it" | "yes delete my data" | "yes delete everything"
            | "yes go ahead" | "yes please delete it" | "yes do it" | "delete" | "yes" | "yeah" | "yep" | "yes please"
            | "sure" | "go ahead" | "please do" | "do it" | "yes i'm sure" | "i'm sure" | "yeah delete it" | "yeah go ahead"
            | "go ahead delete it" | "sure delete it"
    )
}

// --- The Projord account: deleting it and keeping it ---------------------------------------------

/// The question before deleting the account, asked by the door. Says what happens and how to undo
/// it; a member hears that the Training Program pauses meanwhile.
pub fn delete_account_question(member: bool) -> String {
    let mut q = vec![crate::lang::tr(DELETE_ACCOUNT_WHAT).into_owned(), crate::lang::tr(DELETE_ACCOUNT_ASK).into_owned()];
    if member {
        q.push(crate::lang::tr(DELETE_ACCOUNT_TRAINING).into_owned());
    }
    q.join(" ")
}
pub const DELETE_ACCOUNT_WHAT: &str = "Delete your Projord account and everything in it?";
pub const DELETE_ACCOUNT_TRAINING: &str = "Training recording pauses meanwhile.";
pub const DELETE_ACCOUNT_ASK: &str = "You can undo it for 30 days.";
pub const NO_ACCOUNT_TO_DELETE: &str = "There's no account to delete.";
pub const DELETE_ON_WEB: &str = "That's done on accounts.projord.com. I've opened it.";
pub const DELETE_ON_WEB_NO_BROWSER: &str = "That's done on accounts.projord.com, under Delete account.";
pub const ALREADY_DELETING: &str = "It's already set to be deleted.";
pub const NOTHING_TO_KEEP: &str = "It isn't set to be deleted.";
pub const KEPT: &str = "Kept. Your account's back.";
pub const KEPT_TRAINING: &str = "Training recording is back on too.";

/// "Delete my account", carried out on a thread of its own (the door's question waits for the
/// answer the engine hears). An account this computer made is deleted with its key after the
/// person's spoken yes through the door; one with an email is deleted on accounts.projord.com,
/// which opens. Returns what Pano says.
pub fn delete_account(ui: &crate::ui_state::UiHandle, speak: &crate::voice::Speak, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> String {
    use crate::account::{self, Deletes};
    match account::deletes() {
        Deletes::NoAccount if account::deletion_pending() => return already_deleting(),
        Deletes::NoAccount => return NO_ACCOUNT_TO_DELETE.to_string(),
        Deletes::OnTheWeb => {
            let opened = crate::connect::open_page(&account::web_page(account::DELETE_PAGE)); // gate: the browser opens it; Panoram sends nothing
            return if opened { DELETE_ON_WEB } else { DELETE_ON_WEB_NO_BROWSER }.to_string();
        }
        Deletes::ByVoice => {}
    }
    let question = delete_account_question(crate::tester::joined());
    if crate::door::ask_for_background(ui, speak, cancel, &question, "delete your Projord account", crate::door::ASK_TIMEOUT).is_err() {
        return String::new(); // the door has said its own "Okay, I won't."
    }
    match account::delete_computer_account() {
        Ok(Some(day)) => format!("Done. It's deleted on {day} unless you undo it."),
        Ok(None) => "Done. It's deleted in 30 days unless you undo it.".to_string(),
        Err(e) => format!("I couldn't delete it: {e}"),
    }
}

fn already_deleting() -> String {
    match crate::account::deletion_day() {
        Some(day) => format!("It's already set to be deleted on {day}."),
        None => ALREADY_DELETING.to_string(),
    }
}

/// "Keep my account": undoes deleting it, with no question (it takes nothing away). The Training
/// Program picks up where it was, with nothing to agree to again.
pub fn keep_account() -> String {
    use crate::account;
    // A deletion started from another computer shows here once signing in answers so (account.rs).
    if !account::deletion_pending() {
        return NOTHING_TO_KEEP.to_string();
    }
    match account::keep_computer_account() {
        Ok(_) if crate::tester::joined() => format!("{} {}", crate::lang::tr(KEPT), crate::lang::tr(KEPT_TRAINING)),
        Ok(_) => KEPT.to_string(),
        Err(e) => format!("I couldn't keep it: {e}"),
    }
}

pub const EMAIL_PAGE_OPEN: &str = "I've opened the page to add your email.";
pub const PASSKEY_PAGE_OPEN: &str = "I've opened the page to add a passkey.";
pub const NO_BROWSER: &str = "I couldn't open a browser.";
pub const NO_COMPUTER_WAITING: &str = "I don't see another computer waiting. Ask Pano on that one to use your account first, with both on the same internet connection.";
pub const COMPUTER_ADDED: &str = "Added. It'll use your account in a moment.";

/// A page of the account, opened in the browser already signed in. Returns what Pano says.
pub fn open_account_page(page: &str, line: &str) -> String {
    if crate::account::signed_in().is_none() {
        return crate::connect::ACCOUNT_SIGNED_OUT.to_string();
    }
    let opened = crate::connect::open_page(&crate::account::web_page(page)); // gate: the browser opens it
    if opened { line } else { NO_BROWSER }.to_string()
}

/// "Add my other computer": the ones waiting on this internet connection, newest first, each
/// named with the code it shows. Only the person's spoken yes adds one.
pub fn add_computer(ui: &crate::ui_state::UiHandle, speak: &crate::voice::Speak, cancel: &std::sync::Arc<std::sync::atomic::AtomicBool>) -> String {
    let waiting = match crate::account::computers_waiting() {
        Ok(Some(w)) if w.is_empty() => return NO_COMPUTER_WAITING.to_string(),
        Ok(Some(w)) => w,
        Ok(None) => return crate::connect::ACCOUNT_SIGNED_OUT.to_string(),
        Err(_) => return crate::connect::SIGN_IN_FAILED.to_string(),
    };
    for w in waiting {
        let question = add_computer_question(&w);
        if crate::door::ask_for_background(ui, speak, cancel, &question, "add a computer to your Projord account", crate::door::ASK_TIMEOUT).is_ok() {
            return match crate::account::approve_computer(&w) {
                Ok(()) => COMPUTER_ADDED.to_string(),
                Err(e) => format!("I couldn't add it: {e}"),
            };
        }
    }
    String::new() // the door has said its own "Okay, I won't."
}

/// The code is spelled out, so it's heard letter by letter as the other computer shows it.
fn add_computer_question(w: &crate::account::Waiting) -> String {
    let code = w.user_code.split('-').map(|half| half.chars().map(String::from).collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join(", ");
    format!("Add the {} computer showing {code} to your Projord account?", w.system)
}

/// Shows the store of corrections (corrections.rs): names misheard and lessons, in one file.
pub fn open_lessons() -> String {
    crate::corrections::show();
    "I've shown the file with what I learned from your corrections: names I misheard and lessons about your apps. Delete an entry, or the whole file, to make me forget it.".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_the_asks() {
        assert_eq!(ask("Pano, send my log."), None);
        assert_eq!(ask("Delete my data."), Some(Ask::DeleteData));
        assert_eq!(ask("Show me my lessons"), Some(Ask::Lessons));
        assert_eq!(ask("What do you remember?"), Some(Ask::Lessons));
        assert_eq!(ask("Pano, forget that."), Some(Ask::ForgetLast));
        assert_eq!(ask("forget that and open my mail"), None);
        assert_eq!(ask("Pano, forget what you've learned."), Some(Ask::Forget));
        assert_eq!(ask("Forget everything you learned"), Some(Ask::Forget));
        assert!(confirms_forget("Yes, forget them."));
        assert!(!confirms_forget("No, keep them."));
        assert!(!confirms_forget("wait"));
        assert_eq!(ask("Pano, can you add my email?"), Some(Ask::AddEmail));
        assert_eq!(ask("Add a passkey"), Some(Ask::AddPasskey));
        assert_eq!(ask("Add my other computer to my account."), Some(Ask::AddComputer));
        assert_eq!(ask("Add my email to the form"), None);
        let w = crate::account::Waiting { user_code: "WDJB-MJHT".into(), system: "Mac" };
        assert_eq!(add_computer_question(&w), "Add the Mac computer showing W D J B, M J H T to your Projord account?");
        assert_eq!(ask("How much have I spent?"), Some(Ask::Spending));
        assert_eq!(ask("Delete this file"), None);
        assert_eq!(ask("Send an email to Sam"), None);
        assert!(confirms_delete("Yes, delete it."));
        assert!(confirms_delete("Yeah, go ahead."));
        assert!(confirms_delete("Sure."));
        assert!(!confirms_delete("Actually, no, keep it."));
        assert!(!confirms_delete("No."));
        assert!(!confirms_delete("Wait, what does that delete?"));
    }

    /// Answers the door's question with `answer` once it's up, and returns the question.
    fn answer_when_asked(answer: &'static str) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let t = std::time::Instant::now();
            loop {
                if let Some(q) = crate::screen_guard::question_up() {
                    crate::screen_guard::hear(answer, true);
                    return q;
                }
                assert!(t.elapsed() < std::time::Duration::from_secs(10), "no question was asked");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        })
    }

    /// "Delete my account": asked through the door; a no deletes nothing; a yes deletes it with
    /// this computer's key, signs out and says the day; "keep my account" brings it back.
    #[test]
    fn deletes_the_account_only_on_a_spoken_yes() {
        use crate::account::{self, fake};
        let _q = crate::screen_guard::TEST_QUESTIONS.lock().unwrap_or_else(|e| e.into_inner());
        let _turn = account::TEST_TURN.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(ask("Pano, delete my account."), Some(Ask::DeleteAccount));
        assert_eq!(ask("I want to delete my Projord account"), Some(Ask::DeleteAccount));
        assert_eq!(ask("Delete my Projord account"), Some(Ask::DeleteAccount));
        assert_eq!(ask("Keep my account, please"), Some(Ask::KeepAccount));
        assert_eq!(ask("Don't delete my account"), Some(Ask::KeepAccount));
        assert_eq!(ask("delete my data"), Some(Ask::DeleteData), "deleting data stays its own");
        assert!(!crate::router::is_stop_phrase("stop deleting my account"));

        let ui = crate::ui_state::UiHandle::new(eframe::egui::Context::default());
        let (speak, _said) = crate::voice::test_channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        fake::set(|path, _| match path {
            "/api/computer/delete" => Ok((200, serde_json::json!({ "ok": true, "delete_on": "2027-01-24T05:00:00.000Z" }))),
            "/api/computer/keep" => Ok((200, fake::session("a1"))),
            other => panic!("unexpected call {other}"),
        });
        // Signed in to this computer's own account, with no email.
        account::test_sign_in(&fake::session("a1"));
        assert_eq!(keep_account(), NOTHING_TO_KEEP);

        let asked = answer_when_asked("no");
        assert_eq!(delete_account(&ui, &speak, &cancel), "", "the door says its own no");
        let q = asked.join().unwrap();
        assert_eq!(q, delete_account_question(false));
        assert!(q.starts_with("Delete your Projord account") && q.contains("30 days"), "{q}");
        assert!(account::is_signed_in() && !account::deletion_pending(), "a no deletes nothing");
        assert!(!fake::calls().contains(&"/api/computer/delete".to_string()));

        let asked = answer_when_asked("yes");
        let said = delete_account(&ui, &speak, &cancel);
        asked.join().unwrap();
        assert_eq!(said, "Done. It's deleted on January 24, 2027 unless you undo it.");
        assert!(!account::is_signed_in() && account::deletion_pending());
        assert!(crate::tester::account_held());
        // Asked again: nothing to ask, it's already set.
        assert_eq!(delete_account(&ui, &speak, &cancel), "It's already set to be deleted on January 24, 2027.");

        assert_eq!(keep_account(), KEPT);
        assert!(account::is_signed_in() && !account::deletion_pending() && !crate::tester::account_held());
        account::test_sign_out();
        fake::clear();
    }

    #[test]
    fn a_member_hears_training_pauses() {
        let q = delete_account_question(true);
        assert!(q.starts_with(DELETE_ACCOUNT_WHAT) && q.ends_with(DELETE_ACCOUNT_TRAINING), "{q}");
        assert!(!q.contains('\u{2014}'), "no em dashes");
    }

}
