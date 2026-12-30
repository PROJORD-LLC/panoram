//! The timer widget (src/widgets/timer.rs): a ring emptying clockwise as it runs, beside the
//! time left as a large clock over its label.
use sdk::*;

fn draw(c: &Ctx, _t: f32) {
    let (pad, gap, line, sq) = (c.s("pad"), c.s("gap"), c.s("line"), c.s("ring_square"));
    let d = c.data();
    let (clock, words) = (text(&d["clock"]), text(&d["label"]));
    let lead = sq + gap;
    let text_w = (c.room() - 2.0 * pad - lead).max(c.s("min_text_w"));
    let words_w = measure(clock, CLOCK, text_w).max(measure(words, BODY, text_w));
    let w = (lead + words_w).max(c.s("block_w") - 2.0 * pad);
    let words_h = 3.0 * line;
    let h = words_h.max(sq);
    size(w + 2.0 * pad, h + 2.0 * pad);
    let mid = pad + h / 2.0;
    let s = sq / c.s("pic");
    arc(pad + sq / 2.0, mid, c.s("ring_r") * s, c.s("track") * s, 0.0, num(&d["left"]).clamp(0.0, 1.0), USAGE);
    let (tx, top) = (pad + lead, mid - words_h / 2.0);
    label(clock, tx, top, CLOCK, -1, false, text_w);
    label(words, tx, top + 2.0 * line, BODY, -1, false, text_w);
}

widget!(draw);
