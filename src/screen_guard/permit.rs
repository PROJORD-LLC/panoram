//! Requests and permits: the AI's request tool, the permits a spoken yes grants, and refusals.

use super::*;


// ───────────────────────────── Requests and permits ─────────────────────────────

/// The AI's tool for asking the user before one action that needs their yes (brain.rs, agent.rs).
pub const REQUEST_TOOL: &str = "request_permission";

/// The tool's description. For the open model to write (`python -m steer write description
/// request_permission`); Claude doesn't write it. Marked until then.
pub const REQUEST_DESC: &str = "(description not written yet)";

/// What the AI reads when a press is refused for want of a request. For the open model to write
/// (`python -m steer write message needs_request`); descriptions/messages/needs_request.json
/// replaces it once the owner approves it. Marked until then. The data after it (the tool and the
/// kind) is filled in by code.
pub(super) const NEEDS_REQUEST: &str = "(refusal line not written yet)";

/// The refusal line in use: the owner-approved one, else [`NEEDS_REQUEST`].
pub(super) fn needs_request_line() -> String {
    crate::descriptions::message("needs_request").unwrap_or_else(|| NEEDS_REQUEST.to_string())
}

/// The request tool's arguments. `count`: how many items the action touches, for one that acts
/// on many (owner's item 11); its description is the open model's to write, with the tool's.
pub fn request_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "enum": What::ALL.iter().map(|w| w.id()).collect::<Vec<_>>() },
            "what": { "type": "string" },
            "count": { "type": "integer", "minimum": 0 }
        },
        "required": ["kind", "what"]
    })
}

/// Where a permit can be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    /// The window that was in front when the user said yes ("app — title"), exactly.
    Window(String),

    /// Projord's checkout page, opened by `buy` after the user's yes (connectors/builtin.rs): in
    /// the browser where the bubble has no web view (macOS, Linux, or no WebView2).
    Checkout,

    /// A store's site, after the user's yes to checking out or buying there (shop/pay.rs): its pages and
    /// the payment pages stores hand checkout to ([`PAYS_FOR_STORES`]), by the site the browser
    /// in front is on.
    Store(String),
}

impl Place {
    pub(super) fn into_window(self) -> Option<String> {
        match self {
            Place::Window(w) => Some(w),
            Place::Checkout | Place::Store(_) => None,
        }
    }
}

/// Sites stores hand their checkout to: a yes to buying at a store covers these too.
pub(super) const PAYS_FOR_STORES: &[&str] = &["stripe.com", "shopify.com", "shop.app"];

/// Whether the browser in front is on `store`'s site or a payment page it hands checkout to.
pub(super) fn on_store(store: &str) -> bool {
    probe::site().is_some_and(|s| s == store || PAYS_FOR_STORES.contains(&s.as_str()))
}

/// The presses a yes to checking out covers at a store: moving through its checkout (continue,
/// confirm, submit) and the password manager's fill. Never placing the order or paying.
pub(crate) const CHECKOUT_KINDS: &[What] = &[What::Checkout, What::Confirm, What::Submit, What::Autofill];

/// The presses a yes to buying covers at a store, for the final total it named: the checkout's
/// and placing the order or paying, which uses it up ([`ends_purchase`]).
pub(crate) const ORDER_KINDS: &[What] = &[What::Checkout, What::Confirm, What::Submit, What::Autofill, What::Order, What::Buy, What::Pay];

/// The press that places the order: the yes to the purchase is used up by it.
pub(super) fn ends_purchase(what: What) -> bool {
    matches!(what, What::Order | What::Buy | What::Pay)
}

/// Projord's checkout page in a browser window's title: the page calls itself Projord Wallet.
pub(super) const CHECKOUT_PAGE: &str = r"\bprojord wallet\b|\baccounts\.projord\.com\b";

