//! How Pano's pitch, pace and loudness follow what it says (plan part R): the end of a sentence
//! (a yes/no question rises, a wh-question and a statement fall, each item of a list but the last
//! rises), the sentence's tone (brighter for good news, lower and narrower for an apology, slower
//! for a warning) and an emphasis on the word that matters.
//!
//! Kokoro has no emotion input, so all of it goes into what the model predicts before the sound
//! is made from it (kokoro.rs `Trace`): the pitch curve, the loudness curve and each sound's
//! length. The model then makes the voice from those itself, so the sound keeps its timing, its
//! stop marks and its quality, with nothing added afterwards to click or smear. The words are the
//! ones shown.
//!
//! Rules are per language ([`contour`]), one table each: English, Spanish, French, Italian,
//! Portuguese and Hindi share one shape of rules ([`Table`]); Japanese and Chinese, written
//! without spaces, have their own. Where the tone comes from: the kind of line Panoram knows
//! (voice.rs `toned`: a warning, a question before something that can't be undone, a success, an
//! error) and the word the reply marks with `*` or `**`.

/// What a sentence's pitch does at its end.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Contour {
    /// As the model says it.
    #[default]
    Level,
    /// Rises from the last stressed syllable to the end, by this many semitones.
    Rise(f32),
    /// Falls from the last stressed syllable to the end by at least this many semitones: where
    /// the model already falls further, its own fall stays.
    Fall(f32),
}

/// A yes/no question's rise ("Is it on?"): people rise about 4 to 6 semitones.
const YES_NO: f32 = 4.5;
/// A tag's shorter rise ("That's the one, right?").
const TAG: f32 = 3.5;
/// The least fall at the end of a wh-question or a choice ("Where is it?"): Kokoro often leaves
/// a "?" level.
const WH_FALL: f32 = 3.0;
/// The least fall at the end of a statement: Kokoro usually falls further by itself.
const STATEMENT_FALL: f32 = 2.0;
/// The rise at the end of each item of a list but the last ("eggs, milk, and bread").
const LIST_RISE: f32 = 2.5;
/// A Chinese question with 吗: the particle is said a little higher, without bending the
/// syllables' own tones.
const ZH_MA: f32 = 2.5;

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

/// The contour for a sentence in a language ("en", "fr", ...).
pub fn contour(lang: &str, sentence: &str) -> Contour {
    match lang {
        "ja" => japanese(sentence),
        "zh" => chinese(sentence),
        _ => questions(sentence, table(lang)),
    }
}

/// One language's words for its question and list rules.
pub struct Table {
    /// Words that start a question answered with more than yes or no: these fall. An entry of two
    /// words matches the first two ("por qué").
    wh: &'static [&'static str],
    /// A wh-word anywhere makes a wh-question (Hindi puts it before the verb).
    wh_anywhere: bool,
    /// A wh-word last makes a wh-question too ("Tu fais quoi ?").
    wh_last: bool,
    /// Words that make a yes/no question when first, though they're a wh-word elsewhere (Hindi क्या).
    yes_no_first: &'static [&'static str],
    /// Short tags after a comma that turn a statement into a question ("..., right?").
    tags: &'static [&'static str],
    /// Words said before a question that don't change it ("So, is it on?", "And do you...").
    lead_ins: &'static [&'static str],
    /// "or": a choice falls on its last item.
    or: &'static [&'static str],
    /// "and" and "or" before a list's last item.
    and: &'static [&'static str],
    /// A statement's end falls by at least [`STATEMENT_FALL`].
    falls: bool,
}

const EN: Table = Table {
    wh: &["what", "what's", "where", "where's", "when", "when's", "why", "who", "who's", "whom", "whose", "which", "how", "how's"],
    wh_anywhere: false,
    wh_last: false,
    yes_no_first: &[],
    tags: &[
        "right", "okay", "ok", "alright", "all right", "yeah", "yes", "correct", "huh", "eh", "no", "sound good", "sounds good",
        "is that okay", "is that ok", "is that right", "is that alright", "does that work", "got it", "fair",
    ],
    lead_ins: &["so", "and", "but", "okay", "ok", "well", "now", "then", "also", "oh", "hey", "alright", "right", "um", "uh", "plus"],
    or: &["or"],
    and: &["and", "or"],
    falls: true,
};

const ES: Table = Table {
    wh: &["qué", "cuál", "cuáles", "cuándo", "dónde", "adónde", "cómo", "quién", "quiénes", "cuánto", "cuánta", "cuántos", "cuántas", "por qué"],
    wh_anywhere: false,
    wh_last: false,
    yes_no_first: &[],
    tags: &["verdad", "no", "vale", "sí", "de acuerdo", "cierto", "ok"],
    lead_ins: &["y", "pero", "entonces", "bueno", "pues", "oye", "vale", "ok"],
    or: &["o", "u"],
    and: &["y", "e", "o", "u"],
    falls: true,
};

