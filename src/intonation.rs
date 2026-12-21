//! How Pano's pitch moves at the end of a sentence: a yes/no question rises, as people say them.
//! Kokoro reads "?" but barely changes its pitch for it, so the rise is put into the pitch curve
//! the model predicts, before the sound is made from it (kokoro.rs `Trace::pitch`): the model
//! then makes the voice at that pitch itself, so the sound keeps its timing, its stop marks and
//! its quality, with nothing added afterwards to click or smear. Only the pitch changes; the words
//! are the ones shown.
//!
//! Rules are per language ([`contour`]); each language adds its own table of rules. English
//! only for now.

/// What a sentence's pitch does at its end.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Contour {
    /// As the model says it.
    Level,
    /// Rises from the last stressed syllable to the end, by this many semitones.
    Rise(f32),
}

/// A yes/no question's rise ("Is it on?"): people rise about 4 to 6 semitones.
const YES_NO: f32 = 4.5;
/// A tag's shorter rise ("That's the one, right?").
const TAG: f32 = 3.5;

/// The language a voice speaks, from its id's first letter (Kokoro's naming: "a" American
/// English, "b" British English, "e" Spanish, "f" French, ...).
pub fn lang_of_voice(voice: &str) -> &'static str {
    match voice.chars().next() {
        Some('a' | 'b') => "en",
        Some('e') => "es",
        Some('f') => "fr",
        Some('h') => "hi",
        Some('i') => "it",
        Some('j') => "ja",
        Some('p') => "pt",
        Some('z') => "zh",
        _ => "en",
    }
}

/// The contour for a sentence in a language ("en", "fr", ...). Languages without rules yet are
/// left as the model says them.
pub fn contour(lang: &str, sentence: &str) -> Contour {
    match lang {
        "en" => english(sentence),
        _ => Contour::Level,
    }
}

/// Words that start a question answered with more than yes or no: these fall, as the model says.
const WH: &[&str] = &["what", "what's", "where", "where's", "when", "when's", "why", "who", "who's", "whom", "whose", "which", "how", "how's"];
/// Short tags after a comma that turn a statement into a question ("..., right?").
const TAGS: &[&str] = &[
    "right", "okay", "ok", "alright", "all right", "yeah", "yes", "correct", "huh", "eh", "no", "sound good", "sounds good",
    "is that okay", "is that ok", "is that right", "is that alright", "does that work", "got it", "fair",
];
/// Words said before a question that don't change it ("So, is it on?", "And do you...").
const LEAD_INS: &[&str] = &["so", "and", "but", "okay", "ok", "well", "now", "then", "also", "oh", "hey", "alright", "right", "um", "uh", "plus"];

fn english(sentence: &str) -> Contour {
    let s = sentence.trim().trim_end_matches(['"', '\'', ')', '\u{201d}', '\u{2019}']).trim_end();
    if !s.ends_with('?') {
        return Contour::Level;
    }
    let lower = s.to_lowercase().replace('\u{2019}', "'");
    // Clauses, split at commas, colons and dashes; words without their punctuation.
    let clauses: Vec<Vec<String>> = lower
        .split([',', ';', ':', '\u{2014}', '\u{2013}'])
        .map(|c| c.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_string()).filter(|w| !w.is_empty()).collect())
        .filter(|c: &Vec<String>| !c.is_empty())
        .collect();
    let Some(last) = clauses.last() else { return Contour::Level };
    // A tag after a statement: "That's the one, right?"
    if clauses.len() > 1 && TAGS.contains(&last.join(" ").as_str()) {
        return Contour::Rise(TAG);
    }
    // A choice ("Gemini, Claude, or OpenAI?", "Is it on or off?") falls on its last item.
    if clauses.iter().flatten().any(|w| w == "or") {
        return Contour::Level;
    }
    // Skip what comes before the question itself: a name or "so" with a comma ("Jordan, is
    // it...", "So, do you..."), and "so", "and" without one.
    let start = clauses.iter().enumerate().position(|(i, c)| c.len() > 2 || i + 1 == clauses.len()).unwrap_or(0);
    let mut words: Vec<&str> = clauses[start..].iter().flatten().map(|w| w.as_str()).collect();
    while words.len() > 1 && LEAD_INS.contains(&words[0]) {
        words.remove(0);
    }
    let Some(first) = words.first() else { return Contour::Level };
    if WH.contains(first) {
        return Contour::Level;
    }
    // Anything else is a yes/no question: a verb like "is", "do" or "can" first ("Is it on?"),
    // one left out ("Want me to open it?"), or a statement said as a question ("You want the
    // British voice?"). All rise.
    Contour::Rise(YES_NO)
}

