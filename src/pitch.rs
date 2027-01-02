//! A pitch tracker (YIN, de Cheveigné and Kawahara, 2002): for checking Pano's voice
//! (intonation.rs tests) and for the tune someone hums or whistles (song_find/).

/// The pitch in Hz every `hop` samples between `low` and `high` Hz, 0 where unvoiced.
pub fn track(x: &[f32], rate: f32, hop: usize, low: f32, high: f32) -> Vec<f32> {
    let w = (rate * 0.03) as usize;
    let (min_tau, max_tau) = (((rate / high) as usize).max(2), (rate / low) as usize);
    let mut out = vec![];
    let mut at = 0;
    while at + w + max_tau + 1 < x.len() {
        let mut d = vec![0f32; max_tau + 2];
        for (tau, dv) in d.iter_mut().enumerate().skip(1) {
            *dv = (0..w).map(|j| (x[at + j] - x[at + j + tau]).powi(2)).sum();
        }
        let energy: f32 = x[at..at + w].iter().map(|v| v * v).sum::<f32>() / w as f32;
        let mut cm = vec![1f32; d.len()];
        let mut run = 0.0;
        for tau in 1..d.len() {
            run += d[tau];
            cm[tau] = if run > 0.0 { d[tau] * tau as f32 / run } else { 1.0 };
        }
        let mut found = 0.0;
        if energy > 1e-6 {
            // The deepest dip, then the shortest period nearly as deep: a dip at twice the period
            // (an octave too low) is often a little deeper in a breathy voice.
            let best = (min_tau..max_tau).map(|t| cm[t]).fold(1.0, f32::min);
            if best < 0.45 {
                let mut tau = (min_tau..max_tau).find(|&t| cm[t] < best + 0.1 && cm[t] <= cm[t - 1] && cm[t] <= cm[t + 1]).unwrap_or(min_tau);
                while tau + 1 < max_tau && cm[tau + 1] < cm[tau] {
                    tau += 1;
                }
                let (a, b, c) = (cm[tau - 1], cm[tau], cm[tau + 1]);
                let den = a - 2.0 * b + c;
                let shift = if den.abs() > 1e-9 { 0.5 * (a - c) / den } else { 0.0 };
                found = rate / (tau as f32 + shift);
            }
        }
        out.push(found);
        at += hop;
    }
    out
}
