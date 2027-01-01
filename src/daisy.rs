//! The easter egg: "Pano, sing me a song" sings the chorus of "Daisy Bell" (Harry Dacre, 1892,
//! public domain) in an old formant "computer voice", the nod to the first song sung by computer
//! speech synthesis at Bell Labs. "Talk like an old computer" uses the same voice for every reply
//! until the conversation ends.
//!
//! A small Klatt-style formant synthesizer: a buzz at the pitch (or hiss for "s", "f", "sh"),
//! shaped by three resonances per sound, gliding from one sound to the next. No model and no
//! download: nothing runs until it's asked for.

use std::f32::consts::PI;

const RATE: f32 = 24_000.0;

#[derive(Clone, Copy)]
enum Kind {
    Vowel,
    /// Glides from the first set of resonances to the second (diphthongs).
    Glide([f32; 3]),
    Nasal,
    Liquid,
    /// Hiss at a frequency, voiced or not, and how loud.
    Fric { voiced: bool, at: f32, amp: f32 },
    /// A closure, then a burst at a frequency.
    Stop { voiced: bool, at: f32 },
    /// "ch" and "j": a stop then a hiss.
    Affricate { voiced: bool },
    /// "h": breath through the next vowel's shape.
    Breath,
    Pause,
}

#[derive(Clone, Copy)]
struct Ph {
    kind: Kind,
    f: [f32; 3],
    ms: f32,
}

fn ph(c: char) -> Option<Ph> {
    use Kind::*;
    let v = |f1, f2, f3, ms| Ph { kind: Vowel, f: [f1, f2, f3], ms };
    let g = |a: [f32; 3], b: [f32; 3], ms| Ph { kind: Glide(b), f: a, ms };
    let fr = |voiced, at, amp, ms| Ph { kind: Fric { voiced, at, amp }, f: [400.0, 1600.0, 2600.0], ms };
    let st = |voiced, at, f2| Ph { kind: Stop { voiced, at }, f: [300.0, f2, 2600.0], ms: 70.0 };
    Some(match c {
        'i' => v(270.0, 2290.0, 3010.0, 120.0),
        'ɪ' | 'ɨ' => v(390.0, 1990.0, 2550.0, 90.0),
        'ɛ' | 'e' => v(530.0, 1840.0, 2480.0, 100.0),
        'æ' | 'a' => v(660.0, 1720.0, 2410.0, 120.0),
        'ɑ' | 'ɒ' => v(730.0, 1090.0, 2440.0, 120.0),
        'ɔ' | 'o' => v(570.0, 840.0, 2410.0, 120.0),
        'ʊ' => v(440.0, 1020.0, 2240.0, 90.0),
        'u' => v(300.0, 870.0, 2240.0, 120.0),
        'ʌ' | 'ɐ' => v(640.0, 1190.0, 2390.0, 90.0),
        'ə' | 'ᵊ' => v(500.0, 1500.0, 2500.0, 70.0),
        'ɚ' | 'ɜ' | 'ɝ' => v(490.0, 1350.0, 1690.0, 120.0),
        'A' => g([480.0, 2000.0, 2600.0], [300.0, 2300.0, 3000.0], 150.0),
        'I' => g([730.0, 1090.0, 2440.0], [320.0, 2200.0, 2900.0], 170.0),
        'O' | 'Q' => g([500.0, 1000.0, 2400.0], [350.0, 800.0, 2300.0], 150.0),
        'W' => g([730.0, 1090.0, 2440.0], [400.0, 900.0, 2300.0], 170.0),
        'Y' => g([570.0, 840.0, 2410.0], [300.0, 2200.0, 2900.0], 170.0),
        'm' => Ph { kind: Nasal, f: [280.0, 900.0, 2200.0], ms: 70.0 },
        'n' => Ph { kind: Nasal, f: [280.0, 1700.0, 2600.0], ms: 60.0 },
        'ŋ' => Ph { kind: Nasal, f: [280.0, 2300.0, 2750.0], ms: 70.0 },
        'l' => Ph { kind: Liquid, f: [360.0, 1300.0, 2900.0], ms: 60.0 },
        'ɹ' | 'r' => Ph { kind: Liquid, f: [310.0, 1060.0, 1380.0], ms: 60.0 },
        'w' => Ph { kind: Liquid, f: [290.0, 610.0, 2150.0], ms: 50.0 },
        'j' => Ph { kind: Liquid, f: [260.0, 2070.0, 3020.0], ms: 50.0 },
        's' => fr(false, 5500.0, 0.5, 100.0),
        'z' => fr(true, 5500.0, 0.35, 80.0),
        'ʃ' => fr(false, 2800.0, 0.6, 100.0),
        'ʒ' => fr(true, 2800.0, 0.4, 80.0),
        'f' => fr(false, 4500.0, 0.2, 90.0),
        'v' => fr(true, 4500.0, 0.15, 70.0),
        'θ' => fr(false, 5000.0, 0.15, 90.0),
        'ð' => fr(true, 5000.0, 0.12, 50.0),
        'h' => Ph { kind: Breath, f: [500.0, 1500.0, 2500.0], ms: 60.0 },
        'p' => st(false, 900.0, 900.0),
        'b' => st(true, 900.0, 900.0),
        't' | 'T' => st(false, 4000.0, 1700.0),
        'd' | 'ɾ' => st(true, 3500.0, 1700.0),
        'k' => st(false, 2000.0, 2000.0),
        'ɡ' | 'g' => st(true, 2000.0, 2000.0),
        'ʔ' => Ph { kind: Pause, f: [500.0, 1500.0, 2500.0], ms: 50.0 },
        'ʧ' => Ph { kind: Affricate { voiced: false }, f: [300.0, 1800.0, 2600.0], ms: 120.0 },
        'ʤ' => Ph { kind: Affricate { voiced: true }, f: [300.0, 1800.0, 2600.0], ms: 110.0 },
        ' ' => Ph { kind: Pause, f: [500.0, 1500.0, 2500.0], ms: 30.0 },
        ',' | ';' | ':' | '—' => Ph { kind: Pause, f: [500.0, 1500.0, 2500.0], ms: 220.0 },
        '.' | '!' | '?' | '…' => Ph { kind: Pause, f: [500.0, 1500.0, 2500.0], ms: 380.0 },
        _ => return None,
    })
}

