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
    /// Where the card ends up once its height has eased, so the window can make room for it.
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
    // One modal for every popup: stacking or closing one keeps the same backdrop, instead of
    // egui fading a new popup's backdrop in from nothing. Each popup keeps its own scroll.
    let modal_id = modal_id();
    let scroll_id = egui::Id::unique(("panoram-popup-scroll", id));
    let modal = egui::Modal::new(modal_id)
        .backdrop_color(egui::Color32::from_black_alpha(120))
        .frame(egui::Frame::NONE)
        .area(egui::Modal::default_area(modal_id).anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, top)).constrain(false))
        .show(ctx, |ui| {
            ui.set_width(width);
            // Drawn under the content, once its size is known.
            let peeks: Vec<egui::layers::ShapeIdx> = (0..behind.min(MAX_PEEK)).map(|_| ui.painter().add(egui::Shape::Noop)).collect();
            let fill = ui.painter().add(egui::Shape::Noop);
            // The card's height as shown: easing toward its content's height (see `ease`).
            let shown_h = eased(ctx, modal_id);
            let mut close = false;
            let framed = egui::Frame::NONE
                .inner_margin(egui::Margin { left: 18, right: 12, top: 12, bottom: 18 })
                .show(ui, |ui| {
                    ui.set_width(width - 30.0);
                    // Content below the card's current (animating) height stays hidden.
                    if let Some(h) = shown_h {
                        let top = ui.max_rect().top() - 12.0;
                        let mut clip = ui.clip_rect();
                        clip.max.y = clip.max.y.min(top + h - 18.0); // inside the bottom margin
                        ui.set_clip_rect(clip);
                    }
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
                        .id_salt(scroll_id)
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
            let full = framed.response.rect;
            let h = ease(ctx, modal_id, full.height());
            let rect = egui::Rect::from_min_size(full.min, egui::vec2(full.width(), h));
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
            // The full size, not the eased one: the window eases toward it itself, in step.
            (close, framed.inner, full)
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
/// A quiet full-width row that opens another popup: its title and a chevron, with no card behind
/// it until hovered. For settings that shouldn't compete with a [`nav_row`] card.
pub fn plain_row(ui: &mut egui::Ui, title: &str, pal: &Palette) -> egui::Response {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 36.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if resp.hovered() || resp.is_pointer_button_down_on() {
            p.rect_filled(rect.expand2(egui::vec2(8.0, 0.0)), 10.0, pal.field);
        }
        let g = p.layout_no_wrap(title.into(), egui::FontId::proportional(14.5), pal.text);
        let y = rect.center().y - g.size().y / 2.0;
        p.galley(egui::pos2(rect.left(), y), g, pal.text);
        let c = egui::pos2(rect.right() - 4.0, rect.center().y);
        let s = egui::Stroke::new(1.8, pal.muted);
        p.line_segment([c + egui::vec2(-3.0, -5.0), c + egui::vec2(2.0, 0.0)], s);
        p.line_segment([c + egui::vec2(2.0, 0.0), c + egui::vec2(-3.0, 5.0)], s);
    }
    resp
}

pub fn nav_row(
    ui: &mut egui::Ui,
    title: &str,
    line: &str,
    accent: Option<egui::Color32>,
    icon: Option<fn(&egui::Painter, egui::Pos2, egui::Color32)>,
    pal: &Palette,
) -> egui::Response {
    let w = ui.available_width();
    // With an icon, the text starts after its badge.
    const BADGE: f32 = 36.0;
    let indent = if icon.is_some() { BADGE + 12.0 } else { 0.0 };
    let title_g = ui.painter().layout_no_wrap(title.into(), egui::FontId::new(14.5, crate::theme::semibold()), pal.text);
    let line_g = ui.painter().layout(line.into(), egui::FontId::proportional(12.0), accent.unwrap_or(pal.muted), w - 56.0 - indent);
    let h = (14.0 + title_g.size().y + 2.0 + line_g.size().y + 14.0).max(BADGE + 20.0);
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
        if let Some(draw) = icon {
            // A soft circle of the brand color, the icon in it.
            let c = egui::pos2(rect.left() + 16.0 + BADGE / 2.0, rect.center().y);
            p.circle_filled(c, BADGE / 2.0, pal.primary.gamma_multiply(0.16));
            draw(p, c, pal.primary);
        }
        let x = rect.left() + 16.0 + indent;
        let th = title_g.size().y;
        let y = rect.center().y - (th + 2.0 + line_g.size().y) / 2.0;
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

/// A graduation cap, about 22 points wide, centered on `c`: the Training Program's icon.
pub fn grad_cap(p: &egui::Painter, c: egui::Pos2, color: egui::Color32) {
    let at = |x: f32, y: f32| c + egui::vec2(x, y);
    // The cap under the board, a lighter shade so the board stands out from it.
    p.add(egui::Shape::convex_polygon(vec![at(-6.5, -1.0), at(6.5, -1.0), at(6.5, 4.5), at(0.0, 7.0), at(-6.5, 4.5)], color.gamma_multiply(0.6), egui::Stroke::NONE));
    // The board.
    p.add(egui::Shape::convex_polygon(vec![at(-11.0, -3.5), at(0.0, -9.0), at(11.0, -3.5), at(0.0, 2.0)], color, egui::Stroke::NONE));
    // The tassel, hanging from the board's right side.
    p.line_segment([at(8.5, -3.0), at(8.5, 5.0)], egui::Stroke::new(1.3, color));
    p.circle_filled(at(8.5, 6.0), 1.6, color);
}

/// A size easing toward a target, so it grows or shrinks smoothly instead of jumping. Used for the
/// popup card's height and for the window's size, which ease together. Kept in egui's memory
/// under an id.
#[derive(Clone, Copy)]
struct Ease {
    from: f32,
    to: f32,
    /// When the current ease started, in egui's time (seconds).
    start: f64,
}

/// How long a change takes, in seconds.
const EASE_SECS: f64 = 0.25;

impl Ease {
    fn at(&self, t: f64) -> f32 {
        let x = ((t - self.start) / EASE_SECS).clamp(0.0, 1.0) as f32;
        // Ease in and out, so the change is spread over the whole time rather than mostly at the start.
        let k = if x < 0.5 { 4.0 * x * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(3) / 2.0 };
        self.from + (self.to - self.from) * k
    }
}

/// Eases the value kept under `id` toward `target` and returns what to show this frame. The first
/// call for an `id` returns `target` as it is. Keeps repainting until it arrives.
pub fn ease(ctx: &egui::Context, id: egui::Id, target: f32) -> f32 {
    let t = ctx.input(|i| i.time);
    let e = match ctx.data(|d| d.get_temp::<Ease>(id)) {
        None => Ease { from: target, to: target, start: t },
        // A new target: ease from wherever it is now.
        Some(e) if (e.to - target).abs() > 0.5 => Ease { from: e.at(t), to: target, start: t },
        Some(e) => e,
    };
    ctx.data_mut(|d| d.insert_temp(id, e));
    let shown = e.at(t);
    if (shown - e.to).abs() > 0.1 {
        ctx.request_repaint();
    }
    shown
}

/// The value eased under `id` as of now, or None if nothing has been eased under it yet.
pub fn eased(ctx: &egui::Context, id: egui::Id) -> Option<f32> {
    let t = ctx.input(|i| i.time);
    ctx.data(|d| d.get_temp::<Ease>(id)).map(|e| e.at(t))
}

/// Forgets the popup card's height, so the next popup opens at its own height instead of easing
/// from an old one. Call when no popup is open.
pub fn reset(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Ease>(modal_id()));
}

/// The one modal every popup is shown in (see [`show`]).
fn modal_id() -> egui::Id {
    egui::Id::unique("panoram-popup")
}