/// Below this the model's pitch counts as unvoiced (the sound source uses 10 Hz).
const VOICED: f32 = 30.0;

/// How far into the stretch up to the peak the rise is complete: the voice gets quieter as a
/// word ends, so the height is reached while it's still heard.
const FULL_AT: f32 = 0.75;

/// Bends a pitch curve (Hz, any rate): from the pitch at `from`, it rises `semitones` on the way
/// to `peak`, gently at first and steeper towards the end, in place of the model's own movement
/// there (which usually falls). From `peak` to `to` it holds that height, following the model's
/// own fade-out relative to where it was at the peak. Unvoiced points are left alone, and nothing
/// before `from` moves, so it joins without a step.
pub fn bend(f0: &mut [f32], from: usize, peak: usize, to: usize, semitones: f32) {
    let to = to.min(f0.len());
    let peak = peak.clamp(from + 1, to.max(from + 1));
    if from + 2 >= to {
        return;
    }
    let Some(base) = f0[from..to].iter().copied().find(|&v| v > VOICED) else { return };
    let Some(at_peak) = f0[from..peak].iter().copied().rfind(|&v| v > VOICED) else { return };
    let top = base * (semitones / 12.0).exp2();
    let span = ((peak - from) as f32 * FULL_AT).max(1.0);
    for (k, v) in f0[from..to].iter_mut().enumerate() {
        if *v <= VOICED {
            continue;
        }
        *v = if from + k < peak {
            let x = (k as f32 / span).min(1.0);
            base * (semitones / 12.0 * x * x).exp2()
        } else {
            top * (*v / at_peak).min(1.0)
        };
    }
}

/// Applies a contour to the model's pitch curve for phonemes `chars` (each with a length in
/// `durs[1..]`; `durs[0]` and the last are the quiet at each end).
pub fn apply(contour: Contour, chars: &[char], f0: &mut [f32], loud: &[f32], durs: &[usize]) {
    let Contour::Rise(semitones) = contour else { return };
    if let Some((from, peak, to)) = stretch(chars, f0, loud, durs) {
        bend(f0, from, peak, to, semitones);
    }
}

/// The shortest rise, in pitch points (80 a second): a rise over one short word isn't heard, so
/// a short last syllable takes the rise from a little earlier ("did that work?").
const MIN_RISE: usize = 16;

/// How far the model's loudness (its own log scale) may fall from the stretch's loudest before the
/// voice counts as fading: measured on Kokoro, about where a pitch tracker stops hearing the voice
/// is a fall of 2 to 3.
const LOUD_DROP: f32 = 1.5;

/// Voiced consonants that carry the pitch on after a vowel ("on", "work", "all").
fn sonorant(c: char) -> bool {
    "lmnŋɹɾwjɫ".contains(c)
}

/// Where a rise goes, in pitch points (two a frame): from the last stressed vowel (at least
/// [`MIN_RISE`] before the peak, within the last clause), up to the peak, held to the last voiced
/// point of the last word (the "?" after it gets frames of its own, mostly silent). The peak is
/// halfway through the voiced consonants after the last vowel ("on", "work"), or the vowel's end
/// if none, or sooner where the voice fades (`loud`, the model's loudness curve beside `f0`): the
/// loud part that carries the pitch.
pub fn stretch(chars: &[char], f0: &[f32], loud: &[f32], durs: &[usize]) -> Option<(usize, usize, usize)> {
    if durs.len() != chars.len() + 2 {
        return None;
    }
    let mut starts = Vec::with_capacity(chars.len() + 1);
    let mut t = durs[0];
    for d in &durs[1..=chars.len()] {
        starts.push(2 * t);
        t += d;
    }
    starts.push(2 * t);
    let last_letter = chars.iter().rposition(|c| c.is_alphabetic())?;
    let head = &chars[..last_letter];
    let stress = head.iter().rposition(|&c| c == '\u{2c8}').or_else(|| head.iter().rposition(|&c| c == '\u{2cc}'));
    let mut from = match stress {
        Some(i) => starts[i + 1],
        // No stress marked: the last word.
        None => starts[head.iter().rposition(|&c| c == ' ').map_or(0, |i| i + 1)],
    };
    let end = starts[last_letter + 1].min(f0.len());
    let last_voiced = (from..end).rev().find(|&i| f0[i] > VOICED)?;
    let peak = match chars[..=last_letter].iter().rposition(|&c| crate::voices::is_vowel(c)) {
        Some(v) => {
            let run = chars[v + 1..=last_letter].iter().take_while(|&&c| sonorant(c) || c == '\u{2d0}').count();
            (starts[v + 1] + starts[v + 1 + run]) / 2
        }
        None => end,
    }
    .min(last_voiced + 1);
    // Sooner if the voice fades before then (a final "t" often makes the vowel before it
    // creaky): the last point still within LOUD_DROP of the loudest part of the stretch.
    let peak = match loud.get(from..peak).filter(|l| l.len() > 2) {
        Some(l) => {
            let top = l.iter().copied().fold(f32::MIN, f32::max);
            from + l.iter().rposition(|&v| v >= top - LOUD_DROP).map_or(l.len(), |i| (i + 1).max(2))
        }
        None => peak,
    };
    // The clause the rise stays in: after the last comma or other pause.
    let clause = chars[..last_letter].iter().rposition(|c| ",;:\u{2014}.!?".contains(*c)).map_or(starts[0], |i| starts[i + 1]);
    if peak.saturating_sub(from) < MIN_RISE {
        from = from.min(peak.saturating_sub(MIN_RISE).max(clause));
    }
    Some((from, peak, last_voiced + 1))
}

