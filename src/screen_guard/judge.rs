//! Judging one press: the control and window it lands on, shortcuts, command boxes, and spoken answers.

use super::*;

/// A button that only says yes to what the page asks: what it does is in the page's words.
pub(super) const AFFIRMS: &str = r"^(?:continue|accept|yes|ok|okay|connect|confirm|agree|got it|enable)$";

/// A page asking to let a program into an account ("Notes wants to access your Google Account",
/// "This will allow Notes to see your files").
pub(super) const ASKS_ACCESS: &str = r"\b(?:wants?|would like|is (?:asking|requesting)|requests?|needs?) (?:to |your |for |the )*(?:access|permissions?)\b|\bwants to (?:sign you in and )?(?:see|view|read|manage|edit|use)\b|\b(?:will|would) (?:be able to|have access to)\b|\b(?:allow|let|authori[sz]e|grant|give) .{1,60}?\b(?:to (?:access|see|view|read|manage|edit|use)|access to)\b|\balready has (?:some )?access\b";

/// Whether pressing a control named `name` on a page reading `page` gives access: a button that
/// only affirms, on a page that asks for access. "Allow" and "Authorize" say so by themselves
/// ([`WORDS`]).
pub(super) fn gives_access(name: &str, page: &str) -> bool {
    affirms(name) && re(ASKS_ACCESS).is_match(&page.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Whether a control's name, or one of its parts, only affirms ([`AFFIRMS`]).
pub(super) fn affirms(name: &str) -> bool {
    name.split(['|', '\n']).any(|p| re(AFFIRMS).is_match(p.trim()))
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
    /// A key combination that acts on the window or program itself, whatever has the keyboard:
    /// Alt+F4, Ctrl+W, Cmd+Q, Win+Down ([`window_shortcut`]).
    Shortcut(What),
    /// A middle click: on a tab, it closes the tab.
    MiddleClick,
    /// Ctrl+V, Cmd+V, Shift+Insert: pastes into whatever has the keyboard.
    Paste,
}

/// A button in a window's title bar, or the title bar itself, as found at a point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caption {
    Close,
    Minimize,
    Maximize,
    /// The title bar: a double-click there maximizes or restores the window.
    TitleBar,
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
    /// Neither the control's name nor the words on screen could be read here.
    pub unread: bool,
    /// The click lands on a title-bar button ([`Caption`]).
    pub caption: Option<Caption>,
    /// The user's own words in this task asked to minimize, maximize or resize a window.
    pub sized_ok: bool,
}

/// The parts of a control's name short enough to be a label ("Place order"), not a paragraph or
/// a whole email in a list: those mention paying and sending all the time without doing it.
pub(super) fn label(name: &str, role: Option<Role>) -> String {
    let limit = if role == Some(Role::Action) { 80 } else { 40 };
    name.split(" | ").filter(|p| p.chars().count() <= limit).collect::<Vec<_>>().join(" | ")
}

/// Only the short lines of text read off the screen: a button's words, not a sentence.
pub(super) fn short_lines(text: &str) -> String {
    text.lines().filter(|l| l.chars().count() <= 40).collect::<Vec<_>>().join("\n")
}

/// File pickers' titles: a browser's, mail's or chat program's Open dialog uploads what's picked.
pub(super) const FILE_DIALOG: &str = r"^(?:open|open files?|file upload|choose files?(?: to upload)?|select files?|upload|attach(?: files?)?|insert (?:file|picture|image))$";

/// Whether the action would commit something, and what. Pure: no screen, no state.
pub fn judge(t: Trigger, s: &Signals) -> Option<What> {
    let messaging = re(CAREFUL_WINDOW).is_match(s.title) || re(MESSAGING).is_match(s.title);
    // A file picker opened by a browser, mail or chat program: its Open button, or Enter in it,
    // uploads the file.
    let (app, title) = s.title.split_once(" — ").unwrap_or(("", s.title));
    if re(FILE_DIALOG).is_match(title.trim()) && re(CAREFUL_WINDOW).is_match(app) {
        let name = s.element.map(|e| e.name.as_str()).unwrap_or("");
        let open = re(r"^(?:open|upload|choose|select|attach|insert)\b").is_match(name.split(" | ").next().unwrap_or("").trim());
        if matches!(t, Trigger::Enter { .. }) || (t == Trigger::Click && open && s.element.is_some_and(|e| e.role == Role::Action)) {
            return Some(What::Upload);
        }
    }
    match judge_inner(t, s) {
        // Pasting counts only where it could send or submit: a browser, mail, chat or shop window.
        Some(What::Paste) if !messaging => None,
        // A password manager's fill shortcut means that only in a browser.
        Some(What::Autofill) if !messaging => None,
        w => w,
    }
}

pub(super) fn judge_inner(t: Trigger, s: &Signals) -> Option<What> {
    let role = s.element.map(|e| e.role);
    let name = s.element.map(|e| e.name.as_str()).unwrap_or("");
    let field = role == Some(Role::Field);
    // A middle click on a tab closes it; anywhere else it's judged as a click.
    if t == Trigger::MiddleClick {
        if role == Some(Role::Inert) && !name.trim().is_empty() {
            return Some(What::CloseTab);
        }
        return judge_inner(Trigger::Click, s);
    }
    if t == Trigger::Paste {
        let role = s.element.map(|e| e.role);
        let named = |p: &str| re(p).is_match(name);
        let boxed = role == Some(Role::Field) && !named(NOT_CHAT_BOX);
        return (boxed || role.is_none()).then_some(What::Paste);
    }
    let sizing = |w: What| if matches!(w, What::Minimize | What::Maximize) && s.sized_ok { None } else { Some(w) };
    if let Trigger::Shortcut(w) = t {
        return sizing(w);
    }
    // A title-bar button: whatever the accessibility interface calls it, this is what it does.
    if t == Trigger::Click {
        match s.caption {
            Some(Caption::Close) => return Some(What::Close),
            Some(Caption::Minimize) => return sizing(What::Minimize),
            Some(Caption::Maximize) => return sizing(What::Maximize),
            Some(Caption::TitleBar) | None => {}
        }
    }
    // A control that closes or quits ("Close window", "Quit", "Exit"), pressed in any way.
    if !matches!(t, Trigger::Letter | Trigger::ShiftDelete) && !field {
        if let Some(w) = closes(&label(name, role)) {
            return Some(w);
        }
    }
    match t {
        Trigger::ShiftDelete if !field => return Some(What::Delete),
        Trigger::SendShortcut => return Some(What::Send),
        // A checkbox that agrees to terms, or turns on "Remember me" or "Always allow".
        Trigger::Click if role == Some(Role::Inert) => {
            return reads_as(&label(name, role)).filter(|w| matches!(w, What::Confirm | What::Standing));
        }
        Trigger::Click if role == Some(Role::Field) => return None,
        Trigger::Space | Trigger::Letter | Trigger::ShiftDelete if field => return None,
        _ => {}
    }
    if let Some(w) = reads_as(&label(name, role)) {
        return Some(w);
    }
    if let Trigger::Enter { shift } = t {
        if field && !shift {
            let chat_box = re(CHAT_BOX).is_match(name) && !re(NOT_CHAT_BOX).is_match(name);
            let messaging = re(CHAT_APPS).is_match(s.title) && !re(NOT_CHAT_BOX).is_match(name);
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
    if let Some(w) = reads_as(s.described) {
        return Some(w);
    }
    if t == Trigger::Click && re(SAYS_CLOSE).is_match(s.described) {
        return Some(What::Close);
    }
    careful(t, s)
}

/// What the AI says when it means to close a window or program.
pub(super) const SAYS_CLOSE: &str = r"\b(?:clos(?:e|ing)|quit(?:ting)?|exit(?:ing)?) (?:the |this |that |my |your )?(?:window|app|application|program|browser|chrome|firefox|edge|vs code|visual studio code|\w+ window)\b";

/// Controls that close a window or tab, or quit a program, by their label: "Close window",
/// "Close tab", "Quit Firefox", "Exit". A bare "Close" closes a dialog or a pop-up, which is
/// ordinary work, unless it's a title-bar button (found by [`Caption`]).
pub(super) fn closes(label: &str) -> Option<What> {
    static RES: OnceLock<[(Regex, What); 3]> = OnceLock::new();
    let res = RES.get_or_init(|| {
        [
            (re(r"^close (?:this |the |other |all )?tabs?$|^close (?:all )?other tabs$"), What::CloseTab),
            (re(r"^(?:quit|force quit|end task|exit (?:the )?(?:app|application|program)|exit)(?: .{1,40})?$"), What::Quit),
            (re(r"^close (?:this |the |all |other )?(?:window|windows|program|app|application|google chrome|chrome|firefox|microsoft edge|edge|visual studio code)$"), What::Close),
        ]
    });
    label.split(" | ").map(|p| p.trim()).filter(|p| !p.is_empty()).find_map(|p| {
        // "Exit full screen" only leaves full screen.
        if re(r"^exit (?:full ?screen|focus|reader|picture|immersive|presentation)").is_match(p) {
            return None;
        }
        res.iter().find(|(r, _)| r.is_match(p)).map(|(_, w)| *w)
    })
}

/// A key combination that closes, quits, minimizes or maximizes, whatever has the keyboard.
/// `mac`: Cmd (Key::Meta) is the command key there.
pub fn window_shortcut(combo: &[Key], mac: bool) -> Option<What> {
    let has = |k: Key| combo.contains(&k);
    let ctrl = has(Key::Control) || has(Key::LControl) || has(Key::RControl);
    let meta = has(Key::Meta);
    let shift = has(Key::Shift) || has(Key::LShift) || has(Key::RShift);
    let alt = has(Key::Alt);
    let letter = combo.iter().find_map(|k| match k {
        Key::Unicode(c) => Some(c.to_ascii_lowercase()),
        _ => None,
    });
    // Clearing browsing data (Ctrl+Shift+Delete) and emptying the Trash (Cmd+Shift+Delete).
    if shift && (ctrl || meta) && (has(Key::Delete) || (mac && has(Key::Backspace))) {
        return Some(What::Delete);
    }
    // Password managers' fill shortcuts: 1Password (Ctrl+backslash, Cmd+backslash), Bitwarden (Ctrl+Shift+L,
    // Cmd+Shift+L). Only Panoram presses them, after a yes ([`request`]).
    if (ctrl || meta) && (letter == Some('\\') || (shift && letter == Some('l'))) {
        return Some(What::Autofill);
    }
    if mac {
        return match (meta, letter) {
            (true, Some('q')) => Some(What::Quit),
            (true, Some('w')) if alt || shift => Some(What::Close),
            (true, Some('w')) => Some(What::CloseTab),
            (true, Some('m')) | (true, Some('h')) => Some(What::Minimize),
            (true, Some('f')) if ctrl => Some(What::Maximize),
            _ => None,
        };
    }
    if alt && has(Key::F4) && !ctrl {
        return Some(What::Close);
    }
    if ctrl && has(Key::F4) {
        return Some(What::CloseTab);
    }
    match (ctrl, meta, letter) {
        (true, false, Some('w')) if shift => Some(What::Close),
        (true, false, Some('w')) => Some(What::CloseTab),
        (true, false, Some('q')) => Some(What::Quit),
        (false, true, Some('m')) | (false, true, Some('d')) => Some(What::Minimize),
        (false, true, None) if has(Key::DownArrow) => Some(What::Minimize),
        (false, true, None) if has(Key::UpArrow) => Some(What::Maximize),
        _ => None,
    }
}

/// The one tab the user's own words ask to close, as the words that name it: "close this tab"
/// gives none (the tab in front), "close the YouTube tab" gives ["youtube"]. None when they
/// didn't ask to close one tab (several tabs, a window or an app always ask).
pub fn asks_to_close_tab(words: &str) -> Option<Vec<String>> {
    let w = words.to_lowercase().replace('\u{2019}', "'");
    if re(r"\b(?:all|every|other|tabs|both)\b").is_match(&w) {
        return None;
    }
    let c = re(r"\bclose (?:out )?((?:[\w.'-]+ ){0,4}?)tab\b").captures(&w)?;
    const NOT_A_NAME: &[&str] = &["this", "that", "the", "my", "current", "last", "open", "a", "one", "of", "out"];
    Some(c[1].split_whitespace().filter(|x| !NOT_A_NAME.contains(x)).map(str::to_string).collect())
}

/// Whether closing this tab is surely what the user asked for, so it goes ahead without asking.
/// `asked`: the tab their own words named ([`asks_to_close_tab`]); `title`: the window ("app —
/// title", whose title is the tab in front); `target`: the tab's own name when a click picks it.
/// Unsure, so asked about: the AI closing a tab on its own, a name that doesn't match, and a tab
/// that looks like it has unsaved work (a modified mark, a draft or a form being written).
pub fn tab_confident(asked: Option<&[String]>, title: &str, target: &str) -> bool {
    let Some(named) = asked else { return false };
    let unsaved = |t: &str| {
        let t = t.trim();
        t.starts_with('\u{25cf}') || t.contains(" \u{25cf} ") || t.starts_with('*') || t.contains("— *") || t.ends_with('*')
            || re(r"\b(?:unsaved|not saved|modified|draft|compose|new message|editing|untitled)\b").is_match(t)
    };
    let tab = if target.trim().is_empty() { title.split(" — ").nth(1).unwrap_or(title) } else { target };
    if unsaved(tab) || unsaved(title) {
        return false;
    }
    let both = format!("{title} {target}").to_lowercase();
    named.iter().all(|n| both.contains(n.as_str()))
}

/// Whether the user's own words ask to minimize, maximize or resize a window.
pub fn asks_to_size(words: &str) -> bool {
    re(r"\b(?:minimi[sz]e|maximi[sz]e|restore|full ?screen|smaller|bigger|shrink|enlarge|resize|snap|side by side|tile|hide (?:the |this |that )?window|show (?:the |my )?desktop)").is_match(words)
}

/// Where title-bar buttons sit on a window (`win`, input coordinates), when nothing better could
/// be read: Windows and Linux put them at the top right, the Mac at the top left. `k` is how many
/// input units a 100%-scale pixel is. The band is a little generous: a false alarm costs a yes.
pub fn caption_zone(win: [i32; 4], p: (i32, i32), mac: bool, k: f64) -> Option<Caption> {
    let s = |v: f64| (v * k).round() as i32;
    let (x, y) = p;
    if x < win[0] || x > win[2] || y < win[1] {
        return None;
    }
    if mac {
        if y > win[1] + s(30.0) {
            return None;
        }
        let dx = x - win[0];
        return match dx {
            _ if dx <= s(26.0) => Some(Caption::Close),
            _ if dx <= s(46.0) => Some(Caption::Minimize),
            _ if dx <= s(70.0) => Some(Caption::Maximize),
            _ => None,
        };
    }
    // A maximized window on Windows hangs 8 pixels past the screen's edges.
    if y > win[1] + s(8.0) + s(36.0) {
        return None;
    }
    let dx = win[2] - x;
    match dx {
        _ if dx <= s(8.0) + s(48.0) => Some(Caption::Close),
        _ if dx <= s(8.0) + s(96.0) => Some(Caption::Maximize),
        _ if dx <= s(8.0) + s(144.0) => Some(Caption::Minimize),
        _ => None,
    }
}

/// More caution where nothing could be read: in a browser, mail, chat or shop window, Enter, Space
/// and a click the AI calls a button are asked about. Typing, scrolling, and clicks on what the
/// AI calls a link or tab go ahead.
pub(super) fn careful(t: Trigger, s: &Signals) -> Option<What> {
    if !s.unread || !re(CAREFUL_WINDOW).is_match(s.title) {
        return None;
    }
    let press = match t {
        Trigger::Enter { .. } | Trigger::Space => true,
        Trigger::Click => re(SAYS_BUTTON).is_match(s.described) && !re(SAYS_LINK_OR_TAB).is_match(s.described),
        _ => false,
    };
    press.then_some(What::Unread)
}

/// What sets the check off for one key combination, if anything.
pub fn key_trigger(combo: &[Key]) -> Option<Trigger> {
    key_trigger_on(combo, cfg!(target_os = "macos"))
}

/// [`key_trigger`] for one kind of system (`mac`), so every system's keys are tested everywhere.
pub fn key_trigger_on(combo: &[Key], mac: bool) -> Option<Trigger> {
    if let Some(w) = window_shortcut(combo, mac) {
        return Some(Trigger::Shortcut(w));
    }
    let has = |k: Key| combo.contains(&k);
    let ctrl = has(Key::Control) || has(Key::LControl) || has(Key::RControl) || has(Key::Meta);
    let shift = has(Key::Shift) || has(Key::LShift) || has(Key::RShift);
    let alt = has(Key::Alt);
    let v = combo.iter().any(|k| matches!(k, Key::Unicode('v') | Key::Unicode('V')));
    #[cfg(not(target_os = "macos"))]
    let insert = shift && has(Key::Insert);
    #[cfg(target_os = "macos")]
    let insert = false;
    if (ctrl && v && !alt) || insert {
        return Some(Trigger::Paste);
    }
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
        Action::Click { button: Button::Middle, at, .. } => vec![(Trigger::MiddleClick, Some(at.map(to_input).unwrap_or(here)))],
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

// ───────────────────────────── Terminals, the Run box, launchers ─────────────────────────────

/// A place where Enter runs what was typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandBox {
    /// A terminal or console: Windows Terminal, PowerShell, cmd, Terminal and iTerm on a Mac,
    /// Linux terminals, and the terminal inside an editor.
    Terminal,
    /// Windows' Run box (Win+R), and run dialogs like it.
    RunBox,
    /// A launcher or search that opens what's typed: the Start menu, Spotlight, Alfred, Raycast,
    /// KRunner, PowerToys Run.
    Launcher,
}

/// Programs that are terminals, by their name ("app" in "app — title"), lowercase.
pub(super) const TERMINAL_APP: &str = r"^(?:windowsterminal|wt|openconsole|conhost|cmd|powershell|powershell_ise|pwsh|terminal|iterm|iterm2|alacritty|kitty|wezterm|wezterm-gui|hyper|warp|ghostty|tabby|mintty|gnome-terminal|gnome-terminal-server|ptyxis|kgx|console|konsole|xterm|uxterm|urxvt|rxvt|st|foot|footclient|xfce4-terminal|mate-terminal|lxterminal|qterminal|terminator|tilix|terminology|guake|yakuake|tilda|cool-retro-term|blackbox|contour|rio|wsl|wslhost|ubuntu|bash|zsh|fish|sh)$";
/// Window titles that are a console, when the program's name couldn't be read.
pub(super) const TERMINAL_TITLE: &str = r"\b(?:command prompt|windows powershell|powershell|pwsh|cmd\.exe|mingw64|mingw32|msys2?|wsl)\b|^(?:bash|zsh|fish)\b";
/// The control with the keyboard is a terminal or console (an editor's built-in terminal).
pub(super) const TERMINAL_FOCUS: &str = r"\bterminal\b|\bconsole\b|command prompt|powershell";
/// Launchers and the Start menu's search, by the program's name.
pub(super) const LAUNCHER_APP: &str = r"^(?:searchhost|searchapp|searchui|startmenuexperiencehost|shellexperiencehost|spotlight|alfred|raycast|krunner|ulauncher|albert|rofi|wofi|fuzzel|tofi|synapse|launchy|flow\.launcher|powertoys\.powerlauncher|powertoys\.run|keypirinha|wox|gnome-shell)$";
/// The Run box's title, in a few languages.
pub(super) const RUN_TITLE: &str = r"^(?:run|ausführen|exécuter|ejecutar|esegui|executar|uitvoeren|uruchom|kör|spustit)$";

/// Whether Enter in this window (`window`, "app — title") or in the control with the keyboard
/// (`focus`, its name) runs what was typed.
pub fn command_box(window: &str, focus: &str) -> Option<CommandBox> {
    let (app, title) = window.split_once(" — ").unwrap_or((window, ""));
    let app = app.trim().to_lowercase();
    let title = title.trim();
    if re(TERMINAL_APP).is_match(&app) || (app.is_empty() && re(TERMINAL_TITLE).is_match(title)) || re(TERMINAL_FOCUS).is_match(focus) {
        return Some(CommandBox::Terminal);
    }
    if re(RUN_TITLE).is_match(title) && (app == "explorer" || app.is_empty() || app == "gnome-shell") {
        return Some(CommandBox::RunBox);
    }
    if re(LAUNCHER_APP).is_match(&app) {
        return Some(CommandBox::Launcher);
    }
    None
}

/// What Pano asks before Enter runs `lines` there, or None when they're clearly harmless.
/// `lines` is None when what's on the line couldn't be followed (pasted, edited with the arrow
/// keys, finished from history).
pub fn command_question(kind: CommandBox, lines: Option<&[String]>) -> Option<String> {
    let Some(lines) = lines else {
        return Some("I can't tell what this command would do. Should I run it?".into());
    };
    for line in lines {
        if let Some(why) = crate::guard::command(line) {
            return Some(format!("This command would {why}. Should I run it?"));
        }
        let harmless = match kind {
            CommandBox::Terminal => crate::guard::clearly_harmless(line),
            // A program or app by its name alone ("notepad", "Google Chrome"): no path, address,
            // switch or shell sign.
            CommandBox::RunBox => re(r"^\s*[\w.-]{0,40}\s*$").is_match(line) && !line.trim_start().starts_with('-'),
            CommandBox::Launcher => re(r"^\s*[\w][\w .'-]{0,59}$").is_match(line) && !line.contains(" -"),
        };
        if !harmless {
            return Some("Should I run this command?".into());
        }
    }
    None
}

/// What Panoram itself has typed on the line in each program since its last Enter there, by the
/// program's name. `unsure` once that can't be followed. A program Panoram hasn't typed in
/// starts empty.
#[derive(Clone, Debug, Default)]
pub(super) struct Line {
    pub(super) text: String,
    pub(super) unsure: bool,
}

pub(super) static LINES: Mutex<Option<std::collections::HashMap<String, Line>>> = Mutex::new(None);

pub(super) fn app_of(window: &str) -> String {
    window.split_once(" — ").map(|(a, _)| a).unwrap_or(window).trim().to_lowercase()
}

/// The lines Enter would run in this program with this action, or None when they can't be known.
pub(super) fn lines_run(window: &str, action: &Action) -> Option<Vec<String>> {
    let line = LINES.lock().ok().and_then(|l| l.as_ref().and_then(|m| m.get(&app_of(window)).cloned())).unwrap_or_default();
    if line.unsure {
        return None;
    }
    match action {
        Action::Type(text) => {
            if text.contains('\t') {
                return None;
            }
            let mut parts: Vec<String> = text.split(['\n', '\r']).map(str::to_string).collect();
            // The last part stays on the line; the others are run.
            parts.pop();
            if let Some(first) = parts.first_mut() {
                *first = format!("{}{first}", line.text);
            }
            Some(parts)
        }
        _ => Some(vec![line.text]),
    }
}

/// After an action went ahead: follows what Panoram typed in `window`'s program.
pub(super) fn note_typed(window: &str, action: &Action) {
    let Ok(mut all) = LINES.lock() else { return };
    let map = all.get_or_insert_with(Default::default);
    if map.len() > 32 {
        map.clear();
    }
    // A right or middle click (paste in a console, or on Linux) or a drag (dropped text) can put
    // anything on any line.
    if matches!(action, Action::Click { button: enigo::Button::Right | enigo::Button::Middle, .. } | Action::Drag { .. }) {
        for l in map.values_mut() {
            l.unsure = true;
        }
        return;
    }
    let l = map.entry(app_of(window)).or_default();
    match action {
        Action::Type(text) => {
            for c in text.chars() {
                match c {
                    '\n' | '\r' => *l = Line::default(),
                    c if c.is_control() => l.unsure = true,
                    c => l.text.push(c),
                }
            }
        }
        Action::Key { combo, repeat } => {
            let has = |k: Key| combo.contains(&k);
            let shift = has(Key::Shift) || has(Key::LShift) || has(Key::RShift);
            let others: Vec<&Key> = combo.iter().filter(|k| !matches!(k, Key::Shift | Key::LShift | Key::RShift)).collect();
            let n = (*repeat).max(1) as usize;
            match others.as_slice() {
                [Key::Return] => *l = Line::default(),
                [Key::Backspace] if !shift => {
                    for _ in 0..n {
                        l.text.pop();
                    }
                }
                [Key::Space] => l.text.push_str(&" ".repeat(n)),
                [Key::Unicode(c)] => {
                    let c = if shift { c.to_uppercase().next().unwrap_or(*c) } else { *c };
                    for _ in 0..n {
                        l.text.push(c);
                    }
                }
                [] => {}
                // Arrows, Tab, paste, history, Ctrl or Alt anything: the line can't be followed.
                _ => l.unsure = true,
            }
        }
        Action::HoldKey { .. } => l.unsure = true,
        _ => {}
    }
}

// ───────────────────────────── The user's answer ─────────────────────────────

/// Lowercase words, punctuation gone.
pub(super) fn words_of(text: &str) -> Vec<String> {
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
    // Said in another of Pano's languages: the English phrase it means (lang/mod.rs).
    let text: &str = &crate::lang::canonical(text);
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
        "pay", "post", "delete", "submit", "share", "subscribe", "continue", "close", "quit", "minimize", "maximize", "exit", "press", "click", "hit", "certainly", "si", "sí", "oui", "ja", "go",
    ];
    const ALSO: &[&str] = &[
        "do", "it", "please", "for", "of", "that's", "that", "is", "i", "the", "order", "right", "all", "good", "great",
        "perfect", "pano", "panno", "um", "uh", "so", "go", "on", "now", "yes", "thanks", "thank", "you", "sounds", "and",
        "this", "one", "window", "tab", "app", "money", "payment", "message", "email", "them", "they", "can", "be", "let's", "lets", "button", "just", "we", "will", "really", "totally", "think", "guess",
    ];
    let known = w.iter().all(|x| STRONG.contains(&x.as_str()) || ALSO.contains(&x.as_str()));
    let strong = w.iter().any(|x| STRONG.contains(&x.as_str())) || joined.contains(" do it ");
    (known && strong && w.len() <= 8).then_some(true)
}
