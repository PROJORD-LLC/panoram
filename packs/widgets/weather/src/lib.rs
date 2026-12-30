//! The weather widget (src/widgets/weather.rs): the sky and temperature now with the place, then
//! as many coming days as fit, and the forecast's credit.
use sdk::*;

fn draw(c: &Ctx, _t: f32) {
    let (pad, gap, line, half, icon, ring) = (c.s("pad"), c.s("gap"), c.s("line"), c.s("half"), c.s("icon"), c.s("ring_square"));
    let min_w = c.s("min_text_w");
    let d = c.data();
    let room = c.room();
    let inner = (room - 2.0 * pad).max(min_w);
    let lead = ring + gap;
    let text_w = (inner - lead).max(min_w);
    let (temp, place, credit) = (text(&d["temp"]), text(&d["place"]), text(&d["credit"]));
    let tw = measure(temp, CLOCK, text_w);
    let pw = measure(place, BODY, text_w);
    let cw = measure(credit, BODY, inner);
    let own_line = lead + pw + gap + cw > inner;
    // As many days as fit, each column as wide as its widest line or its picture.
    let mut days = vec![];
    let mut used = 0.0;
    for day in d["days"].as_array().into_iter().flatten().take(5) {
        let (name, high, low) = (text(&day["name"]), text(&day["high"]), text(&day["low"]));
        let (hw, lw) = (measure(high, BODY, inner), measure(low, BODY, inner));
        let col = measure(name, BODY, inner).max(hw + half + lw).max(icon);
        let need = col + if days.is_empty() { 0.0 } else { gap };
        if used + need > inner {
            break;
        }
        used += need;
        days.push((name, day["sky"].as_i64().unwrap_or(2), high, low, hw, lw));
    }
    let top_w = lead + tw.max(pw) + if own_line { 0.0 } else { gap + cw };
    let w = top_w.max(used).max(cw).max(c.s("block_w") - 2.0 * pad).min(inner);
    let top_h = (3.0 * line).max(ring);
    let days_h = if days.is_empty() { 0.0 } else { gap + 2.0 * line + icon };
    let h = top_h + days_h + if own_line { half + line } else { 0.0 };
    size(w + 2.0 * pad, h + 2.0 * pad);

    let inner = room.max(w + 2.0 * pad) - 2.0 * pad;
    sky(d["sky"].as_i64().unwrap_or(2), d["night"].as_bool().unwrap_or(false), pad, pad + (top_h - ring) / 2.0, ring);
    let (tx, top) = (pad + lead, pad + (top_h - 3.0 * line) / 2.0);
    label(temp, tx, top, CLOCK, -1, false, text_w);
    label(place, tx, top + 2.0 * line, BODY, -1, false, text_w);
    if !own_line {
        label(credit, pad + inner - cw, top + 2.0 * line, BODY, -1, true, inner);
    }
    if !days.is_empty() {
        let y = pad + top_h + gap;
        let share = inner / days.len() as f32;
        for (i, (name, kind, high, low, hw, lw)) in days.iter().enumerate() {
            let mid = pad + share * (i as f32 + 0.5);
            let nw = measure(name, BODY, inner);
            label(name, mid - nw / 2.0, y, BODY, -1, false, inner);
            sky(*kind, false, mid - icon / 2.0, y + line, icon);
            let left = mid - (hw + half + lw) / 2.0;
            label(high, left, y + line + icon, BODY, -1, false, inner);
            label(low, left + hw + half, y + line + icon, BODY, -1, true, inner);
        }
    }
    if own_line {
        label(credit, pad + inner - cw, pad + top_h + days_h + half, BODY, -1, true, inner);
    }
}

widget!(draw);
