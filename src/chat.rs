//! The chat: what you said and what Panoram said back, as message bubbles, newest at the bottom.
//! It opens as a panel on the right of the main window, from the chat-bubble button next to the
//! gear or by clicking a caption under the voice bubble.

use crate::theme::Palette;
use crate::ui_state::{Entry, Kind, UiHandle};
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};

/// Width of the chat panel, added to the window's width while it's open.
pub const WIDTH: f32 = 340.0;
/// The window is at least this tall while the chat is open, so there's room to read.
pub const MIN_HEIGHT: f32 = 520.0;

static OPEN: AtomicBool = AtomicBool::new(false);
/// Opened from a caption: bring the window to the front too.
static FOCUS: AtomicBool = AtomicBool::new(false);
/// Also list what Panoram did between messages ("Click at …", "Added 16 rows …").
static SHOW_STEPS: AtomicBool = AtomicBool::new(false);
/// Rows shown last frame; usize::MAX until the chat is drawn, so it opens at the newest message.
static SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

pub fn toggle() {
    SEEN.store(usize::MAX, Ordering::Relaxed);
    OPEN.fetch_xor(true, Ordering::Relaxed);
}

/// Opens the chat and brings the window forward (a caption was clicked).
pub fn open() {
    SEEN.store(usize::MAX, Ordering::Relaxed);
    OPEN.store(true, Ordering::Relaxed);
    FOCUS.store(true, Ordering::Relaxed);
}

/// Whether the window should come to the front this frame.
pub fn take_focus() -> bool {
    FOCUS.swap(false, Ordering::Relaxed)
}

/// A round, borderless chat-bubble button, like the gear: highlighted while the chat is open.
pub fn button(ui: &mut egui::Ui, ink: egui::Color32, hover: egui::Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        if resp.hovered() || is_open() {
            p.circle_filled(rect.center(), 16.0, hover);
        }
        let c = rect.center() + egui::vec2(0.0, -1.0);
        // A rounded speech bubble with a tail at the bottom left, and three dots.
        let body = egui::Rect::from_center_size(c, egui::vec2(18.0, 13.0));
        let stroke = egui::Stroke::new(2.2, ink);
        p.rect_stroke(
            body,
            egui::CornerRadius::same(5),
            stroke,
            egui::StrokeKind::Middle,
        );
        let tail = [
            body.left_bottom() + egui::vec2(3.5, -0.5),
            body.left_bottom() + egui::vec2(2.0, 5.0),
            body.left_bottom() + egui::vec2(8.5, -0.5),
        ];
        p.add(egui::Shape::convex_polygon(
            tail.to_vec(),
            ink,
            egui::Stroke::NONE,
        ));
        for dx in [-4.5, 0.0, 4.5] {
            p.circle_filled(c + egui::vec2(dx, 0.0), 1.4, ink);
        }
    }
    resp
}
/// How one log entry shows in the chat.
#[derive(Debug, PartialEq)]
enum Row<'a> {
    /// A time heading, when messages are more than a few minutes apart.
    Time(String),
    /// Something you said; `ignored` when Panoram decided it wasn't meant for it.
    You {
        text: &'a str,
        ignored: bool,
    },
    Panoram(&'a str),
    /// A step or event (only with "Show steps").
    Step(&'a str),
    Error(&'a str),
}

/// Lay the log out as chat rows.
fn rows(log: &[Entry], steps: bool) -> Vec<Row<'_>> {
    let mut out = Vec::new();
    let mut last_at: Option<chrono::DateTime<chrono::Local>> = None;
    for (i, e) in log.iter().enumerate() {
        let shown = match e.kind {
            Kind::User | Kind::Assistant | Kind::Error => true,
            Kind::Event => steps,
        };
        if !shown {
            continue;
        }
        if e.kind != Kind::Event && last_at.is_none_or(|t| (e.at - t).num_minutes() >= 5) {
            out.push(Row::Time(e.at.format("%-I:%M %p").to_string()));
        }
        if e.kind != Kind::Event {
            last_at = Some(e.at);
        }
        out.push(match e.kind {
            Kind::User => {
                // Panoram notes right after hearing something when it wasn't meant for it.
                let ignored = log[i + 1..]
                    .iter()
                    .take_while(|n| n.kind == Kind::Event)
                    .any(|n| n.text.starts_with("Not for me") || n.text.starts_with("Ignored"));
                Row::You {
                    text: &e.text,
                    ignored,
                }
            }
            Kind::Assistant => Row::Panoram(&e.text),
            Kind::Error => Row::Error(&e.text),
            Kind::Event => Row::Step(&e.text),
        });
    }
    out
}

/// Draws the chat into `ui` (the right-hand panel of the main window).
pub fn panel(ui: &mut egui::Ui, ui_handle: &UiHandle, pal: &Palette) {
    let log = ui_handle.snapshot().log;
    let dark = ui.visuals().dark_mode;
    // Panoram's bubbles: a step lighter (or darker) than the card.
    let theirs = if dark {
        egui::Color32::from_rgb(0x2a, 0x30, 0x3c)
    } else {
        egui::Color32::from_rgb(0xe6, 0xe9, 0xef)
    };
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Chat")
                .size(16.0)
                .strong()
                .color(pal.text),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add(egui::Button::new(egui::RichText::new("✕").color(pal.muted)).frame(false))
                .on_hover_text("Close the chat")
                .clicked()
            {
                OPEN.store(false, Ordering::Relaxed);
            }
            let mut steps = SHOW_STEPS.load(Ordering::Relaxed);
            if ui
                .checkbox(
                    &mut steps,
                    egui::RichText::new("Show steps").small().color(pal.muted),
                )
                .changed()
            {
                SHOW_STEPS.store(steps, Ordering::Relaxed);
            }
        });
    });
    ui.add_space(6.0);
    let rows = rows(&log, SHOW_STEPS.load(Ordering::Relaxed));
    if rows.is_empty() {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new("Nothing yet. Press Enable and say what you want done.")
                    .color(pal.muted),
            );
        });
        return;
    }
    let count = rows.len();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            // Room between the bubbles and the scroll bar.
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 0,
                    right: 12,
                    top: 0,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    let max = (ui.available_width() * 0.8).max(120.0);
                    for row in rows {
                        match row {
                            Row::Time(t) => {
                                ui.add_space(6.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(egui::RichText::new(t).small().color(pal.muted))
                                });
                            }
                            Row::You { text: t, ignored } => {
                                let (fill, fg) = if ignored {
                                    (
                                        pal.primary.gamma_multiply(0.35),
                                        pal.on_primary.gamma_multiply(0.8),
                                    )
                                } else {
                                    (pal.primary, pal.on_primary)
                                };
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::TOP),
                                    |ui| bubble(ui, t, fill, fg, max),
                                );
                                if ignored {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::TOP),
                                        |ui| {
                                            ui.label(
                                                egui::RichText::new("not for Panoram")
                                                    .small()
                                                    .color(pal.muted),
                                            );
                                        },
                                    );
                                }
                            }
                            Row::Panoram(t) => {
                                ui.with_layout(
                                    egui::Layout::left_to_right(egui::Align::TOP),
                                    |ui| bubble(ui, t, theirs, pal.text, max),
                                );
                            }
                            Row::Step(t) => {
                                ui.vertical_centered(|ui| {
                                    ui.label(egui::RichText::new(t).small().color(pal.muted))
                                });
                            }
                            Row::Error(t) => {
                                ui.vertical_centered(|ui| {
                                    ui.label(egui::RichText::new(t).small().color(pal.danger))
                                });
                            }
                        }
                        ui.add_space(4.0);
                    }
                    // Scroll to the newest message when one arrives (and when the chat opens).
                    if SEEN.swap(count, Ordering::Relaxed) != count {
                        ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                    }
                });
        });
}