/// A yes the user gave to one action the AI asked for. Used up by the first press it covers.
#[derive(Clone, Debug)]
pub(super) struct Permit {
    pub(super) kinds: Vec<What>,
    pub(super) place: Place,
    /// For running a command: the one line the user said yes to. None for a line that couldn't be
    /// followed (pasted, from history), which is all the question could say then.
    pub(super) line: Option<String>,
    /// For deleting: the yes was to deleting for good (the bin emptied, Shift+Delete).
    pub(super) for_good: bool,
    /// The AI's turn it was granted in: it lasts through that turn and the next, since the AI
    /// presses either in the same turn as its request or in the next one, after looking at the
    /// screen again. Later, the screen it asked about may have changed. None: until the task ends
    /// (the checkout, which shows only the order the user said yes to).
    pub(super) turn: Option<u64>,
    /// What the AI said it was for, for the log.
    pub(super) about: String,
    /// The follow-up of a press just made: covers only the very next risky press, and not at
    /// the same control (`at`).
    pub(super) follow_up: bool,
    pub(super) at: Option<(i32, i32)>,
    /// What the user heard when they said yes ([`sight::question`]): checked against the window
    /// again at the press ([`sight::differs`]). None for the checkout, which shows only the order
    /// said yes to.
    pub(super) sight: Option<sight::Sight>,
}

impl Permit {
    pub(super) fn live(&self, now: u64) -> bool {
        self.turn.is_none_or(|t| now <= t + 1)
    }

    /// Whether this yes covers a press read as `what` in `window`. `line`: for running a
    /// command, the lines Enter would run (None when they can't be followed). `for_good`: the
    /// press deletes for good.
    pub(super) fn covers(&self, window: &str, what: What, line: Option<&[String]>, for_good: bool, point: Option<(i32, i32)>) -> bool {
        let here = match &self.place {
            Place::Window(w) => w == window,
            Place::Checkout => re(CHECKOUT_PAGE).is_match(window),
            Place::Store(store) => on_store(store),
        };
        if !here || !self.kinds.iter().any(|k| k.covers(what)) {
            return false;
        }
        // A yes to checking out never places the order, though "checkout" and "order" are one
        // family of presses elsewhere.
        if matches!(self.place, Place::Store(_)) && ends_purchase(what) && !self.kinds.contains(&What::Order) {
            return false;
        }
        if self.follow_up {
            // Only its confirmation: never another command line, paste or program, not the same
            // control pressed again, and by keyboard only a confirm or submit.
            if matches!(what, What::RunCommand | What::Paste | What::RunFile | What::Autofill) {
                return false;
            }
            return match point {
                None => !self.kinds[0].covers(what),
                Some(b) => !self.at.is_some_and(|a| (a.0 - b.0).abs() <= 40 && (a.1 - b.1).abs() <= 40),
            };
        }
        if what == What::Delete && for_good && !self.for_good {
            return false;
        }
        if what == What::Paste {
            let now = line.and_then(|l| l.first()).map(|t| t.trim()).unwrap_or("");
            return self.line.as_deref().unwrap_or("").trim() == now;
        }
        if what == What::RunFile {
            let file = line.and_then(|l| l.first()).map(|f| f.to_lowercase()).unwrap_or_default();
            return !file.is_empty() && self.line.as_ref().is_some_and(|y| y.to_lowercase().contains(&file));
        }
        if what == What::RunCommand {
            return match (line, &self.line) {
                (None, None) => true,
                (Some(lines), Some(yes)) => {
                    let run: Vec<&str> = lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
                    run.len() == 1 && run[0] == yes.trim()
                }
                _ => false,
            };
        }
        true
    }
}

/// How long a yes to a sign-in lasts at most.
pub(super) const SIGN_IN_FOR: Duration = Duration::from_secs(300);

/// A yes to click through one sign-in (owner, Dec 27, 2026): signing in takes several presses, and
/// one answer covers them, for any service or site. It covers only signing in ([`What::SignIn`])
/// and the password manager's fill ([`What::Autofill`]), only on the site the user said yes to
/// and the companies that sign people in for other sites, and ends when the sign-in is done, after
/// [`SIGN_IN_FOR`], or with the task. Giving access, creating an account, agreeing to terms, paying
/// and "stay signed in" still ask on their own.
#[derive(Clone, Debug)]
pub(super) struct SignInPass {
    pub(super) site: String,
    pub(super) until: Instant,
    /// Set once the service says the sign-in is done (connectors/mod.rs).
    pub(super) over: Option<Arc<AtomicBool>>,
    pub(super) warnings: std::collections::BTreeSet<String>,
}

impl SignInPass {
    pub(super) fn covers(&self, site: Option<&str>) -> bool {
        Instant::now() < self.until
            && !self.over.as_ref().is_some_and(|o| o.load(Ordering::Relaxed))
            && site.is_some_and(|s| s == self.site || crate::stop_signs::domain::signs_in_for_others(s))
    }
}

