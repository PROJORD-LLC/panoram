//! Source icons (plan part P): when a message comes from a source (a website Pano searched, or a
//! connection such as a music or payment service), a small icon of it starts the text, one
//! line tall (bar_style::ICON) against the orb's 32. Up to three overlap, the first on top. The orb is never replaced, and
//! ordinary replies have none.
//!
//! - **Websites**: the icon is fetched through Projord (`accounts.projord.com/api/icon`), which
//!   gets it from the site, so the site never learns what was looked up or by whom. Only the
//!   site's name is sent (such as `reuters.com`), with no sign-in, question or answer. Each icon is
//!   fetched once and kept on this computer (`icons` in Panoram's folder); a site with no icon is
//!   remembered for 30 days so it isn't asked for again.
//! - **Connections bring their own icon**: [`register`] keeps the picture a connection supplies,
//!   under its key from [`connection_key`]. Its brand rules are checked before it ships.
//! - Until a site's icon is here (or if it has none), a grey square with the site's first letter
//!   stands in, the same size, so the text never moves when the icon arrives.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Projord's icon service: `?site=reuters.com` gives that site's icon as a PNG (404: none).
const URL: &str = "https://accounts.projord.com/api/icon";
const MAX_BYTES: u64 = 256 * 1024;
/// A site with no icon is asked for again after this long.
const MISS_FOR: Duration = Duration::from_secs(30 * 24 * 3600);
/// At most this many icons start a message.
pub const MOST: usize = 3;

/// Size, overlap and gap before the text: the bubble's style set (bar_style.rs).
use crate::bar_style::{look, HALF as GAP, ICON, ICON_STEP as STEP, LIGHT};

static LOADED: Mutex<Option<HashMap<String, Option<Arc<image::RgbaImage>>>>> = Mutex::new(None);
static FETCHING: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Moves on each icon that arrives, so the bar knows to redraw.
static VERSION: AtomicU64 = AtomicU64::new(0);

/// A website's key: its host name without "www.", lower case, such as `reuters.com`. From an
/// address or a bare host. None for anything that isn't a plain public host name.
pub fn site_key(url_or_host: &str) -> Option<String> {
    let rest = url_or_host.trim().split("://").nth(1).unwrap_or(url_or_host.trim());
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?.to_lowercase();
    let host = host.trim_end_matches('.').trim_start_matches("www.");
    let ok = host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-'))
        && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        && !host.split('.').all(|l| l.chars().all(|c| c.is_ascii_digit()))
        && host != "localhost"
        && !host.ends_with(".local")
        && !host.contains("googleapis");
    ok.then(|| host.to_string())
}

/// A connection's key, such as `conn-spotify`.
pub fn connection_key(id: &str) -> String {
    let id: String = id.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    format!("conn-{id}")
}

fn dir() -> PathBuf {
    crate::config::app_dir().join("icons")
}

/// Keeps a connection's own icon (PNG or JPEG bytes). It shows from the next message on.
pub fn register(key: &str, bytes: &[u8]) -> anyhow::Result<()> {
    let img = decode(bytes).ok_or_else(|| anyhow::anyhow!("not a picture"))?;
    std::fs::create_dir_all(dir())?;
    img.save(dir().join(format!("{key}.png")))?;
    keep(key, Some(Arc::new(img)));
    Ok(())
}

/// A source's icon if it's here. A website's that isn't is fetched in the background (once);
/// [`version`] moves when it arrives.
pub fn get(key: &str) -> Option<Arc<image::RgbaImage>> {
    if let Some(found) = LOADED.lock().ok().and_then(|l| l.as_ref().and_then(|m| m.get(key).cloned())) {
        return found;
    }
    let path = dir().join(format!("{key}.png"));
    if let Some(img) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
        let img = Arc::new(img);
        keep(key, Some(img.clone()));
        return Some(img);
    }
    let miss = dir().join(format!("{key}.none"));
    let recent_miss = std::fs::metadata(&miss).and_then(|m| m.modified()).ok().and_then(|m| m.elapsed().ok()).is_some_and(|e| e < MISS_FOR);
    if recent_miss || key.starts_with("conn-") {
        keep(key, None);
        return None;
    }
    if cfg!(test) {
        // Tests never ask Projord.
        keep(key, None);
        return None;
    }
    fetch(key);
    None
}

/// Puts an icon in memory only (tests and screenshots).
#[cfg(test)]
pub(crate) fn put_for_test(key: &str, img: image::RgbaImage) {
    keep(key, Some(Arc::new(img)));
}

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