const FR: Table = Table {
    wh: &[
        "que", "qu", "qu'est-ce", "quoi", "qui", "où", "quand", "comment", "pourquoi", "combien", "quel", "quelle", "quels", "quelles", "lequel",
        "laquelle", "lesquels", "lesquelles",
    ],
    wh_anywhere: false,
    wh_last: true,
    yes_no_first: &[],
    tags: &["non", "d'accord", "oui", "hein", "n'est-ce pas", "ok", "c'est ça"],
    lead_ins: &["alors", "et", "mais", "donc", "bon", "ok", "eh bien", "bah"],
    or: &["ou"],
    and: &["et", "ou"],
    falls: true,
};

const IT: Table = Table {
    wh: &["che", "cosa", "cos'è", "chi", "dove", "dov'è", "quando", "come", "com'è", "perché", "quanto", "quanta", "quanti", "quante", "quale", "quali"],
    wh_anywhere: false,
    wh_last: false,
    yes_no_first: &[],
    tags: &["vero", "no", "giusto", "va bene", "ok", "sì"],
    lead_ins: &["e", "ma", "allora", "quindi", "beh", "ok", "senti"],
    or: &["o", "oppure"],
    and: &["e", "ed", "o", "oppure"],
    falls: true,
};

const PT: Table = Table {
    wh: &["que", "o que", "quê", "qual", "quais", "quando", "onde", "aonde", "como", "quem", "quanto", "quanta", "quantos", "quantas", "por que", "porque", "cadê"],
    wh_anywhere: false,
    wh_last: true,
    yes_no_first: &[],
    tags: &["né", "certo", "não", "tá", "ok", "sim", "tudo bem"],
    lead_ins: &["e", "mas", "então", "bem", "bom", "ok", "olha"],
    or: &["ou"],
    and: &["e", "ou"],
    falls: true,
};

const HI: Table = Table {
    wh: &["क्या", "कौन", "कहाँ", "कहां", "कब", "क्यों", "कैसे", "कैसा", "कैसी", "कितना", "कितने", "कितनी", "किस", "किसे", "किसको", "कौनसा", "कौन-सा"],
    wh_anywhere: true,
    wh_last: false,
    yes_no_first: &["क्या"],
    tags: &["ना", "न", "है ना", "ठीक है", "हाँ"],
    lead_ins: &["तो", "और", "लेकिन", "अच्छा"],
    or: &["या"],
    and: &["और", "या"],
    falls: true,
};

fn table(lang: &str) -> &'static Table {
    match lang {
        "es" => &ES,
        "fr" => &FR,
        "it" => &IT,
        "pt" => &PT,
        "hi" => &HI,
        _ => &EN,
    }
}