/// Whether the running sign-in's yes covers the page in front now. The page is read only while
/// there is one. A warning that wasn't there at the yes ends it.
pub(super) fn sign_in_covered() -> bool {
    let pass = TASK.lock().ok().and_then(|t| t.as_ref().filter(|t| !t.repeating && !t.cancel.load(Ordering::Relaxed)).and_then(|t| t.sign_in.clone()));
    let Some(pass) = pass else { return false };
    if !pass.covers(probe::site().as_deref()) {
        return false;
    }
    if sight::new_warnings(&pass.warnings, probe::read_window().as_deref()) {
        if let Ok(mut t) = TASK.lock() {
            if let Some(t) = t.as_mut() {
                t.sign_in = None;
            }
        }
        return false;
    }
    true
}

/// Keeps the user's yes to a sign-in on `site`. `seen`: the window's text at the yes, when it was
/// this page.
fn keep_sign_in(site: &str, over: Option<Arc<AtomicBool>>, seen: Option<&str>) {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.sign_in = Some(SignInPass { site: site.to_string(), until: Instant::now() + SIGN_IN_FOR, over, warnings: seen.map(|s| sight::facts(s).warnings).unwrap_or_default() });
        }
    }
}

/// What the AI is told a yes to a sign-in covers, as data.
fn sign_in_granted(site: &str) -> String {
    serde_json::json!({ "granted": What::SignIn.id(), "site": site, "until": "signed_in", "minutes": SIGN_IN_FOR.as_secs() / 60 }).to_string()
}

/// Asks whether Pano should click through the sign-in just opened for `service` at `address`
/// (connectors/mod.rs). `over`: set when the sign-in ends, which also takes the question away: the
/// user did it themselves. Returns what was granted, as data for the AI.
pub fn offer_sign_in(service: &str, address: &str, over: &Arc<AtomicBool>) -> anyhow::Result<String> {
    let site = crate::stop_signs::domain::host_of(address)
        .and_then(|h| crate::stop_signs::domain::registrable(&h))
        .ok_or_else(|| anyhow::anyhow!("the sign-in page's address isn't a website's"))?;
    let Some((ui, speak, cancel)) = TASK.lock().ok().and_then(|t| t.as_ref().map(|t| (t.ui.clone(), t.speak.clone(), t.cancel.clone()))) else {
        return Err(NotDone("Not done: there was no one to ask.".into()).into());
    };
    let q = format!("Should I click through {service}'s sign-in for you?");
    ask_until(&ui, &speak, &cancel, Some(over), q, What::SignIn.doing(), "a service's sign-in page opened", ask_timeout())?;
    keep_sign_in(&site, Some(over.clone()), None);
    Ok(sign_in_granted(&site))
}

/// What the AI reads when it tried to type a secret. For the open model to write (`python -m steer
/// write message secret_refusal`), replaced as above. Marked until then.
pub(super) const SECRET_REFUSAL: &str = "(secret refusal line not written yet)";

/// The secret refusal in use: the owner-approved one, else [`SECRET_REFUSAL`].
pub(super) fn secret_refusal_line() -> String {
    crate::descriptions::message("secret_refusal").unwrap_or_else(|| SECRET_REFUSAL.to_string())
}

/// Whether typing `text` into a field named `field` would type a secret: a password field (the
/// system marks it), a field named for a password, card or code, or text that is a card number.
/// Never allowed, even after a yes: what the AI types passes through the AI service, and a
/// spoken yes can't check the site is the real one. Saved passwords are filled by the user's own
/// password manager instead ([`What::Autofill`]); cards only by checkouts that offer saved ones.
pub fn secret(text: &str, field: &str, password: bool) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    crate::redact::secret_field(field, password) || crate::redact::card_number(text)
}

/// File managers, by the program's name.
pub(super) const FILE_MANAGER: &str = r"^(?:explorer|finder|nautilus|org\.gnome\.nautilus|dolphin|thunar|nemo|caja|pcmanfm|pcmanfm-qt|files)$";

/// Whether a drag from the file manager in front (`window`) ends outside its window (`front`):
/// into a browser, mail or chat window, which uploads or shares the file.
pub fn drags_out_a_file(window: &str, to: (i32, i32), front: Option<[i32; 4]>) -> bool {
    let Some(r) = front else { return false };
    re(FILE_MANAGER).is_match(&app_of(window)) && !(to.0 >= r[0] && to.0 <= r[2] && to.1 >= r[1] && to.1 <= r[3])
}

