//! Inter SemiBold (SIL Open Font License, see assets/fonts/Inter-LICENSE.txt), the bubble's text:
//! embedded so Panoram looks the same on every computer, compressed by build.rs and unpacked here
//! the first time it's needed.

pub fn inter_semibold() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        use std::io::Read;
        let mut out = vec![];
        // The bytes were compressed by build.rs from the same file, so this can't fail.
        flate2::read::ZlibDecoder::new(&include_bytes!(concat!(env!("OUT_DIR"), "/Inter-SemiBold.ttf.z"))[..])
            .read_to_end(&mut out)
            .expect("unpacking the embedded font");
        out
    })
}

/// Backup fonts for the scripts Inter doesn't have: Pano replies in Hindi, Japanese and Mandarin
/// (about.rs), and Inter draws only Latin, Greek and Cyrillic, so those letters came out as empty
/// boxes (owner, Dec 27, 2026). Each is a font the computer already has, read the first time
/// its script is shown, so Panoram's download stays the same size.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Script {
    Devanagari,
    Japanese,
    Chinese,
    /// Maths signs Inter lacks (∈ ∀ ℝ ⊂ ⟨ ⌊): drawn from a small part of Noto Sans Math that
    /// Panoram carries, so they look the same everywhere.
    Maths,
}

/// Noto Sans Math's maths signs (SIL Open Font License, see assets/fonts/NotoSansMath-LICENSE.txt),
/// unpacked the first time one is drawn.
fn noto_maths() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| {
        use std::io::Read;
        let mut out = vec![];
        // The bytes were compressed by build.rs from the same file, so this can't fail.
        flate2::read::ZlibDecoder::new(&include_bytes!(concat!(env!("OUT_DIR"), "/NotoSansMath-maths.ttf.z"))[..])
            .read_to_end(&mut out)
            .expect("unpacking the embedded maths font");
        out
    })
}

/// One backup font: its outlines for drawing and its tables for shaping (Hindi's letters join
/// and reorder, which only a shaper does).
pub struct Fallback {
    pub glyphs: ab_glyph::FontRef<'static>,
    pub shaper: harfrust::Font,
}

impl Fallback {
    pub fn has(&self, c: char) -> bool {
        use ab_glyph::Font;
        self.glyphs.glyph_id(c).0 != 0
    }
}

/// The backup font for `script`, or None when the computer has none of its candidates.
pub fn fallback(script: Script) -> Option<&'static Fallback> {
    use std::sync::OnceLock;
    static DEVA: OnceLock<Option<Fallback>> = OnceLock::new();
    static JA: OnceLock<Option<Fallback>> = OnceLock::new();
    static ZH: OnceLock<Option<Fallback>> = OnceLock::new();
    static MATHS: OnceLock<Option<Fallback>> = OnceLock::new();
    let cell = match script {
        Script::Devanagari => &DEVA,
        Script::Japanese => &JA,
        Script::Chinese => &ZH,
        Script::Maths => {
            return MATHS
                .get_or_init(|| {
                    let bytes = noto_maths();
                    Some(Fallback { glyphs: ab_glyph::FontRef::try_from_slice(bytes).ok()?, shaper: harfrust::Font::new(bytes, 0)? })
                })
                .as_ref()
        }
    };
    cell.get_or_init(|| {
        let found = candidates(script).into_iter().find_map(|path| {
            let bytes: &'static [u8] = Box::leak(std::fs::read(&path).ok()?.into_boxed_slice());
            let glyphs = ab_glyph::FontRef::try_from_slice_and_index(bytes, 0).ok()?;
            let shaper = harfrust::Font::new(bytes, 0)?;
            Some((path, Fallback { glyphs, shaper }))
        });
        match found {
            Some((path, f)) => {
                crate::logs::append("trace", &format!("{script:?} text drawn with {}", path.display()));
                Some(f)
            }
            None => {
                crate::logs::append("trace", &format!("no {script:?} font on this computer: its letters show as boxes"));
                None
            }
        }
    })
    .as_ref()
}