fn bubble(ui: &mut egui::Ui, text: &str, fill: egui::Color32, fg: egui::Color32, max: f32) {
    ui.set_max_width(max);
    egui::Frame::new()
        .fill(fill)
        .corner_radius(16.0)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            // Text reads left to right in every bubble, yours included.
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(fg))
                    .wrap()
                    .halign(egui::Align::LEFT),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(kind: Kind, text: &str, mins: i64) -> Entry {
        let base = chrono::Local::now();
        Entry {
            kind,
            text: text.into(),
            at: base + chrono::Duration::minutes(mins),
        }
    }

    #[test]
    fn lays_out_messages_and_marks_ignored_speech() {
        let log = vec![
            e(Kind::User, "So that's the sales tracker.", 0),
            e(
                Kind::Event,
                "Not for me (yet): \"So that's the sales tracker.\"",
                0,
            ),
            e(Kind::User, "Add the paid orders", 0),
            e(Kind::Event, "On it: add the paid orders", 0),
            e(
                Kind::Assistant,
                "Ready to add 16 rows. Should I add them?",
                1,
            ),
            e(Kind::User, "Yes", 10),
        ];
        let r = rows(&log, false);
        assert!(matches!(r[0], Row::Time(_)));
        assert_eq!(
            r[1],
            Row::You {
                text: "So that's the sales tracker.",
                ignored: true
            }
        );
        assert_eq!(
            r[2],
            Row::You {
                text: "Add the paid orders",
                ignored: false
            }
        );
        assert_eq!(
            r[3],
            Row::Panoram("Ready to add 16 rows. Should I add them?")
        );
        // Ten minutes later: a new time heading.
        assert!(matches!(r[4], Row::Time(_)));
        assert_eq!(r.len(), 6);
        assert!(rows(&log, true).iter().any(|x| matches!(x, Row::Step(_))));
    }
}