/// The open program the AI's words (`what`) name that isn't the window in front (`front`, "app —
/// title"), when they name one and not the one in front: by its friendly name ("Calculator").
pub(super) fn names_another_window(what: &str, front: &str, open: &[crate::desktop::Win]) -> Option<String> {
    let what = what.to_lowercase();
    let front = front.to_lowercase();
    let says = |n: &str| {
        let n = n.trim().to_lowercase();
        n.chars().count() > 3 && regex::Regex::new(&format!(r"\b{}\b", regex::escape(&n))).is_ok_and(|r| r.is_match(&what))
    };
    // The name the words give a window by: its program's friendly name or its title.
    let said = |w: &crate::desktop::Win| [crate::desktop::friendly_app(&w.app), w.title.clone()].into_iter().find(|n| says(n));
    let in_front = |w: &crate::desktop::Win| w.focused || (!w.title.is_empty() && front.contains(&w.title.to_lowercase()));
    if open.iter().filter(|w| in_front(w)).any(|w| said(w).is_some()) || front.split(" \u{2014} ").any(says) {
        return None;
    }
    open.iter().filter(|w| !in_front(w)).find_map(said)
}

/// Words in the AI's request that mean deleting for good, skipping the bin.
pub(super) const FOR_GOOD: &str = r"\b(?:for good|permanently|forever|shift\+delete|skip(?:ping)? (?:the )?(?:recycle bin|trash|bin))\b";

