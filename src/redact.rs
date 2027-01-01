//! The one redaction step. Every route that captures or reads what's on the screen, or writes or
//! sends text Panoram saw or was told, goes through here before anything leaves the computer or
//! reaches a disk: the AI's screenshots and the fast player's frames for its coach (pictures),
//! the Training Program's recordings (tester/censor.rs uses these rules), the log, lessons and
//! usage data (text). The `every_capture_redacts` test below fails when a new route skips it.
//!
//! What's blanked, on every system:
//! - **Password managers' windows**, whole ([`PASSWORD_MANAGERS`]).
//! - **Fields that take a secret** in the window in front: password fields (the system marks
//!   them), and fields named for a card number, security code (CVC), expiry date, one-time code,
//!   PIN or recovery phrase ([`secret_field`]), found through the accessibility interface (UI
//!   Automation, the Mac's accessibility interface, AT-SPI).
//! - **Text that is a secret**: card numbers (they pass the Luhn check), one-time codes next to the
//!   word "code", and what follows "password:" or "PIN:" ([`text`]), besides the API keys and
//!   sign-in tokens logs.rs already takes out.
//!
//! What it can't see: a field a program draws without telling the accessibility interface (a
//! game, some canvas-drawn pages). Password fields show dots there anyway; cards and codes in
//! such a window would show.

use image::RgbaImage;
use regex::Regex;
use std::sync::LazyLock;

/// Password managers, by program file name (lowercase, without .exe) or the program's own
/// name. The Mac's Keychain Access and Passwords, GNOME's Passwords and Keys (seahorse) and
/// Secrets, and KDE's wallet manager are password managers too.
pub const PASSWORD_MANAGERS: &[&str] = &[
    "1password", "1password 7", "bitwarden", "keepass", "keepass2", "keepassxc", "lastpass", "dashlane", "keeper",
    "keeperpasswordmanager", "enpass", "nordpass", "roboform", "protonpass", "proton pass", "passwordsafe", "pwsafe",
    "sticky password", "keychain access", "passwords", "seahorse", "secrets", "kwalletmanager5", "kwalletmanager6",
];

/// Whether a program (its file name, or its own name) is a password manager.
pub fn password_manager(stem: &str, program: &str) -> bool {
    PASSWORD_MANAGERS.contains(&stem.to_lowercase().as_str()) || PASSWORD_MANAGERS.contains(&program.to_lowercase().as_str())
}

/// Fields that take a secret, by the name the accessibility interface gives them.
static SECRET_FIELD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)password|passcode|passphrase|\bpin\b|card ?number|credit card|debit card|\bcc-|cvc|cvv|\bcsc\b|security code|expir|\bexp\b|mm ?/ ?yy|one-time|verification code|\botp\b|2fa|two-factor|auth(?:entication)? code|sign-in code|login code|recovery code|seed phrase|private key|secret").unwrap()
});

/// Whether a field takes a secret: a password field (`password`, as the system marks it), or
/// one named for a password, card, security code, expiry, one-time code or PIN.
pub fn secret_field(name: &str, password: bool) -> bool {
    password || SECRET_FIELD.is_match(name)
}

/// Digits that may be a card number: 13 to 19, spaces or dashes allowed between them.
static CARD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b\d(?:[ -]?\d){12,18}\b").unwrap());

fn luhn_ok(m: &str) -> bool {
    let d: Vec<u32> = m.chars().filter_map(|c| c.to_digit(10)).collect();
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            if i % 2 == 1 {
                let y = x * 2;
                if y > 9 { y - 9 } else { y }
            } else {
                x
            }
        })
        .sum();
    (13..=19).contains(&d.len()) && sum % 10 == 0
}

/// Digits in one of Panoram's own id formats, which aren't card numbers whatever the Luhn check
/// says: a time stamp `YYYYMMDD-HHMMSS`, as recording ids start ("20261223-184829-visual-studio-code"
/// was written to the log as "[card]-visual-studio-code", Dec 23, 2026).
fn known_id(m: &str) -> bool {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})(\d{2})(\d{2})-(\d{2})(\d{2})(\d{2})$").unwrap());
    STAMP.captures(m).is_some_and(|c| {
        let n = |i: usize| c[i].parse::<u32>().unwrap_or(99);
        (1..=12).contains(&n(2)) && (1..=31).contains(&n(3)) && n(4) < 24 && n(5) < 60 && n(6) < 60
    })
}