/// Clauses, split at commas, colons and dashes; words lower case, without their punctuation.
fn clauses_of(s: &str) -> Vec<Vec<String>> {
    s.to_lowercase()
        .replace('\u{2019}', "'")
        .split([',', ';', ':', '\u{2014}', '\u{2013}', '\u{3001}'])
        .map(|c| c.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-').to_string()).filter(|w| !w.is_empty()).collect())
        .filter(|c: &Vec<String>| !c.is_empty())
        .collect()
}

/// The sentence without closing quotes and brackets.
fn trimmed(sentence: &str) -> &str {
    sentence.trim().trim_end_matches(['"', '\'', ')', '\u{201d}', '\u{2019}', '\u{300d}']).trim_end()
}

fn asks(s: &str) -> bool {
    s.ends_with('?') || s.ends_with('\u{ff1f}')
}

/// Whether `w` (with the word after it, `next`) is one of `list`'s words.
fn is_in(list: &[&str], w: &str, next: Option<&str>) -> bool {
    let two = next.map(|n| format!("{w} {n}"));
    let elided = w.split_once('\'').map(|(a, _)| a);
    list.iter().any(|&x| x == w || Some(x) == elided || two.as_deref() == Some(x))
}

fn questions(sentence: &str, t: &Table) -> Contour {
    let statement = if t.falls { Contour::Fall(STATEMENT_FALL) } else { Contour::Level };
    let s = trimmed(sentence);
    if !asks(s) {
        return statement;
    }
    let clauses = clauses_of(s.trim_start_matches(['\u{bf}', '\u{a1}']));
    let Some(last) = clauses.last() else { return statement };
    // A tag after a statement: "That's the one, right?"
    if clauses.len() > 1 && t.tags.contains(&last.join(" ").as_str()) {
        return Contour::Rise(TAG);
    }
    // A choice ("Gemini, Claude, or OpenAI?", "Is it on or off?") falls on its last item.
    if clauses.iter().flatten().any(|w| t.or.contains(&w.as_str())) {
        return Contour::Fall(WH_FALL);
    }
    // Skip what comes before the question itself: a name or "so" with a comma ("Jordan, is
    // it...", "So, do you..."), and "so", "and" without one.
    let start = clauses.iter().enumerate().position(|(i, c)| c.len() > 2 || i + 1 == clauses.len()).unwrap_or(0);
    let mut words: Vec<&str> = clauses[start..].iter().flatten().map(|w| w.as_str()).collect();
    loop {
        if words.len() > 2 && t.lead_ins.contains(&format!("{} {}", words[0], words[1]).as_str()) {
            words.drain(..2);
        } else if words.len() > 1 && t.lead_ins.contains(&words[0]) {
            words.remove(0);
        } else {
            break;
        }
    }
    let Some(first) = words.first() else { return statement };
    if t.yes_no_first.contains(first) {
        return Contour::Rise(YES_NO);
    }
    let wh = |i: usize| is_in(t.wh, words[i], words.get(i + 1).copied());
    if wh(0) || (t.wh_anywhere && (0..words.len()).any(wh)) || (t.wh_last && wh(words.len() - 1)) {
        return Contour::Fall(WH_FALL);
    }
    // Anything else is a yes/no question: a verb like "is", "do" or "can" first ("Is it on?"),
    // one left out ("Want me to open it?"), or a statement said as a question ("You want the
    // British voice?"). All rise.
    Contour::Rise(YES_NO)
}

/// Japanese: a question (a "?" or a final か) rises at its end, a wh-question less; statements
/// stay as the model says them, so no word's own pitch accent is bent.
fn japanese(sentence: &str) -> Contour {
    let s = trimmed(sentence).trim_end_matches(['\u{3002}', '.']);
    if !(asks(s) || s.ends_with('\u{304b}')) {
        return Contour::Level;
    }
    const WH: &[&str] = &["何", "なに", "なん", "どこ", "いつ", "誰", "だれ", "どう", "どれ", "どの", "なぜ", "どうして", "いくら", "いくつ", "どちら", "どっち"];
    if WH.iter().any(|w| s.contains(w)) {
        Contour::Rise(TAG)
    } else {
        Contour::Rise(YES_NO)
    }
}

/// Chinese: only a question ending in 吗 rises a little on the particle; every other sentence
/// stays as the model says it, so no syllable's own tone is bent.
fn chinese(sentence: &str) -> Contour {
    let s = trimmed(sentence);
    let s = s.trim_end_matches(['?', '\u{ff1f}']);
    if asks(trimmed(sentence)) && s.ends_with('\u{5417}') {
        Contour::Rise(ZH_MA)
    } else {
        Contour::Level
    }
}

/// How a sentence sounds overall: the kind of line it is, as the code that says it knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// As the model says it.
    #[default]
    Plain,
    /// Good news, something done: a little higher and a wider range.
    Good,
    /// An apology or an error: lower, a narrower range, a touch slower.
    Sorry,
    /// A warning: slower, a little lower and narrower.
    Warning,
    /// A question before something that can't be undone: unhurried and even.
    Careful,
}

/// What a tone does to a sentence.
struct Style {
    /// The pitch range around the sentence's own middle: 1 as the model says it.
    range: f32,
    /// The whole sentence up or down, in semitones.
    shift: f32,
    /// The pace: below 1 is slower.
    pace: f32,
}

impl Tone {
    /// The tone's letter in a message to the voice (voice.rs `toned`).
    pub fn letter(self) -> char {
        match self {
            Tone::Plain => 'p',
            Tone::Good => 'g',
            Tone::Sorry => 's',
            Tone::Warning => 'w',
            Tone::Careful => 'c',
        }
    }

    pub fn from_letter(c: char) -> Option<Tone> {
        [Tone::Plain, Tone::Good, Tone::Sorry, Tone::Warning, Tone::Careful].into_iter().find(|t| t.letter() == c)
    }

    fn style(self) -> Style {
        match self {
            Tone::Plain => Style { range: 1.0, shift: 0.0, pace: 1.0 },
            Tone::Good => Style { range: 1.25, shift: 1.0, pace: 1.0 },
            Tone::Sorry => Style { range: 0.75, shift: -1.5, pace: 0.95 },
            Tone::Warning => Style { range: 0.85, shift: -0.5, pace: 0.88 },
            Tone::Careful => Style { range: 0.9, shift: 0.0, pace: 0.92 },
        }
    }

    /// The tone of a line shown as a notice of this kind: a warning as a warning, a question before
    /// something destructive as careful, a lasting success as good news.
    pub fn of_notice(t: crate::ui_state::Tone) -> Tone {
        match t {
            crate::ui_state::Tone::Normal => Tone::Plain,
            crate::ui_state::Tone::Warning => Tone::Warning,
            crate::ui_state::Tone::Confirm => Tone::Careful,
            crate::ui_state::Tone::Success => Tone::Good,
        }
    }

