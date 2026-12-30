//! The flight widget (src/widgets/flight.rs): a status chip, both ends with their times and
//! gates, and a track showing how far it has come.
use sdk::*;

/// One end's place and detail lines (text, dimmed), and its width within a column.
fn end(v: &Value, col: f32) -> Option<(&str, Vec<(&str, bool)>, f32)> {
    let place = v["place"].as_str()?;
    let lines: Vec<(&str, bool)> = v["details"].as_array().into_iter().flatten().map(|l| (text(&l["text"]), l["dim"].as_bool().unwrap_or(false))).collect();
    let w = lines.iter().map(|l| measure(l.0, BODY, col)).fold(measure(place, BODY, col), f32::max);
    Some((place, lines, w))
}

fn draw(c: &Ctx, _t: f32) {
    let (pad, gap, line, half, track) = (c.s("pad"), c.s("gap"), c.s("line"), c.s("half"), c.s("track"));
    let min_w = c.s("min_text_w");
    let d = c.data();
    let room = c.room();
    let inner = (room - 2.0 * pad).max(min_w);
    let chip = text(&d["chip"]);
    let tone = d["tone"].as_i64().unwrap_or(0) as i32;
    let chip_w = measure(chip, BODY, inner - 2.0 * pad);
    let col = ((inner - gap) / 2.0).max(min_w / 2.0);
    let from = end(&d["from"], col);
    let to = end(&d["to"], col);
    let cols_w = from.as_ref().map_or(0.0, |e| e.2) + to.as_ref().map_or(0.0, |e| e.2) + gap;
    let w = cols_w.max(chip_w + 2.0 * pad).max(c.s("block_w") - 2.0 * pad).min(inner);
    let rows = from.as_ref().map_or(0, |e| e.1.len()).max(to.as_ref().map_or(0, |e| e.1.len()));
    let places_y = line + half;
    let track_mid = places_y + line + gap / 2.0;
    let details_y = places_y + line + gap;
    size(w + 2.0 * pad, details_y + rows as f32 * line + 2.0 * pad);

    let inner = room.max(w + 2.0 * pad) - 2.0 * pad;
    // The chip: a pill in its tone, faint, with its words in the tone.
    let pill = chip_w + 2.0 * pad;
    line_round(pad, pad + line / 2.0, pill, line, tone, c.alpha("panel") * 2.0);
    label(chip, 2.0 * pad, pad, BODY, tone, false, inner - 2.0 * pad);
    for (e, right) in [(&from, false), (&to, true)] {
        let Some((place, lines, _)) = e else { continue };
        let at = |s: &str| if right { pad + inner - measure(s, BODY, col) } else { pad };
        label(place, at(place), pad + places_y, BODY, -1, false, col);
        for (i, (t, dim)) in lines.iter().enumerate() {
            label(t, at(t), pad + details_y + i as f32 * line, BODY, -1, *dim, col);
        }
    }
    // The track, filled as far as it has come, and the plane's dot while it flies.
    let mid = pad + track_mid;
    line_round(pad, mid, inner, track, TEXT, c.alpha("line"));
    let progress = d["progress"].as_f64().map(|p| (p as f32).clamp(0.0, 1.0));
    if let Some(p) = progress {
        let end = p * inner;
        if end > 0.5 {
            line_round(pad, mid, end.max(track), track, TEXT, 1.0);
        }
        if d["flying"].as_bool().unwrap_or(false) {
            let r = track * 1.5;
            circle(pad + r + p * (inner - 2.0 * r), mid, r, TEXT, 1.0);
        }
    }
}

/// A bar `w` long and `h` thick with round ends, from `x`, centred on `y`.
fn line_round(x: f32, y: f32, w: f32, h: f32, colour: i32, alpha: f32) {
    let r = h / 2.0;
    line(x + r, y, x + (w - r).max(r), y, h, colour, alpha);
}

widget!(draw);
