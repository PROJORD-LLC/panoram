//! Popups in Panomus's style: a dimmed backdrop, a rounded card with its title on the left and a
//! round close button on the right, and a body that scrolls when it runs long. A popup opened from
//! another one stacks on top of it: the ones behind peek out above it as narrower card edges, and
//! closing the front one shows the one behind again.

use eframe::egui;

use crate::theme::Palette;

/// The card's corner radius.
pub const RADIUS: u8 = 20;
/// How far each card behind peeks out above the one in front, and how much narrower it is on
/// each side.
pub const PEEK_STEP: f32 = 14.0;
pub const PEEK_INSET: f32 = 12.0;
/// At most this many cards peek out behind the front one.
pub const MAX_PEEK: usize = 2;
/// Room kept above the front card for the ones peeking out behind it, so it never moves when
/// another popup opens on top of it.
pub const PEEK_ROOM: f32 = PEEK_STEP * MAX_PEEK as f32;
/// The body scrolls past this height.
pub const MAX_BODY_H: f32 = 520.0;

pub struct Shown<T> {
    /// The close button, a click on the backdrop, or Escape.
    pub close: bool,
    /// Where the card was drawn, so the window can make room for it.
    pub rect: egui::Rect,
    pub inner: T,
}

/// Shows the front popup: `behind` popups are under it (drawn as edges peeking out above it).
/// `top` is where the card's top edge sits, `width` its width. Above `drag_band` (the window's
/// title bar) the backdrop moves the window instead of closing the popup.
pub fn show<T>(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    top: f32,
    width: f32,
    drag_band: f32,
    behind: usize,
    pal: &Palette,
    body: impl FnOnce(&mut egui::Ui) -> T,
) -> Shown<T> {
    let id = egui::Id::unique(("panoram-popup", id));
    let modal = egui::Modal::new(id)
        .backdrop_color(egui::Color32::from_black_alpha(120))
        .frame(egui::Frame::NONE)
        .area(egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, top)).constrain(false))
        .show(ctx, |ui| {
            ui.set_width(width);
            // Drawn under the content, once its size is known.
            let peeks: Vec<egui::layers::ShapeIdx> = (0..behind.min(MAX_PEEK)).map(|_| ui.painter().add(egui::Shape::Noop)).collect();
            let fill = ui.painter().add(egui::Shape::Noop);
            let mut close = false;
            let framed = egui::Frame::NONE
                .inner_margin(egui::Margin { left: 18, right: 12, top: 12, bottom: 18 })
                .show(ui, |ui| {
                    ui.set_width(width - 30.0);
                    // The header: the title on the left, the close button on the right.
                    ui.horizontal(|ui| {
                        ui.set_min_height(36.0);
                        ui.label(egui::RichText::new(title).size(16.5).family(crate::theme::semibold()).color(pal.text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if close_button(ui, pal).on_hover_text("Close").clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .max_height(MAX_BODY_H)
                        // Its own height, not what the window has left: the window grows to fit.
                        .min_scrolled_height(MAX_BODY_H)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            // Lined up with the title; the scroll bar sits in the right margin.
                            ui.set_width(width - 36.0);
                            body(ui)
                        })
                        .inner
                });
            let rect = framed.response.rect;
            let p = ui.painter();
            p.set(fill, egui::epaint::RectShape::filled(rect, RADIUS, pal.card));
            // The farthest back first, so nearer cards cover it.
            for (i, idx) in peeks.into_iter().enumerate() {
                let depth = (behind.min(MAX_PEEK) - i) as f32;
                let card = egui::Rect::from_min_max(
                    egui::pos2(rect.left() + PEEK_INSET * depth, rect.top() - PEEK_STEP * depth),
                    egui::pos2(rect.right() - PEEK_INSET * depth, rect.bottom() - PEEK_INSET * depth),
                );
                // Lighter than the card, so its edge reads against the dimmed page; fainter the farther back.
                let shade = pal.field.gamma_multiply(1.0 - 0.35 * (depth - 1.0));
                p.set(idx, egui::epaint::RectShape::filled(card, RADIUS, shade));
            }
            (close, framed.inner, rect)
        });
    // A click on the backdrop closes the popup, except on the title bar, which still drags the window.
    let back = &modal.backdrop_response;
    let on_bar = back.interact_pointer_pos().is_some_and(|p| p.y < drag_band);
    if on_bar && back.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    let escape = modal.is_top_modal && !modal.any_popup_open && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    let should_close = (back.clicked() && !on_bar) || escape;
    let (close, inner, rect) = modal.inner;
    let close = close || should_close;
    Shown { close, rect, inner }
}

/// The round close button in a popup's header, filled like a secondary button.
pub fn close_button(ui: &mut egui::Ui, pal: &Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let c = rect.center();
        let fill = if resp.is_pointer_button_down_on() {
            pal.secondary.gamma_multiply(0.85)
        } else if resp.hovered() {
            pal.field
        } else {
            pal.secondary
        };
        p.circle_filled(c, 16.0, egui::Color32::from_rgb(fill.r(), fill.g(), fill.b()));
        let s = egui::Stroke::new(1.6, pal.text);
        p.line_segment([c + egui::vec2(-4.5, -4.5), c + egui::vec2(4.5, 4.5)], s);
        p.line_segment([c + egui::vec2(-4.5, 4.5), c + egui::vec2(4.5, -4.5)], s);
    }
    resp
}

/// A row that opens another popup: a title, a line under it, and a chevron on the right.
pub fn nav_row(ui: &mut egui::Ui, title: &str, line: &str, accent: Option<egui::Color32>, pal: &Palette) -> egui::Response {
    let w = ui.available_width();
    let title_g = ui.painter().layout_no_wrap(title.into(), egui::FontId::new(14.5, crate::theme::semibold()), pal.text);
    let line_g = ui.painter().layout(line.into(), egui::FontId::proportional(12.0), accent.unwrap_or(pal.muted), w - 56.0);
    let h = 14.0 + title_g.size().y + 2.0 + line_g.size().y + 14.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let fill = if resp.is_pointer_button_down_on() {
            pal.secondary
        } else if resp.hovered() {
            pal.secondary.gamma_multiply(0.9)
        } else {
            pal.field
        };
        p.rect_filled(rect, 14.0, egui::Color32::from_rgb(fill.r(), fill.g(), fill.b()));
        let x = rect.left() + 16.0;
        let y = rect.top() + 14.0;
        let th = title_g.size().y;
        p.galley(egui::pos2(x, y), title_g, pal.text);
        p.galley(egui::pos2(x, y + th + 2.0), line_g, pal.muted);
        // The chevron.
        let c = egui::pos2(rect.right() - 20.0, rect.center().y);
        let s = egui::Stroke::new(1.8, pal.muted);
        p.line_segment([c + egui::vec2(-3.0, -5.0), c + egui::vec2(2.0, 0.0)], s);
        p.line_segment([c + egui::vec2(2.0, 0.0), c + egui::vec2(-3.0, 5.0)], s);
    }
    resp
}