fn keep(key: &str, img: Option<Arc<image::RgbaImage>>) {
    if let Ok(mut l) = LOADED.lock() {
        l.get_or_insert_with(HashMap::new).insert(key.to_string(), img);
    }
    VERSION.fetch_add(1, Ordering::Relaxed);
    crate::overlay::wake();
}

/// A picture from PNG or JPEG bytes, if it is one and isn't huge.
fn decode(bytes: &[u8]) -> Option<image::RgbaImage> {
    let img = image::load_from_memory(bytes).ok()?;
    (img.width() <= 1024 && img.height() <= 1024 && img.width() > 0).then(|| img.to_rgba8())
}

/// Asks Projord for a site's icon, once per run. A site with none is remembered.
fn fetch(key: &str) {
    {
        let Ok(mut f) = FETCHING.lock() else { return };
        if !f.get_or_insert_with(HashSet::new).insert(key.to_string()) {
            return;
        }
    }
    let key = key.to_string();
    let _ = std::thread::Builder::new().name("icon".into()).spawn(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            .build()
            .into();
        if crate::gate::check(URL).is_err() {
            return;
        }
        let Ok(mut resp) = agent.get(URL).query("site", &key).call() else { return };
        let _ = std::fs::create_dir_all(dir());
        match resp.status().as_u16() {
            200 => {
                let Ok(bytes) = resp.body_mut().with_config().limit(MAX_BYTES).read_to_vec() else { return };
                match decode(&bytes) {
                    Some(img) => {
                        let _ = img.save(dir().join(format!("{key}.png")));
                        keep(&key, Some(Arc::new(img)));
                    }
                    None => {
                        let _ = std::fs::write(dir().join(format!("{key}.none")), b"");
                    }
                }
            }
            404 => {
                let _ = std::fs::write(dir().join(format!("{key}.none")), b"");
            }
            // Anything else (Projord busy, down): tried again next time Panoram starts.
            _ => {}
        }
    });
}

// --- Drawing -------------------------------------------------------------------------------------


/// One icon drawn at its size: straight colour and alpha per pixel, rim included.
struct Tile {
    n: usize,
    px: Vec<[f32; 4]>,
}

/// The icons starting a message: built once per message (and again when one arrives), grown in
/// with the words on the bar's spring.
pub(crate) struct Row {
    keys: Vec<String>,
    tiles: Vec<Tile>,
    built: Option<(u64, u32)>,
    pub k: crate::orb::Spring,
}

impl Default for Row {
    fn default() -> Self {
        Row { keys: Vec::new(), tiles: Vec::new(), built: None, k: crate::orb::Spring::at(0.0) }
    }
}

impl Row {
    /// A new message's sources (none for an ordinary reply).
    pub fn set(&mut self, keys: &[String]) {
        let keys: Vec<String> = keys.iter().take(MOST).cloned().collect();
        if keys != self.keys {
            self.keys = keys;
            self.tiles.clear();
            self.built = None;
            self.k = crate::orb::Spring::at(0.0);
        }
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// The room the icons take before the text, at full size.
    pub fn width(&self, dpi: f32) -> f32 {
        match self.keys.len() {
            0 => 0.0,
            n => (ICON + (n - 1) as f32 * STEP + GAP) * dpi,
        }
    }

    pub fn step(&mut self, dt: f32, reduce: bool, dpi: f32) {
        if self.keys.is_empty() {
            return;
        }
        self.k.step(1.0, dt, reduce);
        let v = version();
        let px = (ICON * dpi).round() as u32;
        if self.built != Some((v, px)) {
            self.built = Some((v, px));
            self.tiles = self.keys.iter().map(|k| tile(k, px as usize, dpi)).collect();
        }
    }

    pub fn animating(&self) -> bool {
        !self.keys.is_empty() && self.k.moving(1.0, 0.002)
    }

    /// Paints the icons at (`bx`, `by`): the first's left edge at `x0`, centred on `cy`, at
    /// `alpha`.
    #[inline]
    pub fn paint(&self, bx: f32, by: f32, x0: f32, cy: f32, dpi: f32, alpha: f32, c: &mut [f32; 3], a: &mut f32) {
        let Some(first) = self.tiles.first() else { return };
        let k = self.k.p.max(0.0);
        if k < 0.02 || alpha <= 0.0 {
            return;
        }
        let half = first.n as f32 / 2.0 * k;
        let step = STEP * dpi * k.min(1.0);
        let left = x0 + ICON * dpi / 2.0;
        if (by - cy).abs() >= half || bx < left - half || bx >= left + (self.tiles.len() - 1) as f32 * step + half {
            return;
        }
        // The last first, so the first source is on top.
        for (i, t) in self.tiles.iter().enumerate().rev() {
            let ix = x0 + ICON * dpi / 2.0 + i as f32 * step;
            let (u, v) = ((bx - ix) / k + t.n as f32 / 2.0, (by - cy) / k + t.n as f32 / 2.0);
            if u < 0.0 || v < 0.0 || u >= t.n as f32 || v >= t.n as f32 {
                continue;
            }
            let p = t.px[v as usize * t.n + u as usize];
            if p[3] > 0.0 {
                crate::overlay::over(c, a, [p[0], p[1], p[2]], p[3] * alpha);
            }
        }
    }
}

/// Tasks side by side (plan AA): each task's status line starts with its own icon, the size of
/// an icon in the words (bar_style::GLYPH) at the lines' scale, so every line lines up after the
/// icons. A line with no icon (Panoram's own status under them) keeps the room empty.
#[derive(Default)]
pub(crate) struct Column {
    keys: Vec<String>,
    tiles: Vec<Option<Tile>>,
    built: Option<(u64, u32)>,
    /// The lines' scale (overlay::bar `lane_scale`).
    fit: f32,
}

impl Column {
    /// The lines' icons (empty key: none) at the lines' scale `fit`.
    pub fn set(&mut self, keys: &[String], fit: f32) {
        if keys != self.keys.as_slice() || fit != self.fit {
            self.keys = keys.to_vec();
            self.fit = fit;
            self.tiles.clear();
            self.built = None;
        }
    }