/// Where each platform keeps a font for `script`, best match for Inter SemiBold first.
fn candidates(script: Script) -> Vec<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
        let names: &[&str] = match script {
            Script::Devanagari => &["Nirmala.ttc", "Nirmala.ttf", "mangal.ttf"],
            Script::Japanese => &["YuGothM.ttc", "YuGothR.ttc", "meiryo.ttc", "msgothic.ttc"],
            Script::Chinese => &["msyh.ttc", "msyh.ttf", "simsun.ttc"],
            // Carried in Panoram (noto_maths).
            Script::Maths => &[],
        };
        names.iter().map(|n| dir.join(n)).filter(|p| p.is_file()).collect()
    }
    #[cfg(target_os = "macos")]
    {
        let names: &[&str] = match script {
            Script::Devanagari => &[
                "/System/Library/Fonts/Kohinoor.ttc",
                "/System/Library/Fonts/Supplemental/ITFDevanagari.ttc",
                "/System/Library/Fonts/Supplemental/DevanagariMT.ttc",
            ],
            Script::Japanese => &[
                "/System/Library/Fonts/ヒラギノ角ゴシック W5.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W6.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
            ],
            Script::Chinese => &[
                "/System/Library/Fonts/PingFang.ttc",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/System/Library/Fonts/STHeiti Light.ttc",
            ],
            Script::Maths => &[],
        };
        names.iter().map(std::path::PathBuf::from).filter(|p| p.is_file()).collect()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // Distributions keep fonts in different folders: the files are found by name.
        let names: &[&str] = match script {
            Script::Devanagari => &["notosansdevanagari-medium", "notosansdevanagari-regular", "notosansdevanagari", "lohit-devanagari", "gargi"],
            Script::Japanese => &["notosanscjk-medium", "notosanscjkjp-medium", "notosanscjk-regular", "notosanscjkjp", "notosanscjk", "ipagp", "vl-gothic", "droidsansfallback"],
            Script::Chinese => &["notosanscjk-medium", "notosanscjksc-medium", "notosanscjk-regular", "notosanscjksc", "notosanscjk", "wqy-microhei", "wqy-zenhei", "droidsansfallback"],
            Script::Maths => &[],
        };
        let files = linux_font_files();
        names
            .iter()
            .filter_map(|n| {
                files.iter().find(|p| p.file_name().and_then(|f| f.to_str()).is_some_and(|f| f.to_lowercase().starts_with(n))).cloned()
            })
            .collect()
    }
}

/// Every font file in the usual Linux font folders, listed once.
#[cfg(all(unix, not(target_os = "macos")))]
fn linux_font_files() -> &'static [std::path::PathBuf] {
    static FILES: std::sync::OnceLock<Vec<std::path::PathBuf>> = std::sync::OnceLock::new();
    FILES.get_or_init(|| {
        let mut dirs: Vec<std::path::PathBuf> = vec!["/usr/share/fonts".into(), "/usr/local/share/fonts".into()];
        if let Some(home) = crate::user_dirs::home_dir() {
            dirs.push(home.join(".local/share/fonts"));
            dirs.push(home.join(".fonts"));
        }
        let mut out = Vec::new();
        while let Some(d) = dirs.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().and_then(|x| x.to_str()).is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc")) {
                    out.push(p);
                }
            }
        }
        out.sort();
        out
    })
}

/// The script whose backup font draws `c`, when Inter can't: Hindi's letters, Japanese kana,
/// and Chinese characters (drawn by the Japanese font when the text has kana in it).
pub fn script_of(c: char, japanese: bool) -> Option<Script> {
    match c as u32 {
        0x2100..=0x214F | 0x2190..=0x22FF | 0x2308..=0x230B | 0x27E8..=0x27EB | 0x2A00..=0x2A0C | 0x25B3 => Some(Script::Maths),
        0x0900..=0x097F | 0xA8E0..=0xA8FF | 0x1CD0..=0x1CFF => Some(Script::Devanagari),
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF65..=0xFF9F => Some(Script::Japanese),
        0x2E80..=0x2FFF | 0x3000..=0x303F | 0x3100..=0x312F | 0x3190..=0x31EF | 0x3200..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF64 | 0xFFA0..=0xFFEF | 0x20000..=0x3FFFF => Some(if japanese { Script::Japanese } else { Script::Chinese }),
        _ => None,
    }
}

/// Whether `text` has Japanese kana, so its Chinese characters take the Japanese font's shapes.
pub fn has_kana(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF65..=0xFF9F))
}

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_font_unpacks() {
        assert!(ab_glyph::FontRef::try_from_slice(super::inter_semibold()).is_ok());
    }

    /// eframe is built without egui's fonts: the hidden window's frame draws nothing, so it needs
    /// none.
    #[test]
    fn hidden_window_frame_needs_no_egui_fonts() {
        let ctx = eframe::egui::Context::default();
        for _ in 0..2 {
            let out = ctx.run_ui(Default::default(), |_| {});
            let _ = ctx.tessellate(out.shapes, out.pixels_per_point);
        }
    }
}