    /// How fast the sentence is said: the model's speed is multiplied by this.
    pub fn pace(self) -> f32 {
        self.style().pace
    }
}

/// Everything about how one sentence (or a piece of one) is said beyond its words.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shape {
    pub end: Contour,
    pub tone: Tone,
    /// Words (counted from 0 in the text, [`words`]) said with emphasis.
    pub emphasis: Vec<usize>,
    /// Commas (counted from 0) that end an item of a list: the item rises there.
    pub list: Vec<usize>,
    /// How many words and commas the text has: emphasis and list rises are placed only when the
    /// phonemes have as many (a number said as words doesn't line up, so they're left out).
    pub words: usize,
    pub commas: usize,
}

impl From<Contour> for Shape {
    fn from(end: Contour) -> Shape {
        Shape { end, ..Shape::default() }
    }
}

/// The words of a text as the shape counts them: runs between spaces with a letter or digit.
pub fn words(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// The shape of a sentence in a language, in a tone.
pub fn shape(lang: &str, sentence: &str, tone: Tone) -> Shape {
    Shape { end: contour(lang, sentence), tone, emphasis: vec![], list: list_commas(lang, sentence), words: words(sentence), commas: sentence.matches(',').count() }
}

impl Shape {
    /// Nothing to change: the sentence is said as the model says it.
    pub fn plain(&self) -> bool {
        self.end == Contour::Level && self.tone == Tone::Plain && self.emphasis.is_empty() && self.list.is_empty()
    }

    /// The part of this shape for the words `words` and commas `commas` of it (ranges counted in
    /// the same text), the sentence's end only when `last`.
    pub fn slice(&self, words: std::ops::Range<usize>, commas: std::ops::Range<usize>, last: bool) -> Shape {
        Shape {
            end: if last { self.end } else { Contour::Level },
            tone: self.tone,
            emphasis: self.emphasis.iter().filter(|w| words.contains(w)).map(|w| w - words.start).collect(),
            list: self.list.iter().filter(|c| commas.contains(c)).map(|c| c - commas.start).collect(),
            words: words.len(),
            commas: commas.len(),
        }
    }

    /// The part for `piece` of the text, coming after `before`.
    pub fn piece(&self, before: &str, piece: &str, last: bool) -> Shape {
        let (w, c) = (words(before), before.matches(',').count());
        self.slice(w..w + words(piece), c..c + piece.matches(',').count(), last)
    }
}

/// The commas in a sentence that end an item of a list ("You have eggs, milk, and bread."): three
/// or more short items, the last after "and" or "or". A lone word before the first comma
/// ("Okay, ...") isn't an item. Languages without a table ("ja", "zh") have none.
pub fn list_commas(lang: &str, sentence: &str) -> Vec<usize> {
    if matches!(lang, "ja" | "zh") || sentence.contains([';', ':', '\u{2014}']) {
        return vec![];
    }
    let t = table(lang);
    let clauses: Vec<Vec<String>> = sentence
        .to_lowercase()
        .split(',')
        .map(|c| c.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'').to_string()).filter(|w| !w.is_empty()).collect())
        .collect();
    if clauses.iter().any(|c| c.is_empty()) {
        return vec![];
    }
    let skip = usize::from(clauses.len() > 1 && clauses[0].len() == 1);
    let items = &clauses[skip..];
    if items.len() < 3 {
        return vec![];
    }
    let last = &items[items.len() - 1];
    let joined = t.and.contains(&last[0].as_str()) && last.len() <= 6;
    let middle_short = items[1..items.len() - 1].iter().all(|c| c.len() <= 4);
    if !(joined && middle_short && items[0].len() <= 8) {
        return vec![];
    }
    (skip..clauses.len() - 1).collect()
}

/// A sentence with the words it marks for emphasis (`*word*` or `**word**`, as a reply's text
/// marks them) taken out of the marks: the text to say, and the emphasized words (the last word of
/// each marked span, counted as [`words`] counts).
pub fn emphasis(sentence: &str) -> (String, Vec<usize>) {
    if !sentence.contains('*') {
        return (sentence.to_string(), vec![]);
    }
    let (mut out, mut marked, mut inside, mut n) = (Vec::new(), Vec::new(), false, 0usize);
    let mut last_in_span = None;
    for token in sentence.split_whitespace() {
        let lead = token.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '*');
        let opens = lead.starts_with('*');
        let tail = token.trim_end_matches(|c: char| !c.is_alphanumeric() && c != '*');
        let closes = tail.ends_with('*') && tail.trim_matches('*').chars().any(char::is_alphanumeric);
        let clean: String = token.chars().filter(|&c| c != '*').collect();
        let is_word = clean.chars().any(char::is_alphanumeric);
        if opens {
            inside = true;
        }
        if is_word {
            if inside {
                last_in_span = Some(n);
            }
            n += 1;
        }
        if closes && inside {
            inside = false;
            marked.extend(last_in_span.take());
        }
        if !clean.is_empty() {
            out.push(clean);
        }
    }
    (out.join(" "), marked)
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
    let Some((from, peak, to)) = (match contour {
        Contour::Level => None,
        _ => stretch(chars, f0, loud, durs),
    }) else {
        return;
    };
    match contour {
        Contour::Rise(semitones) => bend(f0, from, peak, to, semitones),
        // A fall only where the model doesn't already fall as far.
        Contour::Fall(semitones) => {
            let model = f0[from..to].to_vec();
            bend(f0, from, peak, to, -semitones);
            for (v, m) in f0[from..to].iter_mut().zip(model) {
                *v = v.min(m);
            }
        }
        Contour::Level => {}
    }
}

