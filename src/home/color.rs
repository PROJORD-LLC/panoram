//! Colours as people say them, and in the forms devices take.

/// "red", "warm white", "#ff8800" or "ff8800" as red, green and blue.
pub fn parse(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().to_lowercase();
    let hex = s.trim_start_matches('#');
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let v = u32::from_str_radix(hex, 16).ok()?;
        return Some([(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    const NAMES: &[(&str, [u8; 3])] = &[
        ("red", [255, 0, 0]),
        ("orange", [255, 120, 0]),
        ("amber", [255, 170, 0]),
        ("yellow", [255, 220, 0]),
        ("lime", [160, 255, 0]),
        ("green", [0, 255, 0]),
        ("teal", [0, 200, 160]),
        ("cyan", [0, 255, 255]),
        ("turquoise", [64, 224, 208]),
        ("blue", [0, 0, 255]),
        ("sky blue", [90, 180, 255]),
        ("light blue", [130, 190, 255]),
        ("navy", [0, 0, 128]),
        ("indigo", [75, 0, 130]),
        ("purple", [140, 0, 255]),
        ("violet", [170, 80, 255]),
        ("lavender", [190, 160, 255]),
        ("magenta", [255, 0, 255]),
        ("pink", [255, 105, 180]),
        ("hot pink", [255, 20, 147]),
        ("white", [255, 255, 255]),
        ("warm white", [255, 197, 143]),
        ("cool white", [220, 235, 255]),
        ("gold", [255, 190, 40]),
    ];
    NAMES.iter().find(|(n, _)| *n == s).map(|(_, c)| *c)
}

/// Hue (0 to 360), saturation and value (0 to 1).
pub fn hsv(c: [u8; 3]) -> (f64, f64, f64) {
    let [r, g, b] = c.map(|x| x as f64 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max }, max)
}

/// CIE xy, as Philips Hue takes a colour (sRGB with its gamma removed, then Wide RGB D65).
pub fn xy(c: [u8; 3]) -> (f64, f64) {
    let lin = |v: u8| {
        let v = v as f64 / 255.0;
        if v > 0.04045 { ((v + 0.055) / 1.055).powf(2.4) } else { v / 12.92 }
    };
    let (r, g, b) = (lin(c[0]), lin(c[1]), lin(c[2]));
    let x = r * 0.664511 + g * 0.154324 + b * 0.162028;
    let y = r * 0.283881 + g * 0.668433 + b * 0.047685;
    let z = r * 0.000088 + g * 0.072310 + b * 0.986039;
    let sum = x + y + z;
    if sum == 0.0 { (0.3127, 0.3290) } else { (x / sum, y / sum) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_hex() {
        assert_eq!(parse("Red"), Some([255, 0, 0]));
        assert_eq!(parse("#00ff80"), Some([0, 255, 128]));
        assert_eq!(parse("00FF80"), Some([0, 255, 128]));
        assert_eq!(parse("warm white"), Some([255, 197, 143]));
        assert_eq!(parse("plaid"), None);
    }

    #[test]
    fn conversions() {
        let (h, s, v) = hsv([0, 0, 255]);
        assert!((h - 240.0).abs() < 0.01 && (s - 1.0).abs() < 1e-9 && (v - 1.0).abs() < 1e-9);
        assert_eq!(hsv([255, 255, 255]).1, 0.0);
        let (x, y) = xy([255, 0, 0]);
        assert!((x - 0.70).abs() < 0.01 && (y - 0.30).abs() < 0.01, "red is near Hue's red corner: {x} {y}");
    }
}