    /// Whether any line has an icon.
    pub fn on(&self) -> bool {
        self.keys.iter().any(|k| !k.is_empty())
    }

    /// The room the icons take before the words: the icon and a half-gap, at the lines' scale.
    pub fn width(&self, dpi: f32) -> f32 {
        if self.on() { (crate::bar_style::GLYPH + GAP) * self.fit * dpi } else { 0.0 }
    }

    pub fn step(&mut self, dpi: f32) {
        if !self.on() {
            return;
        }
        let v = version();
        let px = (crate::bar_style::GLYPH * self.fit * dpi).round().max(1.0) as u32;
        if self.built != Some((v, px)) {
            self.built = Some((v, px));
            self.tiles = self.keys.iter().map(|k| (!k.is_empty()).then(|| tile(k, px as usize, dpi))).collect();
        }
    }

    /// Paints line `i`'s icon (lines `line_h` apart from `top`, the icons' left edge at `x0`) at
    /// (`bx`, `by`), at `alpha`.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, bx: f32, by: f32, x0: f32, top: f32, line_h: f32, alpha: f32, c: &mut [f32; 3], a: &mut f32) {
        if alpha <= 0.0 || by < top || line_h <= 0.0 {
            return;
        }
        let i = ((by - top) / line_h) as usize;
        let Some(Some(t)) = self.tiles.get(i) else { return };
        let (cx, cy) = (x0 + t.n as f32 / 2.0, top + (i as f32 + 0.5) * line_h);
        let (u, v) = (bx - cx + t.n as f32 / 2.0, by - cy + t.n as f32 / 2.0);
        if u < 0.0 || v < 0.0 || u >= t.n as f32 || v >= t.n as f32 {
            return;
        }
        let p = t.px[v as usize * t.n + u as usize];
        if p[3] > 0.0 {
            crate::overlay::over(c, a, [p[0], p[1], p[2]], p[3] * alpha);
        }
    }
}

/// An icon at `size` pixels in a rounded square, with a rim in the bar's colour: the picture
/// over white (many site icons expect a light page), or the grey stand-in with the first letter.
fn tile(key: &str, size: usize, dpi: f32) -> Tile {
    let rim = (1.5 * dpi).max(1.0);
    let n = size + 2 * rim.ceil() as usize;
    let c = n as f32 / 2.0;
    let r_in = crate::bar_style::corner_for(size as f32);
    let pic = get(key).map(|img| image::imageops::resize(img.as_ref(), size as u32, size as u32, image::imageops::FilterType::Lanczos3));
    let letter = if pic.is_none() { letter_mask(key, size) } else { Vec::new() };
    let sdf = |x: f32, y: f32, half: f32, r: f32| {
        let qx = (x - c).abs() - (half - r);
        let qy = (y - c).abs() - (half - r);
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
    };
    let off = (n - size) / 2;
    let mut px = vec![[0f32; 4]; n * n];
    for j in 0..n {
        for i in 0..n {
            let (x, y) = (i as f32 + 0.5, j as f32 + 0.5);
            let outer = (0.5 - sdf(x, y, size as f32 / 2.0 + rim, r_in + rim)).clamp(0.0, 1.0);
            if outer <= 0.0 {
                continue;
            }
            let inner = (0.5 - sdf(x, y, size as f32 / 2.0, r_in)).clamp(0.0, 1.0);
            // The ring round each icon is the bubble's own colour, so overlapping icons read as
            // separate; a stand-in is Projord's dark icon tile with the letter in the text colour.
            let (rim, grey) = (look().fill, look().tile);
            let mut col = rim;
            let mut al = outer;
            if inner > 0.0 {
                let (pi, pj) = (i.wrapping_sub(off), j.wrapping_sub(off));
                let inside = pi < size && pj < size;
                let fill = match (&pic, inside) {
                    (Some(img), true) => {
                        let p = img.get_pixel(pi as u32, pj as u32).0;
                        let pa = p[3] as f32 / 255.0;
                        crate::ease::mix(LIGHT, [p[0] as f32, p[1] as f32, p[2] as f32], pa)
                    }
                    (None, true) => crate::ease::mix(grey, look().text, letter[pj * size + pi]),
                    _ => if pic.is_some() { LIGHT } else { grey },
                };
                col = crate::ease::mix(rim, fill, inner);
                al = outer.max(inner);
            }
            px[j * n + i] = [col[0], col[1], col[2], al];
        }
    }
    Tile { n, px }
}