/// How much longer an emphasized word's stressed vowel is said.
const EMPH_LENGTH: f32 = 1.3;
/// How far an emphasized syllable's pitch is lifted, in semitones.
const EMPH_PITCH: f32 = 2.0;
/// How much louder, on the model's own loudness scale ([`LOUD_DROP`] is a fade a listener hears).
const EMPH_LOUD: f32 = 0.35;

/// The phonemes of each word of `chars` (runs between spaces with a letter in them), as ranges.
fn word_spans(chars: &[char]) -> Vec<std::ops::Range<usize>> {
    let mut out = vec![];
    let mut at = 0;
    for part in chars.split(|&c| c == ' ') {
        if part.iter().any(|c| c.is_alphabetic()) {
            out.push(at..at + part.len());
        }
        at += part.len() + 1;
    }
    out
}

/// The stressed vowel of a word (phoneme indexes): after its main stress mark, else its
/// secondary one, else its first vowel; with a length mark after it.
fn nucleus(chars: &[char], word: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let w = &chars[word.clone()];
    let mark = w.iter().position(|&c| c == '\u{2c8}').or_else(|| w.iter().position(|&c| c == '\u{2cc}')).unwrap_or(0);
    let v = (mark..w.len()).find(|&i| crate::voices::is_vowel(w[i]))?;
    let end = (v..w.len()).take_while(|&i| crate::voices::is_vowel(w[i]) || w[i] == '\u{2d0}').last()? + 1;
    Some(word.start + v..word.start + end)
}

/// The emphasized words' stressed vowels, when the phonemes have the words the shape counted.
fn emphasized(shape: &Shape, chars: &[char]) -> Vec<std::ops::Range<usize>> {
    let spans = word_spans(chars);
    if shape.emphasis.is_empty() || spans.len() != shape.words {
        return vec![];
    }
    shape.emphasis.iter().filter_map(|&w| nucleus(chars, spans.get(w)?.clone())).collect()
}

/// Lengthens what the shape says longer, before the pitch is predicted for the lengths: each
/// emphasized word's stressed vowel. `durs` as in [`apply`].
pub fn shape_lengths(shape: &Shape, chars: &[char], durs: &mut [usize]) {
    if durs.len() != chars.len() + 2 {
        return;
    }
    for span in emphasized(shape, chars) {
        for i in span {
            let d = durs[i + 1];
            durs[i + 1] = ((d as f32 * EMPH_LENGTH).round() as usize).max(d + 1);
        }
    }
}

/// Puts a shape into the model's pitch and loudness curves (two points a frame) for phonemes
/// `chars` with lengths `durs` (as [`shape_lengths`] left them): the tone's level and range, the
/// lift on each emphasized syllable, the rise at each list item's comma, and the end's contour.
pub fn shape_curve(shape: &Shape, chars: &[char], f0: &mut [f32], loud: &mut [f32], durs: &[usize]) {
    if durs.len() != chars.len() + 2 {
        return;
    }
    // The tone: the whole curve widened or narrowed around its middle, and moved.
    let style = shape.tone.style();
    if style.range != 1.0 || style.shift != 0.0 {
        let voiced: Vec<f32> = f0.iter().copied().filter(|&v| v > VOICED).map(f32::ln).collect();
        if !voiced.is_empty() {
            let mid = voiced.iter().sum::<f32>() / voiced.len() as f32;
            let shift = style.shift / 12.0 * std::f32::consts::LN_2;
            for v in f0.iter_mut().filter(|v| **v > VOICED) {
                *v = (mid + (v.ln() - mid) * style.range + shift).exp();
            }
        }
    }
    // Where each phoneme starts, in points.
    let mut starts = Vec::with_capacity(chars.len() + 1);
    let mut t = durs[0];
    for d in &durs[1..=chars.len()] {
        starts.push(2 * t);
        t += d;
    }
    starts.push(2 * t);
    // Emphasis: a smooth lift and a little more loudness over the stressed vowel and half its
    // length either side.
    for span in emphasized(shape, chars) {
        let (a, b) = (starts[span.start], starts[span.end]);
        let pad = ((b - a) / 2).max(2);
        let (from, to) = (a.saturating_sub(pad), (b + pad).min(f0.len()));
        let width = (to - from).max(1) as f32;
        for i in from..to {
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * (i - from) as f32 / width).cos();
            if f0[i] > VOICED {
                f0[i] *= (EMPH_PITCH * w / 12.0).exp2();
            }
            if let Some(l) = loud.get_mut(i) {
                *l += EMPH_LOUD * w;
            }
        }
    }
    // Each list item but the last rises at its comma.
    let commas: Vec<usize> = chars.iter().enumerate().filter(|(_, &c)| c == ',').map(|(i, _)| i).collect();
    if commas.len() == shape.commas {
        for &c in &shape.list {
            if let Some((from, peak, to)) = commas.get(c).and_then(|&at| stretch_upto(chars, f0, loud, durs, at)) {
                bend(f0, from, peak, to, LIST_RISE);
            }
        }
    }
    apply(shape.end, chars, f0, loud, durs);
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
    stretch_upto(chars, f0, loud, durs, chars.len())
}

