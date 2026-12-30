//! The maths widget (src/widgets/maths/): the formula, set as maths, centred across the panel.
use sdk::*;

fn draw(c: &Ctx, _t: f32) {
    let pad = c.s("pad");
    let latex = text(&c.data()["latex"]);
    let room = c.room();
    let max_w = (room - 2.0 * pad).max(1.0);
    let (w, h) = maths_size(latex, max_w);
    if w <= 0.0 {
        size(0.0, 0.0);
        return;
    }
    size(w + 2.0 * pad, h + 2.0 * pad);
    let across = room.max(w + 2.0 * pad);
    maths(latex, (across - w) / 2.0, pad, max_w);
}

widget!(draw);