/// A card number: passes the Luhn check and isn't one of Panoram's own ids ([`known_id`]).
fn is_card(m: &str) -> bool {
    luhn_ok(m) && !known_id(m)
}

/// Whether the text holds a payment card number (it passes the Luhn check).
pub fn card_number(text: &str) -> bool {
    CARD.find_iter(text).any(|m| is_card(m.as_str()))
}

/// A one-time code or PIN said to be one: "code 482913", "your verification code is 482 913",
/// "PIN: 1234".
static CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:code|otp|passcode|pin|one-time password)\b(?:\s+is)?\s*[:=]?\s*(\d{3}[ \-]?\d{1,5}|\d{4,8})\b").unwrap()
});
/// What follows "password:" or "passphrase =".
static PASSWORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b(?:password|passphrase|passwd|pwd)\b\s*[:=]\s*(\S+)").unwrap());

/// `text` with every secret taken out: API keys and sign-in tokens (logs.rs), card numbers, one-time
/// codes and PINs, and passwords written after "password:". For anything written or sent.
pub fn text(s: &str) -> String {
    let s = crate::logs::scrub(s);
    let s = CARD.replace_all(&s, |c: &regex::Captures| if is_card(&c[0]) { "[card]".to_string() } else { c[0].to_string() });
    let s = CODE.replace_all(&s, |c: &regex::Captures| c[0].replace(&c[1], "[code]"));
    let s = PASSWORD.replace_all(&s, |c: &regex::Captures| c[0].replace(&c[1], "[password]"));
    s.into_owned()
}

/// A box on screen, in the pixels of the screen's own pictures: left, top, right, bottom.
pub type Box4 = [i32; 4];

/// Blanks `boxes` (screen pixels) in a picture whose top-left corner is at `origin` (screen pixels).
pub fn blank(img: &mut RgbaImage, origin: (i32, i32), boxes: &[Box4]) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    for b in boxes {
        // A pixel more on each side, so nothing at the edge shows.
        let x0 = (b[0] - origin.0 - 1).clamp(0, w);
        let y0 = (b[1] - origin.1 - 1).clamp(0, h);
        let x1 = (b[2] - origin.0 + 1).clamp(0, w);
        let y1 = (b[3] - origin.1 + 1).clamp(0, h);
        for y in y0..y1 {
            for x in x0..x1 {
                let p = img.get_pixel_mut(x as u32, y as u32);
                p.0 = [0, 0, 0, 255];
            }
        }
    }
}

/// What to blank on screen now, in input coordinates (pixels on Windows and Linux, points on a
/// Mac): every password manager's window, the field with the keyboard when it takes a secret, and
/// every field in the window in front that takes a secret.
///
/// Reading a whole window's fields takes about half a second (measured on Windows: 450 ms on a
/// 200 to 300 ms on the windows tried), while a screenshot takes about 30. So the fields come from the last reading of
/// the same window, and each call starts a new reading in the background for the next. A window
/// not read yet is read now, before the picture, only when its title says it's for paying,
/// signing in or a code ([`SENSITIVE_TITLE`]); elsewhere the field with the keyboard is blanked
/// at once and the rest from the next picture on.
pub fn secret_boxes() -> Vec<Box4> {
    #[cfg(test)]
    if let Some(b) = FAKE_BOXES.lock().ok().and_then(|b| b.clone()) {
        return b;
    }
    let mut out = crate::tester::password_manager_boxes();
    // The checkout's card form, where Windows can't leave it out of the picture (Remote Desktop).
    #[cfg(windows)]
    if !crate::screen::left_out::by_windows() {
        if let Some((x, y, w, h)) = crate::widgets::checkout::rect() {
            out.push([x, y, x + w, y + h]);
        }
    }
    if let Some(e) = crate::screen_guard::read::focused() {
        if secret_field(&e.name, false) || card_number(&e.name) || crate::screen_guard::read::focus_is_password() {
            out.extend(e.rect);
        }
    }
    let (key, title) = crate::tester::front_key();
    let known = LATEST.lock().ok().and_then(|l| l.as_ref().filter(|(k, _)| *k == key).map(|(_, b)| b.clone()));
    match known {
        Some(b) => {
            out.extend(b);
            refresh_in_background();
        }
        None if SENSITIVE_TITLE.is_match(&title) => {
            if let Some((k, b)) = crate::tester::front_secret_fields() {
                out.extend(b.iter().copied());
                if let Ok(mut l) = LATEST.lock() {
                    *l = Some((k, b));
                }
            }
        }
        None => refresh_in_background(),
    }
    out
}