/// The longest rise or fall with no stress mark to start from (Japanese and Chinese phonemes
/// have none, and no spaces either), in pitch points: the last 0.6 s.
const MAX_UNSTRESSED: usize = 48;

/// [`stretch`] for the phonemes before `upto` only: a list item's rise, before its comma.
fn stretch_upto(chars: &[char], f0: &[f32], loud: &[f32], durs: &[usize], upto: usize) -> Option<(usize, usize, usize)> {
    if durs.len() != chars.len() + 2 || upto > chars.len() {
        return None;
    }
    let mut starts = Vec::with_capacity(chars.len() + 1);
    let mut t = durs[0];
    for d in &durs[1..=chars.len()] {
        starts.push(2 * t);
        t += d;
    }
    starts.push(2 * t);
    let last_letter = chars[..upto].iter().rposition(|c| c.is_alphabetic())?;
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
    if stress.is_none() {
        from = from.max(peak.saturating_sub(MAX_UNSTRESSED));
    }
    Some((from, peak, last_voiced + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(s: &str) -> Contour {
        contour("en", s)
    }

    /// The pitch Pano's voice is checked at.
    fn track(x: &[f32], rate: f32, hop: usize) -> Vec<f32> {
        crate::pitch::track(x, rate, hop, 65.0, 500.0)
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
    fn other_questions_and_statements_fall() {
        for s in [
            "What can I help you with?",
            "Where should I put it?",
            "Which profile should I use?",
            "How's it going?",
            "Jordan, what do you want to open?",
            "So, why did it stop?",
            "And who's that?",
            // Choices fall on the last.
            "Gemini, Claude, or OpenAI?",
            "Do you want Gemini, Claude, or OpenAI?",
            "Is it on or off?",
        ] {
            assert_eq!(c(s), Contour::Fall(WH_FALL), "{s}");
        }
        for s in ["It's going well, thanks for asking.", "Sure, I opened Spotify.", "Done!", "Is it on."] {
            assert_eq!(c(s), Contour::Fall(STATEMENT_FALL), "{s}");
        }
    }

    #[test]
    fn each_language_has_its_rules() {
        let rise = Contour::Rise(YES_NO);
        let wh = Contour::Fall(WH_FALL);
        for (lang, s, want) in [
            ("es", "\u{bf}Quieres que lo abra?", rise),
            ("es", "\u{bf}D\u{f3}nde est\u{e1} el archivo?", wh),
            ("es", "\u{bf}Por qu\u{e9} se par\u{f3}?", wh),
            ("es", "Lo cierro, \u{bf}vale?", Contour::Rise(TAG)),
            ("fr", "Est-ce que c'est allum\u{e9} ?", rise),
            ("fr", "Tu veux la voix britannique ?", rise),
            ("fr", "O\u{f9} est le fichier ?", wh),
            ("fr", "Qu'est-ce que tu veux ouvrir ?", wh),
            ("fr", "Tu fais quoi ?", wh),
            ("fr", "Alors, est-ce que \u{e7}a marche ?", rise),
            ("it", "Vuoi che lo apra?", rise),
            ("it", "Dove lo metto?", wh),
            ("pt", "Voc\u{ea} quer que eu abra?", rise),
            ("pt", "Onde est\u{e1} o arquivo?", wh),
            ("pt", "Voc\u{ea} quer o qu\u{ea}?", wh),
            ("hi", "\u{915}\u{94d}\u{92f}\u{93e} \u{92e}\u{948}\u{902} \u{907}\u{938}\u{947} \u{916}\u{94b}\u{932}\u{942}\u{901}?", rise),
            ("hi", "\u{906}\u{92a} \u{915}\u{939}\u{93e}\u{901} \u{939}\u{948}\u{902}?", wh),
            ("ja", "\u{958b}\u{304d}\u{307e}\u{3059}\u{304b}\u{ff1f}", rise),
            ("ja", "\u{3069}\u{3053}\u{3067}\u{3059}\u{304b}\u{ff1f}", Contour::Rise(TAG)),
            ("ja", "\u{958b}\u{304d}\u{307e}\u{3057}\u{305f}\u{3002}", Contour::Level),
            ("zh", "\u{4f60}\u{8981}\u{6253}\u{5f00}\u{5417}\u{ff1f}", Contour::Rise(ZH_MA)),
            ("zh", "\u{5728}\u{54ea}\u{91cc}\u{ff1f}", Contour::Level),
        ] {
            assert_eq!(contour(lang, s), want, "{lang}: {s}");
        }
        assert_eq!(contour("es", "Listo."), Contour::Fall(STATEMENT_FALL));
    }

    #[test]
    fn lists_rise_on_each_item_but_the_last() {
        assert_eq!(list_commas("en", "You have eggs, milk, and bread."), vec![0, 1]);
        assert_eq!(list_commas("en", "Okay, eggs, milk, and bread."), vec![1, 2]);
        assert_eq!(list_commas("en", "Do you want Gemini, Claude, or OpenAI?"), vec![0, 1]);
        assert_eq!(list_commas("fr", "Des \u{153}ufs, du lait, et du pain."), vec![0, 1]);
        for s in ["Okay, I opened it, and it works.", "Sure, I opened Spotify.", "I opened it and closed it.", "Three things: eggs, milk, and bread."] {
            assert!(list_commas("en", s).is_empty(), "{s}");
        }
        assert!(list_commas("ja", "a, b, and c").is_empty());
    }

    #[test]
    fn marked_words_are_emphasized() {
        assert_eq!(emphasis("It's *not* on."), ("It's not on.".to_string(), vec![1]));
        assert_eq!(emphasis("Open the **blue** one, not the red one."), ("Open the blue one, not the red one.".to_string(), vec![2]));
        assert_eq!(emphasis("That's *really quite* good."), ("That's really quite good.".to_string(), vec![2]));
        assert_eq!(emphasis("Say \"*now*.\""), ("Say \"now.\"".to_string(), vec![1]));
        assert_eq!(emphasis("Plain words."), ("Plain words.".to_string(), vec![]));
        assert_eq!(emphasis("5 * 3 is 15."), ("5 3 is 15.".to_string(), vec![]));
    }

    #[test]
    fn shapes_split_with_their_sentence() {
        let mut s = shape("en", "You have eggs, milk, and bread.", Tone::Good);
        s.emphasis = vec![3];
        assert_eq!((s.words, s.commas, s.list.clone()), (6, 2, vec![0, 1]));
        let head = s.piece("", "You have eggs,", false);
        let tail = s.piece("You have eggs,", "milk, and bread.", true);
        assert_eq!((head.end, head.list.clone(), head.emphasis.clone(), head.words, head.commas), (Contour::Level, vec![0], vec![], 3, 1));
        assert_eq!((tail.end, tail.list.clone(), tail.emphasis.clone(), tail.words, tail.commas), (Contour::Fall(STATEMENT_FALL), vec![0], vec![0], 3, 1));
        assert_eq!(tail.tone, Tone::Good);
        assert!(Shape::from(Contour::Level).plain());
        for t in [Tone::Plain, Tone::Good, Tone::Sorry, Tone::Warning, Tone::Careful] {
            assert_eq!(Tone::from_letter(t.letter()), Some(t));
        }
    }

    /// "ɪts nˈɑt ˈɔn." with each phoneme `d` frames and the model's curve level at 200 Hz.
    fn level_sentence(d: usize) -> (Vec<char>, Vec<usize>, Vec<f32>) {
        let chars: Vec<char> = "ɪts nˈɑt ˈɔn.".chars().collect();
        let durs: Vec<usize> = std::iter::once(4).chain(std::iter::repeat_n(d, chars.len())).chain(std::iter::once(3)).collect();
        let speech_end = 2 * (durs[..chars.len()].iter().sum::<usize>());
        let f0 = (0..2 * durs.iter().sum::<usize>()).map(|i| if i < speech_end { 200.0 } else { 0.0 }).collect();
        (chars, durs, f0)
    }

    #[test]
    fn emphasis_lifts_lengthens_and_louds_the_stressed_vowel() {
        let (chars, mut durs, _) = level_sentence(4);
        let shape = Shape { emphasis: vec![1], words: 3, ..Shape::default() };
        let before = durs.clone();
        shape_lengths(&shape, &chars, &mut durs);
        // "ɑ" in "nˈɑt" is phoneme 6; only it is longer.
        let changed: Vec<usize> = (0..durs.len()).filter(|&i| durs[i] != before[i]).collect();
        assert_eq!(changed, vec![7]);
        assert_eq!(durs[7], 5);
        let speech_end = 2 * (durs[..chars.len()].iter().sum::<usize>());
        let mut f0: Vec<f32> = (0..2 * durs.iter().sum::<usize>()).map(|i| if i < speech_end { 200.0 } else { 0.0 }).collect();
        let mut loud = vec![0.0f32; f0.len()];
        shape_curve(&shape, &chars, &mut f0, &mut loud, &durs);
        let top = f0.iter().copied().fold(0.0, f32::max);
        assert!((semis(200.0, top) - EMPH_PITCH).abs() < 0.1, "{}", semis(200.0, top));
        assert!(loud.iter().copied().fold(0.0, f32::max) > EMPH_LOUD * 0.9);
        // Smooth, and nothing else moved: the first word and the last stay at 200 Hz.
        assert!(f0.windows(2).all(|w| w[0] <= 30.0 || w[1] <= 30.0 || semis(w[0], w[1]).abs() < 0.6));
        assert_eq!(f0[2 * 4], 200.0);
        // Words that don't line up with the phonemes (a number said as words): no emphasis.
        let off = Shape { emphasis: vec![1], words: 4, ..Shape::default() };
        let mut d2 = before.clone();
        shape_lengths(&off, &chars, &mut d2);
        assert_eq!(d2, before);
    }

    #[test]
    fn tones_move_level_range_and_pace() {
        let (chars, durs, _) = level_sentence(4);
        let n = 2 * durs.iter().sum::<usize>();
        // A curve moving between 180 and 220 Hz.
        let model: Vec<f32> = (0..n).map(|i| 200.0 + 20.0 * (i as f32 / 6.0).sin()).collect();
        let spread = |c: &[f32]| semis(c.iter().copied().fold(f32::MAX, f32::min), c.iter().copied().fold(0.0, f32::max));
        let mean = |c: &[f32]| c.iter().map(|v| v.ln()).sum::<f32>() / c.len() as f32;
        for tone in [Tone::Good, Tone::Sorry, Tone::Warning, Tone::Careful] {
            let mut f0 = model.clone();
            let mut loud = vec![0.0; n];
            shape_curve(&Shape { tone, ..Shape::default() }, &chars, &mut f0, &mut loud, &durs);
            let st = tone.style();
            assert!((spread(&f0) / spread(&model) - st.range).abs() < 0.02, "{tone:?}");
            assert!(((mean(&f0) - mean(&model)) * 12.0 / std::f32::consts::LN_2 - st.shift).abs() < 0.05, "{tone:?}");
        }
        assert!(Tone::Warning.pace() < Tone::Careful.pace() && Tone::Careful.pace() < 1.0 && Tone::Good.pace() == 1.0);
    }

    #[test]
    fn a_fall_keeps_a_deeper_model_fall() {
        let (chars, durs, f0) = level_sentence(6);
        // Level: the fall is put in.
        let mut flat = f0.clone();
        apply(Contour::Fall(WH_FALL), &chars, &mut flat, &f0, &durs);
        let low = flat.iter().copied().filter(|&v| v > 30.0).fold(f32::MAX, f32::min);
        assert!((semis(200.0, low) + WH_FALL).abs() < 0.1, "{}", semis(200.0, low));
        // Already falling 6 semitones: left alone.
        let (from, _, to) = stretch(&chars, &f0, &f0, &durs).unwrap();
        let falling: Vec<f32> = f0.iter().enumerate().map(|(i, &v)| if v > 30.0 && i >= from { 200.0 * (-6.0 * (i - from) as f32 / (to - from) as f32 / 12.0).exp2() } else { v }).collect();
        let mut kept = falling.clone();
        apply(Contour::Fall(WH_FALL), &chars, &mut kept, &f0, &durs);
        assert_eq!(kept, falling);
    }

    #[test]
    fn list_items_rise_at_their_commas() {
        let chars: Vec<char> = "ˈɛɡz, mˈɪlk, ænd bɹˈɛd.".chars().collect();
        let durs: Vec<usize> = std::iter::once(4).chain(std::iter::repeat_n(4, chars.len())).chain(std::iter::once(3)).collect();
        let n = 2 * durs.iter().sum::<usize>();
        let mut f0 = vec![200.0f32; n];
        let mut loud = vec![0.0f32; n];
        let shape = Shape { list: vec![0, 1], commas: 2, words: 4, ..Shape::default() };
        shape_curve(&shape, &chars, &mut f0, &mut loud, &durs);
        // Just before each comma the pitch is up by the list rise.
        for comma in [4usize, 11] {
            let at = 2 * (4 + 4 * comma) - 1;
            assert!((semis(200.0, f0[at]) - LIST_RISE).abs() < 0.3, "comma at {comma}: {}", semis(200.0, f0[at]));
        }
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