/// A two-pole resonator (Klatt 1980).
#[derive(Default, Clone, Copy)]
struct Reso {
    y1: f32,
    y2: f32,
}

impl Reso {
    fn run(&mut self, x: f32, f: f32, bw: f32) -> f32 {
        let c = -(-2.0 * PI * bw / RATE).exp();
        let b = 2.0 * (-PI * bw / RATE).exp() * (2.0 * PI * f / RATE).cos();
        let a = 1.0 - b - c;
        let y = a * x + b * self.y1 + c * self.y2;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// What the synthesizer is asked for at one moment.
#[derive(Clone, Copy)]
struct Target {
    f: [f32; 3],
    /// Buzz, hiss and breath loudness.
    voice: f32,
    hiss: f32,
    hiss_at: f32,
    breath: f32,
}

struct Synth {
    cur: Target,
    phase: f32,
    glottis: Reso,
    formants: [Reso; 4],
    hiss: Reso,
    noise: u32,
    out: Vec<f32>,
}

impl Synth {
    fn new() -> Synth {
        Synth {
            cur: Target { f: [500.0, 1500.0, 2500.0], voice: 0.0, hiss: 0.0, hiss_at: 4000.0, breath: 0.0 },
            phase: 0.0,
            glottis: Reso::default(),
            formants: [Reso::default(); 4],
            hiss: Reso::default(),
            noise: 0x2545_f491,
            out: vec![],
        }
    }

    fn rand(&mut self) -> f32 {
        self.noise ^= self.noise << 13;
        self.noise ^= self.noise >> 17;
        self.noise ^= self.noise << 5;
        (self.noise as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// `ms` of sound gliding toward `to` (`to2` at the end for diphthongs), at `pitch(t)` Hz.
    fn run(&mut self, ms: f32, to: Target, to2: Option<[f32; 3]>, pitch: &dyn Fn(f32) -> f32) {
        let n = (ms / 1000.0 * RATE) as usize;
        // Resonances glide over about 25 ms; loudness over about 8 ms.
        let (kf, ka) = (1.0 - (-1.0 / (0.025 * RATE)).exp(), 1.0 - (-1.0 / (0.008 * RATE)).exp());
        for i in 0..n {
            let frac = i as f32 / n.max(1) as f32;
            let goal = match to2 {
                Some(b) => std::array::from_fn(|k| to.f[k] + (b[k] - to.f[k]) * frac),
                None => to.f,
            };
            for k in 0..3 {
                self.cur.f[k] += (goal[k] - self.cur.f[k]) * kf;
            }
            self.cur.voice += (to.voice - self.cur.voice) * ka;
            self.cur.hiss += (to.hiss - self.cur.hiss) * ka;
            self.cur.breath += (to.breath - self.cur.breath) * ka;
            self.cur.hiss_at = to.hiss_at;
            let f0 = pitch(self.out.len() as f32 / RATE);
            self.phase += f0 / RATE;
            // One pulse a period, smoothed into a glottal buzz.
            let pulse = if self.phase >= 1.0 {
                self.phase -= 1.0;
                1.0
            } else {
                0.0
            };
            let buzz = self.glottis.run(pulse, 0.0, 100.0) * 40.0;
            let noise = self.rand();
            let mut x = buzz * self.cur.voice + noise * self.cur.breath * 0.3;
            let [f1, f2, f3] = self.cur.f;
            x = self.formants[0].run(x, f1, 60.0);
            x = self.formants[1].run(x, f2, 90.0);
            x = self.formants[2].run(x, f3, 150.0);
            x = self.formants[3].run(x, 3500.0, 250.0);
            let h = self.hiss.run(noise, self.cur.hiss_at, self.cur.hiss_at * 0.25) * self.cur.hiss;
            self.out.push(x * 0.25 + h * 0.5);
        }
    }

    /// Says phonemes. `pitch` gives the pitch at a time; `scale` stretches every sound.
    fn say(&mut self, ps: &[Ph], scale: f32, pitch: &dyn Fn(f32) -> f32) {
        for (i, p) in ps.iter().enumerate() {
            let next_f = ps.get(i + 1).map(|n| n.f).unwrap_or(p.f);
            let ms = p.ms * scale;
            let t = |voice, hiss, hiss_at, breath, f| Target { f, voice, hiss, hiss_at, breath };
            match p.kind {
                Kind::Vowel => self.run(ms, t(1.0, 0.0, 4000.0, 0.0, p.f), None, pitch),
                Kind::Glide(b) => self.run(ms, t(1.0, 0.0, 4000.0, 0.0, p.f), Some(b), pitch),
                Kind::Nasal => self.run(ms, t(0.45, 0.0, 4000.0, 0.0, p.f), None, pitch),
                Kind::Liquid => self.run(ms, t(0.7, 0.0, 4000.0, 0.0, p.f), None, pitch),
                Kind::Fric { voiced, at, amp } => self.run(ms, t(if voiced { 0.4 } else { 0.0 }, amp, at, 0.0, p.f), None, pitch),
                Kind::Breath => self.run(ms, t(0.0, 0.0, 4000.0, 1.0, next_f), None, pitch),
                Kind::Stop { voiced, at } => {
                    self.run(ms * 0.6, t(if voiced { 0.15 } else { 0.0 }, 0.0, at, 0.0, [250.0, p.f[1], p.f[2]]), None, pitch);
                    self.run(ms * 0.2, t(0.0, 0.5, at, 0.0, p.f), None, pitch);
                    self.run(ms * 0.2, t(if voiced { 0.6 } else { 0.0 }, 0.0, at, if voiced { 0.0 } else { 0.6 }, next_f), None, pitch);
                }
                Kind::Affricate { voiced } => {
                    self.run(ms * 0.4, t(if voiced { 0.15 } else { 0.0 }, 0.0, 2800.0, 0.0, p.f), None, pitch);
                    self.run(ms * 0.6, t(if voiced { 0.4 } else { 0.0 }, 0.6, 2800.0, 0.0, p.f), None, pitch);
                }
                Kind::Pause => self.run(ms, t(0.0, 0.0, 4000.0, 0.0, self.cur.f), None, pitch),
            }
        }
    }
}

fn phonemes(ps: &str) -> Vec<Ph> {
    ps.chars().filter_map(ph).collect()
}

/// Says misaki phonemes in the old computer voice, with the sentence's end as `contour` gives it
/// (intonation.rs, as Pano's own voice): a low pitch that falls over the sentence, a lift on each
/// stressed syllable, as the Voder's operator played them with a foot pedal, a rise at the end of
/// a yes/no question, a fall at the end of a statement, and higher throughout when it exclaims.
/// 24 kHz.
pub fn speak(ps: &str, contour: crate::intonation::Contour) -> Vec<f32> {
    let mut s = Synth::new();
    // Each sound with its lift in semitones: stressed vowels only (ˈ main, ˌ secondary).
    let mut list: Vec<(Ph, Option<f32>)> = Vec::new();
    let mut stress = 0.0f32;
    for c in ps.chars() {
        match c {
            'ˈ' => stress = MAIN_LIFT,
            'ˌ' => stress = SECOND_LIFT,
            _ => {
                if let Some(p) = ph(c) {
                    let vowel = matches!(p.kind, Kind::Vowel | Kind::Glide(_));
                    list.push((p, vowel.then_some(stress)));
                    if vowel {
                        stress = 0.0;
                    }
                }
            }
        }
    }
    let total: f32 = list.iter().map(|(p, _)| p.ms).sum::<f32>() / 1000.0;
    let exclaims = ps.contains('!');
    let (base, lift) = if exclaims { (132.0, 1.5) } else { (118.0, 1.0) };
    // Where each vowel's middle falls, with its lift: the pitch moves smoothly between them.
    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut at = 0.0f32;
    let mut last_stress = None;
    for (p, l) in &list {
        if let Some(l) = l {
            points.push((at + p.ms / 2000.0, l * lift));
            if *l >= MAIN_LIFT {
                last_stress = Some(at);
            }
        }
        at += p.ms / 1000.0;
    }
    // The end: from the last stressed syllable, up for a yes/no question, else down a little.
    let end_from = last_stress.unwrap_or(total * 0.7);
    let end_by = match contour {
        crate::intonation::Contour::Rise(st) => st,
        crate::intonation::Contour::Level | crate::intonation::Contour::Fall(_) => -END_FALL,
    };
    let lift_at = move |t: f32| -> f32 {
        match points.iter().position(|&(pt, _)| pt > t) {
            None => points.last().map_or(0.0, |p| p.1),
            Some(0) => points[0].1,
            Some(i) => {
                let ((t0, a), (t1, b)) = (points[i - 1], points[i]);
                a + (b - a) * ((t - t0) / (t1 - t0).max(1e-3))
            }
        }
    };
    let pitch = move |t: f32| {
        let fall = base - 14.0 * (t / total.max(0.5)).min(1.0);
        let end = if t > end_from { end_by * ((t - end_from) / (total - end_from).max(0.05)).min(1.0) } else { 0.0 };
        fall * 2f32.powf((lift_at(t) + end) / 12.0)
    };
    let sounds: Vec<Ph> = list.iter().map(|(p, _)| *p).collect();
    s.say(&sounds, 1.0, &pitch);
    s.run(60.0, Target { f: [500.0, 1500.0, 2500.0], voice: 0.0, hiss: 0.0, hiss_at: 4000.0, breath: 0.0 }, None, &|_| 100.0);
    s.out
}

/// Semitones a stressed syllable is lifted: main stress, and secondary.
const MAIN_LIFT: f32 = 2.5;
const SECOND_LIFT: f32 = 1.2;
/// Semitones a statement falls over its last stretch.
const END_FALL: f32 = 2.0;

/// The chorus, a syllable at a time: (phonemes, note as a MIDI number, length in beats). The tune
/// from the 1892 song in G major, 3/4, sung an octave down; 0 is a rest.
const SONG: &[(&str, i32, f32)] = &[
    ("dˈA", 74, 3.0), ("zi", 71, 3.0), ("dˈA", 67, 3.0), ("zi", 62, 3.0),
    ("ɡɪv", 64, 1.0), ("mi", 66, 1.0), ("jɔɹ", 67, 1.0), ("ˈæn", 64, 2.0), ("sɚ", 67, 1.0), ("dˈu", 62, 5.0), ("", 0, 1.0),
    ("ˈIm", 69, 3.0), ("hˈæf", 74, 3.0), ("kɹˈA", 71, 3.0), ("zi", 67, 3.0),
    ("ˈɔl", 64, 1.0), ("fɔɹ", 66, 1.0), ("ðə", 67, 1.0), ("lˈʌv", 69, 2.0), ("ʌv", 71, 1.0), ("jˈu", 69, 4.0), ("", 0, 1.0),
    ("ɪt", 71, 1.0), ("wˈOnt", 72, 1.0), ("bi", 71, 1.0), ("ə", 69, 1.0), ("stˈI", 74, 2.0), ("lɪʃ", 71, 1.0), ("mˈɛɹ", 69, 1.0), ("ɪʤ", 67, 4.0),
    ("ˈI", 69, 1.0), ("kˈænt", 71, 2.0), ("ə", 67, 1.0), ("fˈɔɹd", 64, 2.0), ("ə", 67, 1.0), ("kˈɛɹ", 64, 1.0), ("ɪʤ", 62, 3.0), ("", 0, 1.0),
    ("bʌt", 62, 1.0), ("jul", 67, 2.0), ("lʊk", 71, 1.0), ("swˈit", 69, 2.0), ("", 0, 1.0),
    ("əp", 67, 2.0), ("ˈɑn", 71, 1.0), ("ðə", 69, 1.0), ("sˈit", 71, 1.0), ("ʌv", 72, 1.0),
    ("ə", 74, 1.0), ("bˈI", 71, 1.0), ("sɪ", 67, 1.0), ("kəl", 69, 2.0), ("bˈɪlt", 62, 1.0), ("fɔɹ", 67, 1.0), ("tˈu", 67, 4.0),
];

/// The words, a line at a time, for the bar.
pub const LYRICS: &[&str] = &[
    "Daisy, Daisy, give me your answer, do.",
    "I'm half crazy, all for the love of you.",
    "It won't be a stylish marriage, I can't afford a carriage,",
    "But you'll look sweet upon the seat of a bicycle built for two.",
];

/// Seconds a beat.
const BEAT: f32 = 0.42;

/// Sings the chorus: each vowel held at its note's pitch for the note's length, consonants
/// short, a little vibrato on long notes. 24 kHz, with where each lyric line starts (seconds).
pub fn sing() -> (Vec<f32>, Vec<f32>) {
    let mut s = Synth::new();
    let mut line_starts = vec![0.0];
    // Lines end after these syllables (indexes into SONG).
    let line_ends = [10usize, 21, 37];
    for (i, &(ps, note, beats)) in SONG.iter().enumerate() {
        let len = beats * BEAT * 1000.0;
        let start = s.out.len() as f32 / RATE;
        if note == 0 {
            s.run(len, Target { f: s.cur.f, voice: 0.0, hiss: 0.0, hiss_at: 4000.0, breath: 0.0 }, None, &|_| 100.0);
        } else {
            let hz = 440.0 * 2f32.powf((note - 12 - 69) as f32 / 12.0);
            let vib = len > 600.0;
            let pitch = move |t: f32| {
                let into = t - start;
                // Vibrato eases in after a quarter second.
                let depth = if vib { 0.012 * ((into - 0.25) / 0.3).clamp(0.0, 1.0) } else { 0.0 };
                hz * (1.0 + depth * (2.0 * PI * 5.5 * into).sin())
            };
            let list = phonemes(ps);
            // Consonants keep their length; the vowels share what's left of the note.
            let cons: f32 = list.iter().filter(|p| !matches!(p.kind, Kind::Vowel | Kind::Glide(_))).map(|p| p.ms * 0.8).sum();
            let vowels: f32 = list.iter().filter(|p| matches!(p.kind, Kind::Vowel | Kind::Glide(_))).map(|p| p.ms).sum();
            let stretch = ((len - cons).max(vowels) / vowels.max(1.0)).max(1.0);
            for p in &list {
                let scale = if matches!(p.kind, Kind::Vowel | Kind::Glide(_)) { stretch } else { 0.8 };
                s.say(std::slice::from_ref(p), scale, &pitch);
            }
            // Fill out the note exactly, held on the last sound.
            let made = s.out.len() as f32 / RATE - start;
            if made * 1000.0 < len {
                let held = Target { f: s.cur.f, voice: s.cur.voice, hiss: s.cur.hiss, hiss_at: s.cur.hiss_at, breath: 0.0 };
                s.run(len - made * 1000.0, held, None, &pitch);
            }
        }
        if line_ends.contains(&i) {
            line_starts.push(s.out.len() as f32 / RATE);
        }
    }
    s.run(300.0, Target { f: s.cur.f, voice: 0.0, hiss: 0.0, hiss_at: 4000.0, breath: 0.0 }, None, &|_| 100.0);
    (s.out, line_starts)
}

fn norm(text: &str) -> String {
    let t: String = text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .chars()
        .map(|c| if c.is_alphanumeric() || c == ' ' || c == '\'' { c } else { ' ' })
        .collect();
    const FILLER: &[&str] = &["hey", "pano", "panoram", "please", "can", "could", "you", "now", "ok", "okay", "will", "would"];
    t.split_whitespace().filter(|w| !FILLER.contains(w)).collect::<Vec<_>>().join(" ")
}

/// "Sing me a song", "sing Daisy".
pub fn asks_song(text: &str) -> bool {
    const ASKS: &[&str] = &[
        "sing me a song", "sing a song", "sing me something", "sing something", "sing daisy", "sing daisy bell",
        "sing me daisy", "sing me daisy bell", "sing for me", "sing", "sing us a song", "sing me a song pano",
        "sing the daisy song", "sing bicycle built for two", "sing daisy daisy",
    ];
    ASKS.contains(&norm(text).as_str())
}

/// "Daisy, Daisy" (or the song's first line): the easter egg. Pano answers with the next line in
/// the old computer voice, the voice of the first computer to sing it (Bell Labs, 1961), and
/// keeps that voice until the conversation ends.
pub fn is_daisy(text: &str) -> bool {
    let t = norm(text);
    t == "daisy daisy" || t.starts_with("daisy daisy give me your answer")
}

/// What Pano says as it switches voices: the song's next line for "Daisy, Daisy".
pub fn old_voice_line(text: &str, on: bool) -> &'static str {
    if on && is_daisy(text) {
        "I'm half crazy, all for the love of you."
    } else if on {
        "Okay. I'll talk like an old computer until we're done."
    } else {
        "Okay, back to my normal voice."
    }
}

/// "Talk like an old computer": Some(true); "go back to your normal voice": Some(false).
pub fn asks_old_voice(text: &str) -> Option<bool> {
    let t = norm(text);
    const ON: &[&str] = &[
        "talk like an old computer", "speak like an old computer", "sound like an old computer", "use your old computer voice",
        "talk like a robot", "talk like an old robot", "use the old computer voice", "old computer voice", "talk like a computer",
        "talk like an old computer from now on", "be an old computer",
    ];
    const OFF: &[&str] = &[
        "go back to your normal voice", "go back to normal voice", "use your normal voice", "normal voice", "talk normally",
        "talk normal", "back to your normal voice", "your normal voice", "use your own voice", "go back to your voice",
        "stop talking like a computer", "stop talking like an old computer", "stop talking like a robot", "talk like yourself",
    ];
    if ON.contains(&t.as_str()) || is_daisy(text) {
        Some(true)
    } else if OFF.contains(&t.as_str()) {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the song with its note times, to measure its pitch: `cargo test --profile quick daisy::tests::dump -- --ignored`.
    #[test]
    #[ignore]
    fn dump() {
        let (song, _) = sing();
        let dir = std::env::temp_dir();
        let bytes: Vec<u8> = song.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(dir.join("daisy.f32"), bytes).unwrap();
        let notes: Vec<String> = SONG.iter().map(|(_, n, b)| format!("{n} {b}")).collect();
        std::fs::write(dir.join("daisy-notes.txt"), notes.join("\n")).unwrap();
        use crate::intonation::Contour;
        for (name, ps, c) in [("statement", "ɪts ˈɔn.", Contour::Level), ("question", "ɪz ɪt ˈɔn?", Contour::Rise(4.5)), ("exclaim", "ɪts ˈɔn!", Contour::Level)] {
            let b: Vec<u8> = speak(ps, c).iter().flat_map(|x| x.to_le_bytes()).collect();
            std::fs::write(dir.join(format!("old-{name}.f32")), b).unwrap();
        }
    }

    #[test]
    fn sings_the_whole_chorus_in_time() {
        let (audio, lines) = sing();
        let beats: f32 = SONG.iter().map(|s| s.2).sum();
        let want = beats * BEAT + 0.3;
        let got = audio.len() as f32 / RATE;
        assert!((got - want).abs() < 0.2, "{got} s, want {want} s");
        assert_eq!(lines.len(), LYRICS.len());
        assert!(audio.iter().all(|s| s.is_finite()));
        let peak = audio.iter().fold(0f32, |a, &b| a.max(b.abs()));
        assert!(peak > 0.05 && peak < 1.0, "peak {peak}");
        // Every syllable's phonemes are known to the synthesizer.
        for (ps, _, _) in SONG {
            for c in ps.chars().filter(|c| !matches!(c, 'ˈ' | 'ˌ')) {
                assert!(ph(c).is_some(), "{c} in {ps}");
            }
        }
    }

    #[test]
    fn hears_the_requests() {
        assert!(asks_song("Pano, sing me a song."));
        assert!(asks_song("Sing Daisy"));
        assert!(!asks_song("Play a song on Spotify"));
        assert_eq!(asks_old_voice("Talk like an old computer."), Some(true));
        assert_eq!(asks_old_voice("Go back to your normal voice"), Some(false));
        assert_eq!(asks_old_voice("Open my computer"), None);
        // The easter egg: "Daisy, Daisy" turns on the old voice and gets the next line.
        assert_eq!(asks_old_voice("Daisy, Daisy."), Some(true));
        assert_eq!(asks_old_voice("Daisy, Daisy, give me your answer, do."), Some(true));
        assert_eq!(old_voice_line("Daisy Daisy", true), "I'm half crazy, all for the love of you.");
        assert_eq!(asks_old_voice("Daisy"), None);
    }

    #[test]
    fn speaks_any_phonemes() {
        let a = speak("hˈɛloʊ, wˈɜɹld.", crate::intonation::Contour::Level);
        assert!(a.len() > 12_000 && a.iter().all(|s| s.is_finite()));
    }
}
