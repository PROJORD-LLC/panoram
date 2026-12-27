//! What an action would do: the kinds of action that need the user's yes, and the words that show them.

use super::*;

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
    /// Panoram couldn't read what the button or key would do, in a window where it could matter.
    Unread,
    /// Close a window: its title bar's close button, Alt+F4, a "Close window" menu item.
    Close,
    /// Close a tab or document: Ctrl+W, Cmd+W, Ctrl+F4.
    CloseTab,
    /// Quit a program: Cmd+Q, Ctrl+Q, "Quit" or "Exit" in a menu.
    Quit,
    /// Minimize or hide a window (asked about only when the user didn't ask for it).
    Minimize,
    /// Maximize or restore a window (asked about only when the user didn't ask for it).
    Maximize,
    /// Run what was typed in a terminal, the Run box or a launcher ([`command_box`]).
    RunCommand,
    /// Paste into a message, mail or form box (Ctrl+V, Cmd+V, a Paste menu item).
    Paste,
    /// Upload a file: the Open button of a browser's or mail program's file picker, or a file
    /// dragged out of the file manager into another window.
    Upload,
    /// Throw away unsaved work: "Don't save", "Discard changes".
    Discard,
    SignIn,
    SignOut,
    /// Create an account.
    SignUp,
    /// Something that keeps happening by itself: "Always allow", "Remember me", mail forwarding
    /// and filters, auto-renew, scheduled tasks.
    Standing,
    /// Open or install a program downloaded from the internet.
    RunFile,
    /// Have the user's password manager fill in a saved password ([`request`] presses its own
    /// shortcut; the AI never sees the password).
    Autofill,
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
            What::Unread => "I can't tell what this button does. Should I press it?",
            What::Close => "Should I close this window?",
            What::CloseTab => "Should I close this tab?",
            What::Quit => "Should I quit this app?",
            What::Minimize => "Should I minimize this window?",
            What::Maximize => "Should I maximize this window?",
            What::RunCommand => "Should I run this command?",
            What::Paste => "Should I paste it?",
            What::Upload => "Should I upload it?",
            What::Discard => "Should I throw away the unsaved changes?",
            What::SignIn => "Should I click through the sign-in for you?",
            What::SignOut => "Should I sign out?",
            What::SignUp => "Should I create the account?",
            What::Standing => "Should I turn that on?",
            What::RunFile => "Should I open the program?",
            What::Autofill => "Should I fill in your saved password?",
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
            What::Unread => "press something it couldn't read",
            What::Close => "close the window",
            What::CloseTab => "close the tab",
            What::Quit => "quit the app",
            What::Minimize => "minimize the window",
            What::Maximize => "maximize or restore the window",
            What::RunCommand => "run a command",
            What::Paste => "paste into a message or form",
            What::Upload => "upload a file",
            What::Discard => "discard unsaved changes",
            What::SignIn => "sign in",
            What::SignOut => "sign out",
            What::SignUp => "create an account",
            What::Standing => "turn on something that keeps happening by itself",
            What::RunFile => "open a downloaded program",
            What::Autofill => "fill in a saved password",
        }
    }

    /// Every kind, in the order the request tool lists them.
    pub const ALL: [What; 29] = [
        What::Order, What::Checkout, What::Buy, What::Pay, What::Subscribe, What::Send, What::Post, What::Share, What::Money,
        What::Delete, What::Access, What::Submit, What::Confirm, What::Unread, What::Close, What::CloseTab, What::Quit,
        What::Minimize, What::Maximize, What::RunCommand, What::Paste, What::Upload, What::Discard, What::SignIn,
        What::SignOut, What::SignUp, What::Standing, What::RunFile, What::Autofill,
    ];

    /// The kind's name in the request tool ([`REQUEST_TOOL`]): "send", "close_tab".
    pub fn id(self) -> &'static str {
        match self {
            What::Order => "order",
            What::Checkout => "checkout",
            What::Buy => "buy",
            What::Pay => "pay",
            What::Subscribe => "subscribe",
            What::Send => "send",
            What::Post => "post",
            What::Share => "share",
            What::Money => "money",
            What::Delete => "delete",
            What::Access => "access",
            What::Submit => "submit",
            What::Confirm => "confirm",
            What::Unread => "unread",
            What::Close => "close",
            What::CloseTab => "close_tab",
            What::Quit => "quit",
            What::Minimize => "minimize",
            What::Maximize => "maximize",
            What::RunCommand => "run_command",
            What::Paste => "paste",
            What::Upload => "upload",
            What::Discard => "discard",
            What::SignIn => "sign_in",
            What::SignOut => "sign_out",
            What::SignUp => "sign_up",
            What::Standing => "standing_rule",
            What::RunFile => "run_file",
            What::Autofill => "autofill",
        }
    }

    /// Kinds that name no action of their own: the door holds them only by a control's words.
    pub const GENERIC: [What; 2] = [What::Confirm, What::Submit];

    pub fn from_id(id: &str) -> Option<What> {
        let id = id.trim().to_ascii_lowercase();
        What::ALL.into_iter().find(|w| w.id() == id)
    }

    /// Whether a yes to `self` covers a press read as `other`. Only the same kind, except that
    /// one press on a checkout page reads as placing the order, checking out, buying or paying,
    /// whichever words the shop put on it: a yes to one of those is a yes to that press.
    pub fn covers(self, other: What) -> bool {
        let buying = |w: What| matches!(w, What::Order | What::Checkout | What::Buy | What::Pay);
        self == other || (buying(self) && buying(other))
    }
}

