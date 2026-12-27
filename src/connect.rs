//! Signing in to Projord by voice. Agreeing to the terms makes the person's free Projord account
//! with this computer's key (account.rs, computer_key.rs), with nothing to type. Someone who
//! already has an account can ask to use it: Pano opens Projord's page, says the code it shows,
//! and the account comes back to Panoram by itself (account.rs `link_start`, `device_start`).
//! Nothing is typed or clicked in Panoram.

/// How the speech model may hear Projord's name.
const PROJORD: &[&str] = &["projord", "pro jord", "progord", "pro george", "progeorge", "projor", "pro jor"];

/// "Sign in to Projord", "use my account", "I already have a Projord account": using an account
/// the person already has on this computer. Signing in with Projord named, or their own account
/// named, so "sign in to the website" stays a task.
pub fn wants_projord_sign_in(heard: &str) -> bool {
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    let signing_in = has(&["sign in", "sign me in", "log in", "log me in", "login", "sign into", "log into", "sign me into", "log me into"]);
    let own_account = has(&[
        "use my account", "use my own account", "use my projord account", "use my existing account", "use my other account",
        "i already have an account", "i already have a projord account", "i have an account", "i have a projord account",
        "my existing account", "switch to my account", "switch accounts", "switch account",
    ]);
    own_account || (signing_in && (has(PROJORD) || has(&["my account"])))
}

fn words(heard: &str) -> String {
    let lower = heard.to_lowercase();
    let w: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    format!(" {} ", w.join(" "))
}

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

/// "Never mind", "cancel", "stop": leaving signing in.
pub fn is_cancel(heard: &str) -> bool {
    let w = words(heard);
    ["never mind", "nevermind", "cancel", "stop", "forget it", "not now", "leave it", "skip"]
        .iter()
        .any(|p| w.contains(&format!(" {p} ")))
}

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
    let line = "Not yet. Sign in on the page, and I'll carry on.";
    with_code(line.to_string(), line.to_string(), code)
}

/// Opens a page in the browser.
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
        let (verb, target) = (crate::win32::wide("open"), crate::win32::wide(url));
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
    arboard::Clipboard::new().ok()?.get_text().ok().map(|t| t.trim().to_string())
}

// --- Lines for the account -------------------------------------------------------------------------

/// Said once agreeing to the terms has made the free Projord account.
pub const ACCOUNT_READY: &str = "Your free Projord account is ready. If you already have a Projord account, I can use that one instead.";
/// Said when this computer is offline as the account would be made: it's made by itself later.
pub const ACCOUNT_LATER: &str = "I'll finish making your free Projord account once this computer is online.";
/// Said by anything that needs Projord's AI after the person signed out.
pub const ACCOUNT_SIGNED_OUT: &str = "You're signed out of Projord, so I can't do that yet. I can sign you in again whenever you like.";
/// Said when the account couldn't be made for another reason: tried again by the next request.
pub const ACCOUNT_TRY_LATER: &str = "I couldn't make your free Projord account just now, so I'll try again later.";
/// Said when Projord has had too many new accounts from this connection today.
pub const ACCOUNT_LIMIT: &str = "Projord can't make another account from this connection today. I'll try again later, or I can use a Projord account you already have.";
/// Said when this computer now uses the account the person already had.
pub const ACCOUNT_SWITCHED: &str = "Done. This computer now uses your Projord account.";
/// Said when a request needs Projord's AI and the account is set to be deleted (care.rs).
pub const ACCOUNT_DELETING: &str = "I can't do that while your account's set to be deleted.";
/// Said at start-up when the account is set to be deleted: Panoram goes on without it.
pub const ACCOUNT_SET_TO_DELETE: &str = "Your account's set to be deleted, so I'm working without it.";
/// Said by anything that needs Projord's AI while the account isn't ready yet.
pub const ACCOUNT_NOT_READY: &str = "I need your Projord account for that, and it isn't ready yet. I'll make it as soon as this computer is online.";

// --- Lines for signing in to Projord ---------------------------------------------------------------

