//! Reading maths off the screen exactly, for the `read_maths` tool: the main model names the box
//! the maths is in, and gets back its LaTeX to pass to `calculate` (exact/algebra).
//!
//! Text the page itself gives comes first: where the control under the box carries the maths
//! as text (a web page's maths with its LaTeX source, as Wikipedia's has), that's used as it is,
//! exactly and at no cost. Otherwise a maths-reading model turns the picture into LaTeX: 22
//! million weights for the picture and 8 million for writing, on the processor (net.rs). It
//! runs on this computer only; the picture goes nowhere. It's fetched from Projord's download
//! server the first time it's needed (60 MB), not with the app. Newer versions come on the one
//! update path (updates.rs `MATHS_READER`) once it's here, and go into use at its next use.

mod net;

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

/// The tool's name. Its description is the open model's (descriptions.rs), [`UNWRITTEN`] until then.
pub const TOOL: &str = "read_maths";

/// Until the open model's description is approved (projord-ai `python -m describe read_maths`,
/// kept in descriptions/), the tool goes with this mark.
pub const UNWRITTEN: &str = "(description not written yet)";

/// The reader's folder under Panoram's models folder.
pub const DIR: &str = "maths-reader";
pub const WEIGHTS: &str = "maths-reader.safetensors";
pub const TOKENIZER: &str = "tokenizer.json";
pub const LICENCE: &str = "LICENSE";
/// Projord's download server.
pub const REPO: &str = "https://builds.projord.com/models/maths-reader-1";
pub const SOURCES: [&str; 1] = [REPO];
const WEIGHTS_SHA256: &str = "790952760bad0bd620fdeb3b7f96780316f2bac27da5ef4dfb6871b226b6d6d3";
const TOKENIZER_SHA256: &str = "4ffbeb2143e6a38324bb6111b7a8109530d38a076a8439aa5777535f0a32758a";
const LICENCE_SHA256: &str = "23ec1ac29cfa91b667b9c83ad73527d4e2706013e73816d03cd996398e4d5506";

/// The tool's inputs: the box, in screenshot coordinates.
pub fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "region": { "type": "array", "items": { "type": "integer" }, "minItems": 4, "maxItems": 4 }
        },
        "required": ["region"]
    })
}

pub fn dir() -> PathBuf {
    crate::config::models_dir().join(DIR)
}

pub fn files(dir: &Path) -> Vec<crate::fetch::File> {
    vec![
        crate::fetch::File::new(WEIGHTS, dir.join(WEIGHTS), WEIGHTS_SHA256),
        crate::fetch::File::new(TOKENIZER, dir.join(TOKENIZER), TOKENIZER_SHA256),
        crate::fetch::File::new(LICENCE, dir.join(LICENCE), LICENCE_SHA256),
    ]
}

pub struct Reader {
    net: net::Net,
    tok: tokenizers::Tokenizer,
}

impl Reader {
    pub fn load(dir: &Path) -> Result<Reader> {
        Reader::load_files(&dir.join(WEIGHTS), &dir.join(TOKENIZER))
    }

    fn load_files(weights: &Path, tokenizer: &Path) -> Result<Reader> {
        let bytes = std::fs::read(weights).map_err(|e| anyhow!("couldn't read the maths reader: {e}"))?;
        let tok = tokenizers::Tokenizer::from_file(tokenizer).map_err(|e| anyhow!("couldn't read the maths reader's tokens: {e}"))?;
        Ok(Reader { net: net::Net::load(&bytes)?, tok })
    }

    /// The LaTeX of the maths in `img`.
    pub fn read(&self, img: &image::RgbaImage) -> Result<String> {
        let enc = self.net.encode(&net::pixels(img)?)?;
        let ids = self.net.decode(&enc)?;
        let text = self.tok.decode(&ids, true).map_err(|e| anyhow!("{e}"))?;
        Ok(text.trim().to_string())
    }
}

/// The reader, kept after its first use while Panoram runs (120 MB in memory).
static READER: Mutex<Option<Reader>> = Mutex::new(None);

/// Runs `f` with the reader, loading it first. Holding the lock, nothing else reads with it, so
/// this is its safe point: a newer version that arrived goes into use here.
fn with_reader<T>(f: impl FnOnce(&Reader) -> Result<T>) -> Result<T> {
    let mut slot = READER.lock().map_err(|_| anyhow!("the maths reader is busy"))?;
    if crate::updates::take(&crate::updates::MATHS_READER) {
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some(load_newest()?);
    }
    f(slot.as_ref().ok_or_else(|| anyhow!("the maths reader didn't load"))?)
}