/// A window title that says it's for paying, signing in or a code.
static SENSITIVE_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)checkout|payment|pay|billing|card|wallet|bank|sign[ -]?in|log[ -]?in|password|verif|two-factor|2fa|one-time|code|account security").unwrap()
});

/// The last reading of a window's secret fields: the window's key and the boxes.
static LATEST: std::sync::Mutex<Option<(String, Vec<Box4>)>> = std::sync::Mutex::new(None);

/// Reads the window in front's secret fields on a thread of its own, one reading at a time.
fn refresh_in_background() {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if BUSY.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let started = std::thread::Builder::new().name("redact-read".into()).spawn(|| {
        if let Some(r) = crate::tester::front_secret_fields() {
            if let Ok(mut l) = LATEST.lock() {
                *l = Some(r);
            }
        }
        BUSY.store(false, std::sync::atomic::Ordering::Release);
    });
    if started.is_err() {
        BUSY.store(false, std::sync::atomic::Ordering::Release);
    }
}

#[cfg(test)]
pub static FAKE_BOXES: std::sync::Mutex<Option<Vec<Box4>>> = std::sync::Mutex::new(None);

/// The step for a picture of the screen, made smaller: blanks what [`secret_boxes`] finds. `scale` is its pixels per screen pixel, `origin` where
/// its top-left corner is on screen (screen pixels).
pub fn picture_scaled(img: &mut RgbaImage, origin: (i32, i32), scale: f64) {
    picture_with(img, origin, scale, secret_boxes());
}