/// The AI's request (its [`REQUEST_TOOL`]) for one action of `kind` in the window in front: `what`
/// is what exactly, and for running a command, the line itself. Pano asks out loud as for any
/// held action and waits for the user's own spoken answer. A yes grants one press ([`Permit`]);
/// a no or silence refuses it, and that kind in that window, for the rest of the task. Returns
/// what was granted, as data for the AI.
pub fn request(kind: &str, what: &str, count: Option<u64>) -> anyhow::Result<String> {
    let Some(w) = What::from_id(kind) else {
        anyhow::bail!("unknown kind {kind:?}; kinds: {}", What::ALL.iter().map(|w| w.id()).collect::<Vec<_>>().join(", "));
    };
    let what = what.trim().chars().take(300).collect::<String>();
    let window = probe::window();
    // A request is for a press the door would hold in the window in front. A kind that names no
    // action of its own (confirm, submit) is held only by a control's words; with none of them in
    // the window, there's nothing on the screen to ask about: a question for the user is talk,
    // asked in the reply (owner's log, Dec 26, 2026: "Should I confirm it? City to check weather
    // for (not Chicago)"). Not asked, so nothing is refused after it.
    let seen = probe::read_window();
    // A delete in a file manager: its own count of what's selected, when the words show none.
    let seen = if w == What::Delete { probe::with_selection_count(&window, seen) } else { seen };
    if What::GENERIC.contains(&w) && seen.as_deref().is_some_and(|s| !s.trim().is_empty() && !window_shows(w, s)) {
        crate::logs::append("trace", &format!("Not asked: {} ({what}): nothing in the window reads as that.", w.doing()));
        anyhow::bail!(
            "Nothing in {} reads as something to {}, so there's nothing on the screen to ask permission for. A question for the user is asked in words, in your reply.",
            sight::place(&window),
            w.doing()
        );
    }
    // A request about a window is for the window in front, which a yes would let it press in. One
    // that names another open program asks about the wrong window: "Should I close this window?
    // The calculator window, in OpenJDK Platform binary." with Minecraft in front (owner's log,
    // Dec 27, 2026). Not asked; that window is brought to the front first.
    if matches!(w, What::Close | What::Quit | What::Minimize | What::Maximize) {
        if let Some(other) = names_another_window(&what, &window, &crate::desktop::snapshot()) {
            crate::logs::append("trace", &format!("Not asked: {} ({what}): it names {other}, not the window in front.", w.doing()));
            anyhow::bail!(
                "{other} isn't the window in front ({}), and a yes would be for the window in front. Bring {other} to the front first (focus_window), then ask.",
                sight::place(&window)
            );
        }
    }
    let refused = TASK.lock().ok().and_then(|t| t.as_ref().map(|t| t.declined.iter().any(|d| d.covers(&window, w, None, None))));
    match refused {
        None => return Err(NotDone("Not done: there was no one to ask.".into()).into()),
        Some(true) => {
            log_line(format!("Refused: {} ({what}). You said no to this already.", w.doing()));
            return Err(NotDone(refused_again_line(w.doing())).into());
        }
        Some(false) => {}
    }
    // The sign-in the user already said yes to.
    if w == What::SignIn && sign_in_covered() {
        return Ok(sign_in_granted(&probe::site().unwrap_or_default()));
    }
    let mut line = None;
    let mut for_good = false;
    // Whether Panoram has a way to count what it would touch (a command's files: it hasn't).
    let mut can_count = true;
    let base = match w {
        What::RunCommand => {
            let typed = (!what.is_empty()).then(|| what.clone());
            if let Some(l) = &typed {
                // What Pano never runs, even after a yes (stop_signs/never.rs).
                let threat = crate::stop_signs::threat_active().then(|| crate::stop_signs::never::command_under_threat(l)).flatten();
                if let Some(why) = crate::stop_signs::never::command(l).map(str::to_string).or(threat.map(|t| format!("{t} while a security warning is up"))) {
                    log_line(format!("Won't do: {why}."));
                    return Err(NotDone(crate::stop_signs::never::not_done(&why)).into());
                }
            }
            let focused = probe::focused();
            let place = command_box(&window, focused.as_ref().map(|e| e.name.as_str()).unwrap_or("")).unwrap_or(CommandBox::Terminal);
            let lines = typed.clone().map(|l| vec![l]);
            can_count = !line_touches_many(&what);
            line = typed;
            match command_question(place, lines.as_deref()) {
                Some(q) if q.starts_with("This command would delete") => {
                    crate::stop_signs::never::for_good_question(false, false, line.as_deref()).unwrap_or(q)
                }
                Some(q) => q,
                // Clearly harmless: Enter runs it without a permit anyway.
                None => return Ok(granted(w, &line)),
            }
        }
        What::Delete if crate::stop_signs::never::empties_bin(&what) || re(FOR_GOOD).is_match(&what) => {
            for_good = true;
            crate::tone::note(crate::tone::Moment::Deleted);
            let bin = crate::stop_signs::never::empties_bin(&what);
            crate::stop_signs::never::for_good_question(bin, !bin, None).unwrap_or_else(|| w.question().to_string())
        }
        What::Paste => {
            // What's on the clipboard now is the only thing the yes lets it paste: kept as a
            // fingerprint, never the text, which may be a secret.
            line = Some(fingerprint(&crate::connect::clipboard_text().unwrap_or_default()));
            w.question().to_string()
        }
        What::RunFile => {
            line = Some(what.clone());
            match crate::stop_signs::program_file(&what) {
                Some(f) => format!("{f} is a program downloaded from the internet. Should I open it?"),
                None => w.question().to_string(),
            }
        }
        What::Autofill => {
            let Some(keys) = fill_keys(&what, cfg!(target_os = "macos")) else {
                anyhow::bail!("autofill: name the password manager: {}", MANAGERS.join(", "));
            };
            let why = format!("the AI asked to {}: {what}", w.doing());
            let asked = if sign_in_covered() { Ok(()) } else { ask_with(w.question().to_string(), w.doing(), &why) };
            return match asked {
                Ok(()) => {
                    press_fill(&keys);
                    log_line(format!("Asked your password manager to fill in ({what}). Panoram doesn't see what it fills."));
                    Ok(serde_json::json!({ "granted": w.id(), "filled_by": what }).to_string())
                }
                Err(e) => {
                    if let Ok(mut t) = TASK.lock() {
                        if let Some(t) = t.as_mut() {
                            t.declined.push(Declined { window, what: w, point: None, rect: None });
                        }
                    }
                    Err(e)
                }
            };
        }
        _ => w.question().to_string(),
    };
    // Items 8 and 11: the question says where it is and what Panoram sees there (the people it
    // goes to, amounts, how many), and the yes covers just that.
    let changed = TASK.lock().ok().and_then(|mut t| {
        let t = t.as_mut()?;
        let c = t.changed.take();
        c.filter(|(k, _)| k.covers(w) || w.covers(*k)).map(|(_, said)| said)
    });
    let shown_what = if w == What::RunCommand { String::new() } else { what.clone() };
    let (question, sight) = sight::question(&base, &shown_what, &sight::place(&window), seen.as_deref(), count, can_count, changed.as_deref());
    let why = format!("the AI asked to {}: {}", w.doing(), if what.is_empty() { "-" } else { &what });
    match ask_with(question, w.doing(), &why) {
        Ok(()) => {
            // A sign-in on a site Panoram can name: the yes covers all of it. Where the address
            // can't be read, it covers one press, like any other.
            if w == What::SignIn {
                if let Some(site) = probe::site() {
                    keep_sign_in(&site, None, seen.as_deref());
                    return Ok(sign_in_granted(&site));
                }
            }
            if let Ok(mut t) = TASK.lock() {
                if let Some(t) = t.as_mut() {
                    let turn = Some(t.turn);
                    t.permits.push(Permit { kinds: vec![w], place: Place::Window(window.clone()), line: line.clone(), for_good, turn, about: what, follow_up: false, at: None, sight: Some(sight.clone()) });
                }
            }
            let mut data: serde_json::Value = serde_json::from_str(&granted(w, &line)).unwrap_or_default();
            if let Some(n) = sight.count {
                data["count"] = n.into();
            }
            Ok(data.to_string())
        }
        Err(e) => {
            if let Ok(mut t) = TASK.lock() {
                if let Some(t) = t.as_mut() {
                    t.declined.push(Declined { window, what: w, point: None, rect: None });
                }
            }
            Err(e)
        }
    }
}