/// The reader in use: an updated version's files where it has them, the fetched version's for the
/// rest. An updated version that doesn't load goes back to the fetched one.
fn load_newest() -> Result<Reader> {
    let update = |name: &str| crate::updates::file(&crate::updates::MATHS_READER, name);
    let (w, t) = (update(WEIGHTS), update(TOKENIZER));
    if let (Some(w), Some(t)) = (&w, &t) {
        match Reader::load_files(w, t) {
            Ok(r) => return Ok(r),
            Err(e) => crate::updates::refuse(&crate::updates::MATHS_READER, &e),
        }
    }
    let d = dir();
    crate::fetch::get("Pano's maths reader", &SOURCES, &files(&d), &std::sync::atomic::AtomicBool::new(false), &|_| {})?;
    if w.is_some() || t.is_some() {
        let w = update(WEIGHTS).unwrap_or_else(|| d.join(WEIGHTS));
        let t = update(TOKENIZER).unwrap_or_else(|| d.join(TOKENIZER));
        match Reader::load_files(&w, &t) {
            Ok(r) => return Ok(r),
            Err(e) => crate::updates::refuse(&crate::updates::MATHS_READER, &e),
        }
    }
    Reader::load(&d)
}

/// LaTeX given as the page's own text: Wikipedia's maths carries `{\displaystyle ...}`.
pub fn latex_in_text(name: &str) -> Option<String> {
    let t = name.trim();
    if let Some(i) = t.find("{\\displaystyle") {
        let inner = &t[i + "{\\displaystyle".len()..];
        // To the brace that closes the one opened before \displaystyle.
        let mut depth = 1;
        for (k, c) in inner.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(inner[..k].trim().to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let commands = ["\\frac", "\\int", "\\sum", "\\sqrt", "\\lim", "^{", "_{"];
    (t.contains('\\') && commands.iter().any(|c| t.contains(c)) && t.len() < 2000).then(|| t.to_string())
}

/// Carries out a call: `region` is [left, top, right, bottom] in the screenshot's coordinates.
pub fn run(input: &Value, shot: &crate::screen::Shot) -> Result<String, String> {
    let r: Vec<i64> = input.get("region").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
    if r.len() != 4 {
        return Err("Give the box the maths is in as region: [left, top, right, bottom].".into());
    }
    let to_phys = |v: i64| ((v as f64) / shot.scale).round().max(0.0) as u32;
    let (fw, fh) = (shot.full.width(), shot.full.height());
    let x0 = to_phys(r[0].min(r[2])).min(fw.saturating_sub(1));
    let y0 = to_phys(r[1].min(r[3])).min(fh.saturating_sub(1));
    let x1 = to_phys(r[0].max(r[2])).clamp(x0 + 1, fw);
    let y1 = to_phys(r[1].max(r[3])).clamp(y0 + 1, fh);
    // The page's own text first.
    let ipp = crate::screen::input_per_pixel();
    let centre = ((((x0 + x1) / 2) as f64 * ipp) as i32, (((y0 + y1) / 2) as f64 * ipp) as i32);
    if let Some(el) = crate::screen_guard::read::element_at(centre) {
        if let Some(tex) = latex_in_text(&el.name) {
            return Ok(format!("LaTeX (the page's own text): {tex}"));
        }
    }
    let crop = image::imageops::crop_imm(&shot.full, x0, y0, x1 - x0, y1 - y0).to_image();
    let t0 = Instant::now();
    let tex = with_reader(|rd| rd.read(&crop)).map_err(|e| format!("Couldn't read the maths: {e:#}"))?;
    crate::logs::append("maths", &format!("maths reader: {} ms, {} characters", t0.elapsed().as_millis(), tex.len()));
    if tex.is_empty() {
        return Err("No maths was found in that box.".into());
    }
    Ok(format!("LaTeX (read from the picture; check it against the screen): {tex}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_text_latex_is_used_as_it_is() {
        assert_eq!(latex_in_text("{\\displaystyle ax^{2}+bx+c=0}").as_deref(), Some("ax^{2}+bx+c=0"));
        assert_eq!(latex_in_text("Submit"), None);
        assert_eq!(latex_in_text("\\int_0^1 x^2 dx").as_deref(), Some("\\int_0^1 x^2 dx"));
    }

    /// A screenshot of an equation is read and solved: the reader on rendered maths
    /// (tests/maths), then `calculate` on what it read. Needs the reader in the models folder
    /// (it's fetched on first use); skipped where it isn't there.
    #[test]
    fn a_screenshot_of_an_equation_is_read_and_solved() {
        let d = dir();
        if !d.join(WEIGHTS).exists() {
            eprintln!("maths reader not in {}; skipped", d.display());
            return;
        }
        let rd = Reader::load(&d).unwrap();
        let cases = [
            ("tests/maths/quadratic.png", "x = 2; x = 3"),
            ("tests/maths/integral.png", "1/3"),
            ("tests/maths/limit.png", "1"),
            ("tests/maths/complex.png", "5 + 5*i"),
        ];
        for (file, want) in cases {
            let img = image::open(file).unwrap().to_rgba8();
            let t0 = Instant::now();
            let tex = rd.read(&img).unwrap();
            let ms = t0.elapsed().as_millis();
            let out = crate::exact::algebra::tool::run(&serde_json::json!({ "expression": tex })).unwrap();
            eprintln!("{file}: {ms} ms, {tex} -> {}", out.replace('\n', " | "));
            assert!(out.contains(want), "{file}: read {tex}, got {out}");
        }
    }
}