/// The same, with boxes found already ([`secret_boxes`], run beside the capture to save time).
pub fn picture_with(img: &mut RgbaImage, origin: (i32, i32), scale: f64, boxes: Vec<Box4>) {
    if boxes.is_empty() {
        return;
    }
    let ipp = crate::screen::input_per_pixel().max(1e-6);
    let at = |v: i32, o: i32| (((v as f64 / ipp) - o as f64) * scale).round() as i32;
    let boxes: Vec<Box4> = boxes.iter().map(|b| [at(b[0], origin.0), at(b[1], origin.1), at(b[2], origin.0), at(b[3], origin.1)]).collect();
    blank(img, (0, 0), &boxes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recording's id starts with a time stamp that can pass the Luhn check: it stays as it is,
    /// while a card number with the same digits grouped as cards are is still taken out.
    #[test]
    fn recording_ids_arent_card_numbers() {
        assert!(luhn_ok("20261223-184809"), "the example has to pass the Luhn check");
        assert_eq!(text("thinned 20261223-184809-visual-studio-code: 201 frames"), "thinned 20261223-184809-visual-studio-code: 201 frames");
        assert!(!card_number("20261223-184809-windows-terminal-host"));
        assert_eq!(text("card 4111 1111 1111 1111"), "card [card]");
        assert!(card_number("4111-1111-1111-1111"));
    }

    #[test]
    fn takes_secrets_out_of_text() {
        let t = text("paid with 4111 1111 1111 1111 and code 482913, password: hunter22 sk-ant-abcdefghijklmnopqrstuvwxyz");
        assert!(!t.contains("4111"), "{t}");
        assert!(!t.contains("482913"), "{t}");
        assert!(!t.contains("hunter22"), "{t}");
        assert!(!t.contains("sk-ant-"), "{t}");
        // Ordinary numbers stay: not a card (fails Luhn), not called a code.
        let t = text("order 1234567890123 shipped, 3 items, room 4821");
        assert!(t.contains("1234567890123") && t.contains("4821"), "{t}");
        assert!(text("Your verification code is 482 913").contains("[code]"));
        assert!(text("PIN: 1234").contains("[code]"));
    }

    #[test]
    fn knows_secret_fields() {
        for f in ["Card number", "CVC", "Security code", "Expiry date (MM / YY)", "One-time code", "PIN", "Password"] {
            assert!(secret_field(f, false), "{f}");
        }
        assert!(secret_field("", true));
        assert!(!secret_field("Search", false) && !secret_field("Message", false) && !secret_field("Email address", false));
        assert!(password_manager("bitwarden", "") && password_manager("x", "1Password") && !password_manager("chrome", "Google Chrome"));
    }

    #[test]
    fn blanks_boxes_in_screen_pixels() {
        let mut img = RgbaImage::from_pixel(100, 50, image::Rgba([255, 255, 255, 255]));
        // The picture starts at (1000, 500) on screen; the field is at (1010..1020, 510..515).
        blank(&mut img, (1000, 500), &[[1010, 510, 1020, 515], [0, 0, 5, 5]]);
        assert_eq!(img.get_pixel(15, 12).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(30, 30).0, [255, 255, 255, 255]);
        assert_eq!(img.get_pixel(0, 0).0, [255, 255, 255, 255], "a box off the picture changes nothing");
    }

    /// Every route that captures the screen goes through this step, or is listed here with why
    /// nothing it captures is kept or leaves the computer. Every route that writes or sends text
    /// Panoram saw goes through [`text`]. A new route fails this until it does.
    #[test]
    fn every_capture_redacts() {
        let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let mut files = vec![];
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
        walk(std::path::Path::new(src), &mut files);
        // Calls that take a picture of the screen.
        let captures = ["capture_image(", "capture_region(", "VideoRecorder", "CGWindowListCreateImage(", "BitBlt(", "screen::capture_full(", "screen::region(", "Grabber::"];
        // Routes that redact (they must call this module), and routes whose pictures never leave
        // this computer and are never written, with why.
        let redacts = ["screen.rs", "player.rs", "tester/record.rs"];
        let local_only: &[(&str, &str)] = &[
            ("recorder.rs", "the Training Program's and learned models' grabber: tester.rs censors every picture before it's written; skill.rs only feeds it to the model on this computer"),
            ("skill.rs", "a learned model looks at the screen on this computer; nothing is kept or sent"),
            ("game.rs", "projord-game looks at the game on this computer; nothing is kept or sent"),
            ("eyes.rs", "a 64-pixel thumbnail compared with the last one to notice change; never kept or sent"),
            ("screen_guard/read.rs", "text read around a press on this computer for the check; never kept or sent"),
            ("overlay/windows.rs", "the bar's own see-through background; shown on screen only"),
            ("overlay/other.rs", "the bar's own see-through background and its self-check; shown on screen only"),
            ("bar_window/macos.rs", "the bar's own see-through background; shown on screen only"),
            ("selftest.rs", "the self-test compares a corner of the screen; nothing kept or sent"),
            ("main.rs", "`--frame-bench`, run by hand, times captures; nothing kept or sent"),
            ("tester/keyframes.rs", "its tests only"),
        ];
        for (file, text) in &files {
            let code = text.split("\n#[cfg(test)]\nmod tests").next().unwrap_or(text);
            if file == "redact.rs" || !captures.iter().any(|c| code.contains(c)) {
                continue;
            }
            if redacts.contains(&file.as_str()) {
                assert!(code.contains("crate::redact::"), "{file} captures the screen and must pass the picture through crate::redact");
            } else {
                assert!(local_only.iter().any(|(f, _)| f == file), "{file} captures the screen without going through crate::redact (src/redact.rs)");
            }
        }
        // Text routes: the log (which telemetry.rs uploads as written), lessons and Training
        // Program titles.
        for file in ["logs.rs", "lessons.rs", "tester/censor.rs"] {
            let text = &files.iter().find(|(f, _)| f == file).unwrap_or_else(|| panic!("{file} moved: update this list")).1;
            assert!(text.contains("crate::redact::"), "{file} writes or sends text and must pass it through crate::redact");
        }
    }

    /// What the step costs on this computer, on whatever window is in front: `cargo test --profile
    /// quick redact::tests::cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn cost() {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let _ = crate::screen::capture_full();
            println!("a screen capture: {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let boxes = secret_boxes();
            let a = t.elapsed();
            let t = std::time::Instant::now();
            let _ = crate::tester::front_secret_fields();
            println!("a whole window's fields: {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let text = crate::screen_guard::read::read_window();
            let b = t.elapsed();
            let t = std::time::Instant::now();
            let ok = crate::screen_guard::fast_keys_ok();
            println!("secret boxes: {} in {a:?}; the window's text read: {} characters in {b:?}; the middle read for the player's keys ({ok}) in {:?}", boxes.len(), text.map_or(0, |t| t.len()), t.elapsed());
        }
    }
}
