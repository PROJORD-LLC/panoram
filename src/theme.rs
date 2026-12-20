//! Panoram's look: soft, airy surfaces, a rounded white card, pill controls, and the brand blue
//! (#1268ff). Follows the Windows light/dark setting; dark mode uses a pale brand blue so the
//! main button doesn't glare.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

pub const BRAND: Color32 = Color32::from_rgb(0x12, 0x68, 0xff);
pub const BRAND_PALE: Color32 = Color32::from_rgb(0x9c, 0xbd, 0xff);

/// Colors the window code picks by hand (the rest come from egui's visuals, set below).
pub struct Palette {
    pub card: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub field: Color32,
    /// The main (Enable) button and its label.
    pub primary: Color32,
    pub on_primary: Color32,
    /// The secondary (Disable) button and its label.
    pub secondary: Color32,
    pub on_secondary: Color32,
    pub title: Color32,
    pub danger: Color32,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            card: Color32::from_rgb(0x1a, 0x1e, 0x27),
            text: Color32::from_rgb(0xe9, 0xed, 0xf4),
            muted: Color32::from_rgb(0x8b, 0x94, 0xa5),
            field: Color32::from_rgb(0x24, 0x29, 0x34),
            primary: BRAND_PALE,
            on_primary: Color32::from_rgb(0x08, 0x1d, 0x4a),
            secondary: Color32::from_rgb(0x2a, 0x30, 0x3c),
            on_secondary: Color32::from_rgb(0xe9, 0xed, 0xf4),
            title: BRAND_PALE,
            danger: Color32::from_rgb(0xff, 0x8a, 0x8a),
        }
    } else {
        Palette {
            card: Color32::WHITE,
            text: Color32::from_rgb(0x0b, 0x0d, 0x12),
            muted: Color32::from_rgb(0x3d, 0x44, 0x52),
            field: Color32::from_rgb(0xf1, 0xf3, 0xf7),
            primary: BRAND,
            on_primary: Color32::WHITE,
            secondary: Color32::from_rgb(0xee, 0xf0, 0xf4),
            on_secondary: Color32::from_rgb(0x0b, 0x0d, 0x12),
            title: BRAND,
            danger: Color32::from_rgb(0xd6, 0x3b, 0x3b),
        }
    }
}

/// Inter (SIL Open Font License, see assets/fonts/Inter-LICENSE.txt), embedded so the app looks
/// the same on every computer: compressed by build.rs, unpacked here the first time it's needed.
pub fn inter_regular() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| unpack(include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Regular.ttf.z"))))
}

pub fn inter_semibold() -> &'static [u8] {
    static FONT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| unpack(include_bytes!(concat!(env!("OUT_DIR"), "/Inter-SemiBold.ttf.z"))))
}

fn unpack(z: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = vec![];
    // The bytes were compressed by build.rs from the same files, so this can't fail.
    flate2::read::ZlibDecoder::new(z).read_to_end(&mut out).expect("unpacking an embedded font");
    out
}

/// The family for headings and button labels.
pub fn semibold() -> egui::FontFamily {
    egui::FontFamily::Name("inter-semibold".into())
}

fn install_fonts(ctx: &egui::Context) {
    use std::sync::Arc;
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("inter".into(), Arc::new(egui::FontData::from_static(inter_regular())));
    fonts
        .font_data
        .insert("inter-semibold".into(), Arc::new(egui::FontData::from_static(inter_semibold())));
    // Inter first; egui's built-in fonts stay behind it for symbols Inter doesn't have.
    let fallbacks = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "inter".into());
    let mut bold = vec!["inter-semibold".to_string()];
    bold.extend(fallbacks);
    fonts.families.insert(semibold(), bold);
    ctx.set_fonts(fonts);
}

/// Installs light and dark visuals and lets the system setting choose between them.
pub fn install(ctx: &egui::Context) {
    install_fonts(ctx);
    ctx.set_visuals_of(egui::Theme::Light, visuals(false));
    ctx.set_visuals_of(egui::Theme::Dark, visuals(true));
    // PANORAM_THEME=light or dark overrides the Windows setting.
    let pref = match std::env::var("PANORAM_THEME").as_deref() {
        Ok("light") => egui::ThemePreference::Light,
        Ok("dark") => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    };
    ctx.options_mut(|o| o.theme_preference = pref);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 8.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        // Hover text wraps at this width, so it fits inside Panoram's small window.
        s.spacing.tooltip_width = 250.0;
        use egui::{FontId, TextStyle};
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.5));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.0));
        s.text_styles.insert(TextStyle::Heading, FontId::proportional(24.0));
    });
}

fn visuals(dark: bool) -> Visuals {
    let p = palette(dark);
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    let page = if dark {
        Color32::from_rgb(0x10, 0x13, 0x19)
    } else {
        Color32::from_rgb(0xf3, 0xf5, 0xf9)
    };
    v.panel_fill = page;
    v.window_fill = p.card;
    v.extreme_bg_color = p.field;
    v.faint_bg_color = p.field;
    v.window_stroke = Stroke::NONE;
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(12);
    v.selection.bg_fill = if dark { Color32::from_rgb(0x2b, 0x4a, 0x8a) } else { Color32::from_rgb(0xcf, 0xe0, 0xff) };
    v.selection.stroke = Stroke::new(1.0, if dark { BRAND_PALE } else { BRAND });
    v.hyperlink_color = p.title;
    v.text_cursor.stroke = Stroke::new(2.0, p.title);

    let round = CornerRadius::same(12);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.field); // separators
    for (state, fill) in [
        (&mut w.inactive, p.field),
        (&mut w.hovered, p.secondary),
        (&mut w.active, p.secondary),
        (&mut w.open, p.field),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::NONE;
        state.corner_radius = round;
        state.fg_stroke = Stroke::new(1.0, p.text);
        state.expansion = 0.0;
    }
    // A quiet brand-colored ring on the field being typed in or hovered.
    w.hovered.bg_stroke = Stroke::new(1.0, p.title.gamma_multiply(0.45));
    w.active.bg_stroke = Stroke::new(1.0, p.title);
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn embedded_fonts_unpack() {
        for font in [super::inter_regular(), super::inter_semibold()] {
            assert!(ab_glyph::FontRef::try_from_slice(font).is_ok());
        }
    }
}