/// Whether a command line deletes, moves or changes files by a pattern or a whole folder ("rm
/// *.log", "del /s", "Remove-Item -Recurse"): Panoram can't count the files it would touch.
pub(super) fn line_touches_many(line: &str) -> bool {
    let l = line.to_lowercase();
    let acts = re(r"(?:^|[\s;&|(])(?:rm|rmdir|del|erase|rd|remove-item|ri|mv|move|move-item|cp|copy|copy-item|chmod|chown|find)\b").is_match(&l);
    let many = l.contains('*') || l.contains('?') || re(r"(?:^|\s)(?:-[a-z]*r[a-z]*|/s|-recurse|--recursive|-delete)\b").is_match(&l);
    acts && many
}

/// Password managers whose own fill Panoram can start, by a word in the request.
pub(super) const MANAGERS: &[&str] = &["1password", "bitwarden"];

/// The manager's own fill shortcut (its browser extension's), for the manager named in `what`.
pub fn fill_keys(what: &str, mac: bool) -> Option<Vec<Key>> {
    let w = what.to_lowercase();
    let cmd = if mac { Key::Meta } else { Key::Control };
    if w.contains("1password") || w.contains("one password") {
        return Some(vec![cmd, Key::Unicode('\\')]);
    }
    if w.contains("bitwarden") {
        return Some(vec![cmd, Key::Shift, Key::Unicode('l')]);
    }
    None
}

/// Panoram presses the manager's shortcut itself: the manager fills the field, and the user
/// approves in the manager's own window if it asks. Nothing reads the field afterwards.
pub(super) fn press_fill(keys: &[Key]) {
    #[cfg(test)]
    {
        if let Ok(mut f) = FILLED.lock() {
            f.push(keys.to_vec());
        }
    }
    #[cfg(not(test))]
    {
        use enigo::{Direction, Keyboard};
        if !crate::input_gate::allowed() {
            return;
        }
        let Ok(mut k) = enigo::Enigo::new(&crate::actor::enigo_settings()) else { return };
        let _sending = crate::actor::sending();
        for key in keys {
            let _ = k.key(*key, Direction::Press);
        }
        for key in keys.iter().rev() {
            let _ = k.key(*key, Direction::Release);
        }
    }
}

#[cfg(test)]
pub(super) static FILLED: Mutex<Vec<Vec<Key>>> = Mutex::new(Vec::new());

// ───────────────────────────── Presses Panoram's fast players make ─────────────────────────────

/// Whether the fast player (player.rs) or a learned model (skill.rs) may click at `p` (input
/// coordinates): not on anything that reads as buying, paying, sending or any other kind that
/// needs a request, such as a game's shop button. They press too fast to ask, so such a click is
/// skipped. Each patch of screen is read at most once every two seconds.
pub fn fast_press_ok(p: (i32, i32)) -> bool {
    static SEEN: Mutex<Vec<((i32, i32), Instant, bool)>> = Mutex::new(Vec::new());
    let cell = (p.0 / 48, p.1 / 48);
    if let Ok(mut seen) = SEEN.lock() {
        seen.retain(|(_, at, _)| at.elapsed() < Duration::from_secs(2));
        if let Some((_, _, ok)) = seen.iter().find(|(c, _, _)| *c == cell) {
            return *ok;
        }
    }
    let element = probe::element_at(p);
    let named = element.as_ref().is_some_and(|e| !e.name.trim().is_empty());
    let nearby = if named { String::new() } else { probe::read_around(p).unwrap_or_default() };
    let window = probe::window();
    let s = Signals { element: element.as_ref(), nearby: &nearby, title: &window, ..Default::default() };
    let ok = player_blocked(&window).is_none() && judge(Trigger::Click, &s).is_none_or(|w| w == What::Unread);
    if let Ok(mut seen) = SEEN.lock() {
        seen.push((cell, Instant::now(), ok));
    }
    ok
}

