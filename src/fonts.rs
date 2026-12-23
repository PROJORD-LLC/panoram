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
