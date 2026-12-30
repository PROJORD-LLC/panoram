//! The progress widget (src/widgets/progress.rs): a ring with the percent inside, beside what's
//! downloading and how much has come.
use sdk::*;
use std::cell::Cell;

/// How long the ring takes to reach a new percent (seconds); how fast and how long the arc that
/// turns while the size isn't known is.
const EASE_S: f32 = 0.4;
const TURNS_PER_S: f32 = 0.5;
const ARC: f32 = 0.25;

thread_local! {
    /// The ease: where it started, where it's going (negative: unknown) and when.
    static EASE: Cell<(f32, f32, f32)> = const { Cell::new((0.0, -1.0, 0.0)) };
}

fn draw(c: &Ctx, t: f32) {
    let (pad, gap, line, sq) = (c.s("pad"), c.s("gap"), c.s("line"), c.s("ring_square"));
    let d = c.data();
    let first = text(&d["first"]);
    let second = d["second"].as_str();
    let lead = sq + gap;
    let text_w = (c.room() - 2.0 * pad - lead).max(c.s("min_text_w"));
    let words_w = measure(first, BODY, text_w).max(second.map_or(0.0, |s| measure(s, BODY, text_w)));
    let w = (lead + words_w).max(c.s("block_w") - 2.0 * pad);
    let words_h = line * if second.is_some() { 2.0 } else { 1.0 };
    let h = words_h.max(sq);
    size(w + 2.0 * pad, h + 2.0 * pad);

    let state = text(&d["state"]);
    let to = d["fraction"].as_f64().map(|f| f as f32);
    let shown = EASE.with(|e| {
        let (from, was, since) = e.get();
        let now = |from: f32, to: f32, since: f32| if to < 0.0 { 0.0 } else { from + (to - from) * ease((t - since) / EASE_S) };
        let target = to.unwrap_or(-1.0);
        if target != was {
            let start = if c.reduce() { target.max(0.0) } else { now(from, was, since) };
            e.set((start, target, t));
            start
        } else {
            now(from, was, since)
        }
    });
    let colour = match state {
        "done" => GREEN,
        "failed" => RED,
        _ => LINK,
    };
    let (from, len) = if to.is_none() && state == "running" {
        if c.reduce() {
            (0.0, 0.0)
        } else {
            (t * TURNS_PER_S, ARC)
        }
    } else if state == "done" {
        (0.0, 1.0)
    } else {
        (0.0, shown)
    };
    let mid = pad + h / 2.0;
    let s = sq / c.s("pic");
    arc(pad + sq / 2.0, mid, c.s("ring_r") * s, c.s("track") * s, from, len, colour);
    if let Some(p) = d["percent"].as_str() {
        let pw = measure(p, BODY, sq);
        label(p, pad + (sq - pw) / 2.0, mid - line / 2.0, BODY, -1, false, sq);
    }
    let (tx, top) = (pad + lead, mid - words_h / 2.0);
    label(first, tx, top, BODY, -1, false, text_w);
    if let Some(s) = second {
        label(s, tx, top + line, BODY, -1, true, text_w);
    }
}

widget!(draw);