/// Said once the sign-in page is open. `code` as shown, `spoken` as said.
pub fn sign_in_page_line(code: &str) -> (String, String) {
    let line = "I've opened the sign-in page. Sign in there, and I'll carry on.";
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
    let line = "Waiting for you to sign in with this code. I can open the page again.";
    with_code(line.to_string(), line.to_string(), code)
}

/// Both accounts have a paid plan: which one stays (account.rs `ChoosePlan`).
pub fn which_plan_line(this: &str, other: &str) -> String {
    format!("This computer's account has {}, and your other account has {}. Which plan should I keep? The other one stops renewing, and works until what you paid for runs out.", plan_name(this), plan_name(other))
}
pub const WHICH_PLAN_AGAIN: &str = "Should I keep this computer's plan, or your other account's?";

fn plan_name(id: &str) -> &str {
    match id {
        "plus" => "Plus",
        "pro" => "Pro",
        "max" => "Max",
        other => other,
    }
}

/// Which plan they said to keep: by its name when the two differ, or by whose it is. None when it
/// isn't clear, so it's asked again.
pub fn chosen_plan(heard: &str, this: &str, other: &str) -> Option<crate::account::Keep> {
    use crate::account::Keep;
    let w = words(heard);
    let has = |list: &[&str]| list.iter().any(|p| w.contains(&format!(" {p} ")));
    let named = |plan: &str| this != other && w.contains(&format!(" {plan} "));
    let mine = named(this) || has(&["this computer", "this computer s", "this one", "this account"]);
    let theirs = named(other) || has(&["other account", "other account s", "other one", "the other", "my other"]);
    if has(&["not", "don t", "cancel", "drop"]) {
        return None;
    }
    match (mine, theirs) {
        (true, false) => Some(Keep::ThisComputer),
        (false, true) => Some(Keep::OtherAccount),
        _ => None,
    }
}

pub const SIGN_IN_EXPIRED: &str = "The sign-in page timed out. We can try again whenever you like.";
pub const SIGN_IN_DENIED: &str = "The sign-in was turned down on the page. We can try again whenever you like.";
pub const SIGN_IN_FAILED: &str = "I can't reach Projord to sign in right now. Try again in a moment.";
pub const SIGN_IN_CANCELLED: &str = "Okay, I won't sign in.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hears_which_plan_to_keep() {
        use crate::account::Keep;
        assert_eq!(chosen_plan("Keep Pro.", "plus", "pro"), Some(Keep::OtherAccount));
        assert_eq!(chosen_plan("the Plus one", "plus", "pro"), Some(Keep::ThisComputer));
        assert_eq!(chosen_plan("this computer's", "pro", "pro"), Some(Keep::ThisComputer));
        assert_eq!(chosen_plan("My other account's", "pro", "pro"), Some(Keep::OtherAccount));
        for unclear in ["pro", "yes", "not this computer's", "this one or the other one"] {
            assert_eq!(chosen_plan(unclear, "pro", "pro"), None, "{unclear}");
        }
    }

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
    fn hears_signing_in_first() {
        for t in ["Sign in to Projord.", "Log me into my ProJord account", "Use my account.", "I already have an account", "Can you use my Projord account?"] {
            assert!(wants_projord_sign_in(t), "{t}");
        }
        for t in ["Sign in to the website", "What's Projord?", "Delete my account", "Never mind"] {
            assert!(!wants_projord_sign_in(t), "{t}");
        }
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
pub const AGREEMENT_DECLINED: &str = "Okay. I won't use Projord's AI until you agree. You can delete your Projord account at accounts.projord.com.";
pub const AGREEMENT_UNCLEAR: &str = "To keep using Projord's AI, say \u{201c}I agree\u{201d}. If you'd rather not, just tell me.";
pub const AGREEMENT_FAILED: &str = "I couldn't reach Projord to record that. Say \u{201c}I agree\u{201d} again in a moment.";

/// The pages as links for the bar (the only clickable words there).
pub fn agreement_links(a: &crate::account::Agreement) -> crate::ui_state::Links {
    let leak = |s: &str| -> &'static str { Box::leak(s.to_string().into_boxed_str()) };
    Box::leak(a.documents.iter().map(|d| (leak(&d.name), leak(&d.url))).collect::<Vec<_>>().into_boxed_slice())
}