/// Whether a learned model (skill.rs), which can't ask, may press a key now, with the pointer at
/// `p` (None when it can't be read): the same check as a click there ([`fast_press_ok`]: not in a
/// checkout, payment, mail or chat window, nor on anything that reads as buying or sending), and
/// never while the field with the keyboard is one the system marks as a password field. The
/// password answer is kept a quarter of a second, so held keys don't ask the system every step.
pub fn fast_key_press_ok(p: Option<(i32, i32)>) -> bool {
    static PASSWORD: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let cached = PASSWORD.lock().ok().and_then(|c| c.filter(|(at, _)| at.elapsed() < Duration::from_millis(250)).map(|(_, v)| v));
    let password = cached.unwrap_or_else(|| {
        let v = probe::focus_is_password();
        if let Ok(mut c) = PASSWORD.lock() {
            *c = Some((Instant::now(), v));
        }
        v
    });
    !password && p.is_none_or(fast_press_ok)
}

/// Whether the fast player (player.rs) may press keys now: not while the window in front shows a
/// purchase prompt (words that read as buying or paying, with a confirmation, a price or a game
/// currency). Reads the window's text once; the player calls it off its game loop.
pub fn fast_keys_ok() -> bool {
    probe::read_middle().is_none_or(|t| !purchase_prompt(&t))
}

/// Words on a game's screen that mean a key press now would buy something.
pub fn purchase_prompt(text: &str) -> bool {
    let buying = text.lines().chain([text]).any(|l| matches!(reads_as(l), Some(What::Order | What::Checkout | What::Buy | What::Pay | What::Subscribe | What::Money)));
    buying && re(r"confirm|are you sure|\bpurchase|\byes\b|[$€£¥]\s?\d|\d+\s*(?:coins|gems|credits|points|gold|crowns|v-bucks|robux|diamonds|tokens|crystals)\b").is_match(text)
}

/// A fingerprint of some text, so a permit can tell the same clipboard without keeping it.
pub(super) fn fingerprint(text: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.trim().hash(&mut h);
    format!("{:016x}", h.finish())
}

/// What the AI is told it may now do, as data.
/// What the AI reads after a no to its request: Panoram asked `question` and the user said no.
pub fn said_no_line(doing: &str, question: &str) -> String {
    format!("Not done: this would {doing}. Panoram asked the user \u{201c}{question}\u{201d} and they said no. Don't try it another way; tell the user it wasn't done.")
}

/// What the AI reads when Panoram asked `question` and the user didn't answer in time.
pub fn no_answer_line(doing: &str, question: &str) -> String {
    format!("Not done: this would {doing}. Panoram asked the user \u{201c}{question}\u{201d} and they didn't answer, which counts as no. Don't try it another way; tell the user it wasn't done.")
}

/// What the AI reads when it asks again for what the user already said no to in this task.
pub fn refused_again_line(doing: &str) -> String {
    format!("Not done: this would {doing}, and the user already said no to that in this task. Don't try it another way; tell the user it wasn't done.")
}

/// The request tool's replies and each kind's words, for training (brain.rs request_template):
/// the same lines the AI reads here, with {doing} and {question} left to fill.
pub fn permission_template() -> serde_json::Value {
    let kinds: serde_json::Map<String, serde_json::Value> = What::ALL
        .iter()
        .map(|w| (w.id().to_string(), serde_json::json!({ "doing": w.doing(), "question": w.question() })))
        .collect();
    serde_json::json!({
        "granted": granted(What::Send, &None).replace("\"send\"", "\"{kind}\""),
        "declined": said_no_line("{doing}", "{question}"),
        "refused": refused_again_line("{doing}"),
        "kinds": kinds,
    })
}