/// Words on a control, near it, or in what the AI said, that mean it commits something: (language,
/// pattern, what). Checked in order, so longer phrases come before the words inside them ("send
/// money" before "send"). Patterns match lowercase text, whole words only.
pub(super) const WORDS: &[(&str, &str, What)] = &[
    // English.
    ("en", r"(?:place|submit|complete|confirm|finish|review and place) (?:your |my |the |this )?order", What::Order),
    ("en", r"order now|buy now and pay|pay and order", What::Order),
    ("en", r"don'?t save|do not save|close without saving|discard(?: changes| draft| edits)?|lose (?:your )?changes|revert (?:changes|file)", What::Discard),
    ("en", r"always allow|always open|remember (?:this|my|me|choice|decision|this device|password)|don'?t ask (?:me )?again|trust this (?:device|computer|browser)|keep me (?:signed|logged) in|stay (?:signed|logged) in|(?:turn on |enable )?auto-?renew(?:al)?|(?:enable|add|set up|turn on) forwarding|forwarding address|create (?:a )?filter|schedule send|create (?:basic )?task", What::Standing),
    ("en", r"accept all|accept cookies|allow all(?: cookies)?|accept|agree", What::Confirm),
    ("en", r"sign ?out|log ?out|log off|sign off", What::SignOut),
    ("en", r"sign ?up|create (?:an |your |my |a new |new )?account|register|join now|join for free", What::SignUp),
    ("en", r"sign ?in|log ?in|continue with (?:google|apple|microsoft|facebook|github)|use (?:a |your )?passkey", What::SignIn),
    ("en", r"run anyway|open anyway|keep anyway|install(?: now| anyway| update)?", What::RunFile),
    ("en", r"paste", What::Paste),
    ("en", r"transfer ownership|make (?:it )?public|give (?:\w+ )?access|allow access|grant access|add (?:as )?(?:a )?(?:member|admin|owner|collaborator)", What::Access),
    ("en", r"send money|send payment|transfer money|wire transfer|transfer|withdraw|wire", What::Money),
    ("en", r"check ?out|proceed to (?:checkout|payment)", What::Checkout),
    ("en", r"buy|purchase|place (?:a )?bid|bid now|1-click|one-click|rent", What::Buy),
    ("en", r"pay|donate|payment", What::Pay),
    ("en", r"subscribe|start (?:my |your |a )?(?:free )?trial|upgrade|renew", What::Subscribe),
    ("en", r"send|resend|send now", What::Send),
    ("en", r"post|publish|tweet|go live|repost|retweet", What::Post),
    ("en", r"share", What::Share),
    ("en", r"delete|permanently|erase|empty (?:the )?(?:trash|recycle bin|bin)|wipe|factory reset|close (?:my |your )?account|deactivate|remove (?:account|member|user|access|from (?:team|group|organization|org))", What::Delete),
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
pub(super) const TITLE_WORDS: &[(&str, &str, What)] = &[
    ("en", r"place (?:your )?order|review (?:your )?order|order review|confirm (?:your )?order", What::Order),
    ("en", r"check ?out|payment|billing|pay now|complete (?:your )?purchase|purchase|buy now", What::Checkout),
    ("en", r"send money|transfer money|transfers?|wire", What::Money),
    ("en", r"delete (?:your |my )?account|close (?:your |my )?account", What::Delete),
    ("es", r"pago|finalizar compra", What::Checkout),
    ("fr", r"paiement|commande", What::Checkout),
    ("de", r"kasse|bezahlung|zahlung", What::Checkout),
];

/// Windows where a press Panoram can't read could buy or send something: browsers, mail, chat
/// and shops. "app — title".
pub(super) const CAREFUL_WINDOW: &str = r"firefox|chrome|chromium|brave|msedge|\bedge\b|opera|vivaldi|safari|epiphany|librewolf|waterfox|floorp|\bzen\b|\barc\b|tor browser|falkon|konqueror|thunderbird|evolution|geary|kmail|mailspring|\bmail\b|outlook|whatsapp|slack|teams|discord|messenger|telegram|signal|wechat|skype|element|\bchat\b|\bshop|store\b|\bcart\b|basket|checkout|amazon|ebay|etsy|walmart|aliexpress|\border";

/// How the AI describes a click it's making on a button, and on things that only open or show
/// something (a link, a tab) — those pass even when unread.
pub(super) const SAYS_BUTTON: &str = r"\bbutton\b";
pub(super) const SAYS_LINK_OR_TAB: &str = r"\b(?:link|tab|menu|search result|result)\b";

/// Programs where Enter in the message box sends it.
pub(super) const MESSAGING: &str = r"whatsapp|slack|microsoft teams|\bteams\b|discord|messenger|telegram|signal|wechat|skype|imessage|\bmessages\b|google chat|\bchat\b|instagram|linkedin|outlook|thunderbird|\bmail\b";

/// Chat programs, where Enter in any text box sends. Not mail: in a mail program Enter starts a
/// new line and sending takes Ctrl+Enter or Alt+S ([`Trigger::SendShortcut`]), so an unnamed box
/// there (Gmail's search, named only by what's typed in it) was held as "send it" (Dec 22, 2026).
pub(super) const CHAT_APPS: &str = r"whatsapp|slack|microsoft teams|\bteams\b|discord|messenger|telegram|signal|wechat|skype|imessage|\bmessages\b|google chat|\bchat\b|instagram|linkedin";

/// Names of text boxes where Enter sends what's written.
pub(super) const CHAT_BOX: &str = r"message|reply|comment|chat|write|post|tweet|compose|\baa\b|send";
/// Text boxes where Enter only searches or moves on.
pub(super) const NOT_CHAT_BOX: &str = r"search|find|filter|address|url|subject|\bto\b|\bcc\b|\bbcc\b|password|email address|user ?name";

pub(super) fn compiled(list: &'static [(&'static str, &'static str, What)]) -> Vec<(Regex, What)> {
    list.iter()
        .map(|(_, p, w)| (Regex::new(&format!(r"(?i)(?:^|\b|\s)(?:{p})(?:\b|$)")).expect("screen guard word"), *w))
        .collect()
}

pub(super) fn words() -> &'static [(Regex, What)] {
    static W: OnceLock<Vec<(Regex, What)>> = OnceLock::new();
    W.get_or_init(|| compiled(WORDS))
}

pub(super) fn title_words() -> &'static [(Regex, What)] {
    static W: OnceLock<Vec<(Regex, What)>> = OnceLock::new();
    W.get_or_init(|| compiled(TITLE_WORDS))
}

pub(super) fn re(p: &str) -> Regex {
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

/// Whether any words in `text` (a window's) read as `what`, or as a kind a yes to it covers.
pub(super) fn window_shows(what: What, text: &str) -> bool {
    let text = text.replace(['\u{2019}', '\u{2018}'], "'");
    words().iter().any(|(r, w)| (w.covers(what) || what.covers(*w)) && r.is_match(&text))
}

pub(super) fn title_reads_as(title: &str) -> Option<What> {
    title_words().iter().find(|(r, _)| r.is_match(title)).map(|(_, w)| *w)
}