/// The key's first letter, white on the stand-in, as coverage (0 to 1) per pixel.
fn letter_mask(key: &str, size: usize) -> Vec<f32> {
    use ab_glyph::{Font, ScaleFont};
    let mut m = vec![0f32; size * size];
    let ch = key.trim_start_matches("conn-").chars().next().unwrap_or('?').to_ascii_uppercase();
    let Some(font) = crate::overlay::font() else { return m };
    let px = size as f32 * 0.55;
    let scaled = font.as_scaled(px);
    let glyph = scaled.scaled_glyph(ch);
    let Some(outline) = font.outline_glyph(glyph) else { return m };
    let b = outline.px_bounds();
    let (ox, oy) = ((size as f32 - b.width()) / 2.0, (size as f32 - b.height()) / 2.0);
    outline.draw(|x, y, cov| {
        let (xi, yi) = ((x as f32 + ox) as usize, (y as f32 + oy) as usize);
        if xi < size && yi < size {
            m[yi * size + xi] = cov.min(1.0);
        }
    });
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each task line's icon is drawn at its own row, left of the words; a line with no icon
    /// keeps the room empty, and no icons take no room.
    #[test]
    fn task_line_icons_stand_at_their_rows() {
        let mut col = Column::default();
        col.set(&[], 1.0);
        assert_eq!(col.width(1.0), 0.0);
        col.set(&["conn-gmail".into(), String::new(), "conn-3".into()], 1.0);
        col.step(1.0);
        assert!(col.width(1.0) > crate::bar_style::GLYPH);
        let line = crate::bar_style::LINE;
        let half = crate::bar_style::GLYPH / 2.0;
        let at = |row: usize| {
            let (mut c, mut a) = ([0.0; 3], 0.0);
            col.paint(half + 0.5, (row as f32 + 0.5) * line, 0.0, 0.0, line, 1.0, &mut c, &mut a);
            a
        };
        assert!(at(0) > 0.0 && at(2) > 0.0, "the first and third lines have icons");
        assert_eq!(at(1), 0.0, "Panoram's own line has none");
        assert_eq!(at(3), 0.0, "nothing past the last line");
    }

    #[test]
    fn site_keys() {
        assert_eq!(site_key("https://www.reuters.com/world/x?y=1").as_deref(), Some("reuters.com"));
        assert_eq!(site_key("bbc.co.uk").as_deref(), Some("bbc.co.uk"));
        assert_eq!(site_key("HTTPS://En.Wikipedia.org:443/wiki/X").as_deref(), Some("en.wikipedia.org"));
        assert_eq!(site_key("http://localhost:8080/"), None);
        assert_eq!(site_key("http://192.168.1.4/"), None);
        assert_eq!(site_key("not a host"), None);
        assert_eq!(site_key("https://evil.com/../../x"), Some("evil.com".into()));
        assert_eq!(connection_key("Spotify"), "conn-spotify");
        assert_eq!(connection_key("../x"), "conn-x");
    }

    /// A stand-in is the right size, round-cornered, with a letter in it.
    #[test]
    fn stand_in_tile() {
        let t = tile("conn-zzz-test", 42, 1.5);
        assert_eq!(t.n, 48, "42 px and a 3 px rim each side");
        assert_eq!(t.px[0][3], 0.0, "corners are round");
        let mid = t.px[24 * 48 + 24];
        assert!(mid[3] > 0.99);
        let white = t.px.iter().filter(|p| p[0] > 240.0 && p[3] > 0.9).count();
        assert!(white > 20, "a letter shows: {white}");
    }
}