pub(super) fn granted(w: What, line: &Option<String>) -> String {
    let mut data = serde_json::json!({ "granted": w.id(), "presses": 1 });
    if let (Some(l), What::RunCommand | What::RunFile | What::Upload) = (line, w) {
        data["line"] = l.clone().into();
    }
    data.to_string()
}

/// After `buy`'s question got the user's yes (connectors/builtin.rs): the checkout's own Place
/// order, Pay or Subscribe press goes through once on Projord's checkout page, so one yes covers
/// the purchase. Only there, only once, and only in this task.
pub(crate) fn allow_checkout(order: &str) {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.permits.push(Permit {
                kinds: vec![What::Order, What::Subscribe],
                place: Place::Checkout,
                line: None,
                for_good: false,
                turn: None,
                about: order.to_string(),
                follow_up: false,
                at: None,
                sight: None,
            });
        }
    }
}

/// After the user's yes to checking out at `store` (its site, "partsgeek.com"), `kinds` =
/// [`CHECKOUT_KINDS`], or to buying there, [`ORDER_KINDS`]: those presses on that store's pages go
/// through until the order is placed or the task ends. A new yes replaces the last one there.
pub(crate) fn allow_store(store: &str, about: &str, kinds: &[What]) {
    if let Ok(mut t) = TASK.lock() {
        if let Some(t) = t.as_mut() {
            t.permits.retain(|p| !matches!(p.place, Place::Store(_)));
            t.permits.push(Permit {
                kinds: kinds.to_vec(),
                place: Place::Store(store.to_string()),
                line: None,
                for_good: false,
                turn: None,
                about: about.to_string(),
                follow_up: false,
                at: None,
                sight: None,
            });
        }
    }
}

/// The store a live yes to checking out or buying is for, when the browser in front is on its site.
fn store_permit_here() -> Option<String> {
    let t = TASK.lock().ok()?;
    let t = t.as_ref().filter(|t| !t.repeating && !t.cancel.load(Ordering::Relaxed))?;
    t.permits.iter().find_map(|p| match &p.place {
        Place::Store(s) if on_store(s) => Some(s.clone()),
        _ => None,
    })
}

/// The payment form's fill after the yes to checking out or buying (shop/pay.rs `fill_payment`): the password
/// manager named in `manager` fills the saved card. Refused off the store's site or with no yes.
pub(crate) fn fill_saved_card(manager: &str) -> anyhow::Result<()> {
    let Some(store) = store_permit_here() else { return Err(NotDone("Not done: no yes to checking out covers this page.".into()).into()) };
    let keys = fill_keys(manager, cfg!(target_os = "macos")).ok_or_else(|| anyhow::anyhow!("autofill: name the password manager: {}", MANAGERS.join(", ")))?;
    press_fill(&keys);
    log_line(format!("Asked your password manager to fill the card on {store}. Panoram doesn't see what it fills."));
    Ok(())
}

/// The payment form's fill from a single-use card token, after the yes to buying (shop/pay.rs): Panoram types each value
/// into the field with the keyboard and moves on with Tab, starting at the field in front (the
/// card number). Nothing typed is logged or kept, and capture blanks these fields (redact.rs).
/// Refused off the store's site or with no yes.
pub(crate) fn fill_card_fields(values: &[&str]) -> anyhow::Result<()> {
    let Some(store) = store_permit_here() else { return Err(NotDone("Not done: no yes to checking out covers this page.".into()).into()) };
    type_fields(values);
    log_line(format!("Filled the payment form on {store} from a single-use card token. Panoram keeps nothing of it."));
    Ok(())
}

/// Types each value, with Tab after each but the last.
fn type_fields(values: &[&str]) {
    #[cfg(test)]
    {
        if let Ok(mut f) = TYPED_FIELDS.lock() {
            *f = values.len();
        }
    }
    #[cfg(not(test))]
    {
        use enigo::{Direction, Keyboard};
        if !crate::input_gate::allowed() {
            return;
        }
        let Ok(mut k) = enigo::Enigo::new(&crate::actor::enigo_settings()) else { return };
        let _sending = crate::actor::sending();
        for (i, v) in values.iter().enumerate() {
            let _ = k.text(v);
            if i + 1 < values.len() {
                let _ = k.key(Key::Tab, Direction::Click);
            }
        }
    }
}

/// How many fields the last fill typed (tests only: never the values).
#[cfg(test)]
pub(super) static TYPED_FIELDS: Mutex<usize> = Mutex::new(0);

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