/// A pitch tracker (YIN) for checking the sound: the pitch in Hz every `hop` samples, 0 where
/// unvoiced.
#[cfg(test)]
pub fn track(x: &[f32], rate: f32, hop: usize) -> Vec<f32> {
    let w = (rate * 0.03) as usize;
    let (min_tau, max_tau) = ((rate / 500.0) as usize, (rate / 65.0) as usize);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Contour {
        contour("en", s)
    }

    #[test]
    fn yes_no_questions_rise() {
        for s in [
            "Is it on?",
            "Do you want the British voice?",
            "Can you hear me?",
            "Should I open Chrome?",
            "Isn't it on?",
            "Don't you want it?",
            "So, is it on?",
            "So is it on?",
            "And did that work?",
            "Okay, do you want me to keep going?",
            "Jordan, is that the one you meant?",
            "So, Jordan, do you want it louder?",
            "Jordan, want me to get better at Chrome and your other apps?",
            "You want the British voice?",
            "Anything else?",
            "\u{201c}Is it on?\u{201d}",
        ] {
            assert_eq!(c(s), Contour::Rise(YES_NO), "{s}");
        }
    }

    #[test]
    fn other_questions_and_statements_stay() {
        for s in [
            "What can I help you with?",
            "Where should I put it?",
            "Which profile should I use?",
            "How's it going?",
            "Jordan, what do you want to open?",
            "So, why did it stop?",
            "And who's that?",
            "It's going well, thanks for asking.",
            "Sure, I opened Spotify.",
            "Done!",
            "Is it on.",
            // Choices fall on the last.
            "Gemini, Claude, or OpenAI?",
            "Do you want Gemini, Claude, or OpenAI?",
            "Is it on or off?",
        ] {
            assert_eq!(c(s), Contour::Level, "{s}");
        }
        assert_eq!(contour("fr", "Est-ce que c'est allumé?"), Contour::Level);
    }

    #[test]
    fn tags_rise_on_the_tag() {
        for s in ["That's the one, right?", "I'll close it, okay?", "We're done, is that okay?", "It works now, yeah?"] {
            assert_eq!(c(s), Contour::Rise(TAG), "{s}");
        }
    }

    #[test]
    fn voices_know_their_language() {
        assert_eq!(lang_of_voice("af_heart"), "en");
        assert_eq!(lang_of_voice("bm_fable"), "en");
        assert_eq!(lang_of_voice("ff_siwis"), "fr");
    }

    /// A voiced sound with a harmonic at every multiple of `f0` (per 24 kHz sample).
    fn voiced(f0: &[f32]) -> Vec<f32> {
        let mut phase = 0f64;
        f0.iter()
            .map(|&f| {
                phase += f as f64 / 24_000.0;
                let p = phase * std::f64::consts::TAU;
                ((1..=8).map(|h| (p * h as f64).sin() / h as f64).sum::<f64>() * 0.2) as f32
            })
            .collect()
    }

    fn semis(a: f32, b: f32) -> f32 {
        12.0 * (b / a).log2()
    }

    fn median(mut v: Vec<f32>) -> f32 {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    }

    #[test]
    fn tracker_finds_a_known_pitch() {
        for hz in [110.0f32, 200.0, 310.0] {
            let p = track(&voiced(&vec![hz; 12_000]), 24_000.0, 240);
            let m = median(p.into_iter().filter(|&v| v > 0.0).collect());
            assert!(semis(hz, m).abs() < 0.1, "{hz} Hz tracked as {m}");
        }
    }

    /// The bend on a pitch curve that falls the way the model's does at the end of a sentence:
    /// the end comes out 4.5 semitones over the start of the stretch, the sound made from it is
    /// as long as before, and it has no jumps.
    #[test]
    fn bend_rises_smoothly_to_its_height() {
        // 1.2 s at 2 points a frame (80 a second): 210 Hz falling to 170 Hz over the last half.
        let n = 96;
        let mut f0: Vec<f32> = (0..n).map(|i| if i < 48 { 210.0 } else { 210.0 - 40.0 * (i - 48) as f32 / 47.0 }).collect();
        let flat = f0.clone();
        let t = std::time::Instant::now();
        bend(&mut f0, 60, 88, n, YES_NO);
        let cost = t.elapsed();
        assert!(cost.as_micros() < 1_000, "{cost:?}");
        assert_eq!(&f0[..60], &flat[..60]);
        let top = f0[60..].iter().copied().fold(0.0, f32::max);
        assert!((semis(f0[60], top) - YES_NO).abs() < 0.05, "{}", semis(f0[60], top));
        // After the peak it follows the model's own fade, without a step.
        assert!(semis(f0[60], f0[n - 1]) > YES_NO - 1.0);
        // Smooth: no step bigger than a semitone between points.
        assert!(f0.windows(2).all(|w| semis(w[0], w[1]).abs() < 1.0));
        // As sound: the same length, the rise heard, no clicks.
        let per_sample = |c: &[f32]| -> Vec<f32> { (0..c.len() * 300).map(|i| c[i / 300]).collect() };
        let (before, after) = (voiced(&per_sample(&flat)), voiced(&per_sample(&f0)));
        assert_eq!(before.len(), after.len());
        let jump = after.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        let jump_before = before.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        assert!(jump < jump_before * 1.6, "{jump} vs {jump_before}");
        let p = track(&after, 24_000.0, 240);
        let start = median(p[60 * 300 / 240..60 * 300 / 240 + 4].to_vec());
        let end = median(p[p.len() - 4..].to_vec());
        let rise = semis(start, end);
        assert!((3.0..=5.5).contains(&rise), "heard a rise of {rise:.2} semitones");
    }

    #[test]
    fn applies_from_the_last_stress() {
        // "ɪz ɪt ˈɔn?": quiet 4 frames, each phoneme `d` frames, the end 3.
        let chars: Vec<char> = "ɪz ɪt ˈɔn?".chars().collect();
        let durs = |d: usize| -> Vec<usize> { std::iter::once(4).chain(std::iter::repeat_n(d, chars.len())).chain(std::iter::once(3)).collect() };
        let curve = |durs: &[usize]| -> Vec<f32> {
            let speech_end = 2 * (durs[..chars.len()].iter().sum::<usize>());
            // The "?" and the end are unvoiced.
            (0..2 * durs.iter().sum::<usize>()).map(|i| if i < speech_end { 200.0 } else { 0.0 }).collect()
        };
        // Long enough: from the stressed vowel, peaking halfway through the "n".
        let d = durs(6);
        let before = curve(&d);
        assert_eq!(stretch(&chars, &before, &before, &d), Some((2 * (4 + 6 * 7), 2 * (4 + 6 * 8) + 6, 2 * (4 + 6 * 9))));
        let mut f0 = before.clone();
        apply(Contour::Rise(YES_NO), &chars, &mut f0, &before, &d);
        let stressed = 2 * (4 + 6 * 7);
        let speech_end = 2 * (4 + 6 * 9);
        assert_eq!(&f0[..stressed + 1], &before[..stressed + 1]);
        assert!((semis(200.0, f0[speech_end - 1]) - YES_NO).abs() < 0.05);
        assert_eq!(&f0[speech_end..], &before[speech_end..]);
        let mut level = before.clone();
        apply(Contour::Level, &chars, &mut level, &before, &d);
        assert_eq!(level, before);
        // Said quickly: the rise starts earlier, so it's long enough to hear.
        let d = durs(2);
        let (from, peak, _) = stretch(&chars, &curve(&d), &curve(&d), &d).unwrap();
        assert_eq!(peak - from, MIN_RISE);
        // Never before the clause: "That's the one, right?" rises on "right" only.
        let chars: Vec<char> = "ðæts ðə wˈʌn, ɹˈIt?".chars().collect();
        let d: Vec<usize> = std::iter::once(4).chain(std::iter::repeat_n(2, chars.len())).chain(std::iter::once(3)).collect();
        let f0 = vec![200.0f32; 2 * d.iter().sum::<usize>()];
        let (from, _, _) = stretch(&chars, &f0, &f0, &d).unwrap();
        assert_eq!(from, 2 * (4 + 2 * 13));
    }
}
