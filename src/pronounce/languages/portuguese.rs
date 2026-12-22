//! Brazilian Portuguese text to Kokoro phonemes.
//!
//! Kokoro v1.0 learned Portuguese from misaki's `EspeakG2P('pt-br')`, so this aims at the same
//! symbols: stress marks before the stressed vowel, a secondary mark on the first syllable of
//! longer words, nasal vowels (ɐ̃ʊ̃, Aŋ, ũŋ), t/d said ʧ/ʤ before i, final -e/-o reduced to
//! y/ʊ (j/w before a vowel), final l said as a vowel (W, eʊ, iʊ), r before a consonant as ɾə,
//! and espeak's diphthong symbols that misaki keeps (ei → A, ai → I, au → W).
//! The rules are written from standard Brazilian spelling-to-sound rules (accent-mark stress
//! rules, nasal vowels, palatalised t/d, vocalised l); no espeak data is copied. Stressed e/o
//! without an accent mark are open or closed by ending, which is right most of the time.
//! Numbers, times, money and percentages are read as Portuguese words.
//!
//! Against misaki (`projord-ai/training/pronounce/pt-br`): 0.7% phoneme error rate and 80% of sentences
//! exactly equal on 99 sentences written after the rules (0.2% and 97% on the 310 used to tune
//! them). Most of what's left is open or closed stressed e/o. About 10 µs a sentence.

/// Phonemes for one sentence or paragraph of Brazilian Portuguese text.
pub fn phonemes(text: &str) -> String {
    let tokens = tokenize(text);
    let mut out = String::new();
    let mut chunk: Vec<Word> = Vec::new();
    let mut pending: Vec<Piece> = Vec::new();
    for tok in tokens {
        match tok {
            Tok::Space => pending.push(Piece::Space),
            Tok::Punct(p) => {
                flush_chunk(&mut chunk, &mut pending, &mut out);
                pending.push(Piece::Punct(p));
            }
            Tok::Word(w) => {
                for (k, word) in word_phonemes(&w).into_iter().enumerate() {
                    if k > 0 {
                        pending.push(Piece::Space);
                    }
                    pending.push(Piece::Word(chunk.len()));
                    chunk.push(word);
                }
            }
            Tok::Number(digits, suffix) => {
                for (k, ph) in number_words(&digits, suffix).into_iter().enumerate() {
                    if k > 0 {
                        pending.push(Piece::Space);
                    }
                    pending.push(Piece::Word(chunk.len()));
                    let first = if k == 0 {
                        '0'
                    } else {
                        ph.trim_start_matches(['ˈ', 'ˌ']).chars().next().unwrap_or('0')
                    };
                    chunk.push(Word { inner: ph.clone(), last: ph, first, func: false, num: true });
                }
            }
        }
    }
    flush_chunk(&mut chunk, &mut pending, &mut out);
    out.trim().to_string()
}

// ---------------------------------------------------------------------------------------------
// Tokens

enum Tok {
    Word(String),
    Number(String, Option<char>),
    Punct(char),
    Space,
}

enum Piece {
    Space,
    Punct(char),
    Word(usize),
}

const PUNCT: &str = ",.;:!?¿¡\"“”«»()—…[]{}";

fn tokenize(text: &str) -> Vec<Tok> {
    let chars: Vec<char> = text.chars().collect();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            if !matches!(toks.last(), Some(Tok::Space)) {
                toks.push(Tok::Space);
            }
            i += 1;
        } else if c.is_ascii_digit() {
            let s = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            let digits: String = chars[s..i].iter().collect();
            let mut suffix = None;
            if i < chars.len() && (chars[i] == 'º' || chars[i] == 'ª' || chars[i] == '°') {
                suffix = Some(chars[i]);
                i += 1;
            }
            toks.push(Tok::Number(digits, suffix));
        } else if c == 'R' && i + 1 < chars.len() && chars[i + 1] == '$' {
            sym(&mut toks, "real$");
            i += 2;
        } else if c.is_alphabetic() {
            let s = i;
            while i < chars.len()
                && (chars[i].is_alphabetic()
                    || (chars[i] == '-' && i + 1 < chars.len() && chars[i + 1].is_alphabetic()))
            {
                i += 1;
            }
            toks.push(Tok::Word(chars[s..i].iter().collect()));
        } else if PUNCT.contains(c) {
            toks.push(Tok::Punct(c));
            i += 1;
        } else {
            match c {
                '%' => sym(&mut toks, "porcento%"),
                '€' => sym(&mut toks, "euro€"),
                '$' => sym(&mut toks, "dólar$"),
                '&' => sym(&mut toks, "e"),
                '+' => sym(&mut toks, "mais"),
                _ => {
                    if !matches!(toks.last(), Some(Tok::Space)) {
                        toks.push(Tok::Space);
                    }
                }
            }
            i += 1;
        }
    }
    toks
}

fn sym(toks: &mut Vec<Tok>, w: &str) {
    if !matches!(toks.last(), Some(Tok::Space) | None) {
        toks.push(Tok::Space);
    }
    toks.push(Tok::Word(w.to_string()));
}

// ---------------------------------------------------------------------------------------------
// Words in a chunk

struct Word {
    /// Inside a chunk.
    inner: String,
    /// At the end of a chunk.
    last: String,
    /// First letter of the spelling ('0' for a number); sandhi looks at letters.
    first: char,
    /// Function words keep their final vowel before a vowel.
    func: bool,
    /// Number words keep a final y.
    num: bool,
}

fn vowel_letter(c: char) -> bool {
    "aeiouáàâãéêíóôõúi".contains(c)
}

fn voiced_letter(c: char) -> bool {
    vowel_letter(c) || "bdgvzjmnlrwɡʒ".contains(c)
}

fn flush_chunk(chunk: &mut Vec<Word>, pending: &mut Vec<Piece>, out: &mut String) {
    let n = chunk.len();
    let mut done: Vec<String> = Vec::with_capacity(n);
    for i in 0..n {
        let mut ph = if i + 1 == n { chunk[i].last.clone() } else { chunk[i].inner.clone() };
        let next = if i + 1 < n { Some(chunk[i + 1].first) } else { None };
        let vowel_next = next.map(vowel_letter).unwrap_or(false);
        // Final s/z: voiced before a vowel or voiced consonant.
        if ph.ends_with('S') {
            ph.pop();
            ph.push(if next.map(voiced_letter).unwrap_or(false) { 'z' } else { 's' });
        }
        let h_next = next == Some('h');
        if h_next && !chunk[i].func && chunk[i].first != '0' && ph.ends_with('ʊ') {
            let before = ph.chars().rev().nth(1);
            if before.map(|c| !"aeiouɐɛɔæʊyAIOWɪ\u{303}ˈˌ".contains(c)).unwrap_or(false) {
                ph.pop();
                ph.push('w');
            }
        }
        // Final -a before à/às runs into it.
        if next == Some('à') && ph.ends_with('æ') && !chunk[i].func {
            ph.pop();
        }
        if vowel_next {
            if ph.ends_with('r') {
                ph.pop();
                ph.push('ɾ');
            }
            let number = chunk[i].num;
            if ph == "ʊ" {
                ph = "u".into();
            } else if chunk[i].func && ph.ends_with('y') && ph != "ky" {
                ph.pop();
                ph.push('j');
            } else if !chunk[i].func {
                let mut cs = ph.chars().rev();
                let last = cs.next();
                let before = cs.next();
                let after_cons = before.map(|c| !"aeiouɐɛɔæʊyAIOWɪ\u{303}ˈˌ".contains(c)).unwrap_or(false);
                if after_cons && last == Some('ʊ') {
                    ph.pop();
                    ph.push('w');
                } else if after_cons && last == Some('y') && !number {
                    ph.pop();
                    ph.push('j');
                }
            }
        }
        done.push(ph);
    }
    for p in pending.drain(..) {
        match p {
            Piece::Space => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            Piece::Punct(c) => {
                if c != '¿' && c != '¡' {
                    out.push(c);
                }
            }
            Piece::Word(i) => out.push_str(&done[i]),
        }
    }
    chunk.clear();
}

/// Function words: (word, inside a sentence, at the end of a chunk).
const FUNCTION: &[(&str, &str, &str)] = &[
    ("o", "ʊ", "ˈɔ"),
    ("a", "a", "ˈa"),
    ("os", "ʊS", "ˈʊS"),
    ("as", "aS", "ˈaS"),
    ("um", "ũŋ", "ũŋ"),
    ("uma", "ˌumæ", "ˌumæ"),
    ("uns", "ũŋS", "ũŋS"),
    ("umas", "ˌumæS", "ˌumæS"),
    ("de", "ʤy", "ʤy"),
    ("do", "dʊ", "dʊ"),
    ("da", "da", "da"),
    ("dos", "dʊS", "dʊS"),
    ("das", "daS", "daS"),
    ("em", "ˈAŋ", "ˈAŋ"),
    ("no", "nʊ", "nʊ"),
    ("na", "na", "na"),
    ("nos", "nʊS", "nʊS"),
    ("nas", "naS", "naS"),
    ("num", "nũŋ", "nũŋ"),
    ("numa", "nˌumæ", "nˌumæ"),
    ("com", "koŋ", "koŋ"),
    ("por", "por", "por"),
    ("para", "pˌaɾæ", "pˌaɾæ"),
    ("pra", "pra", "pra"),
    ("e", "i", "ˈɛ"),
    ("ou", "ow", "ow"),
    ("mas", "maS", "maS"),
    ("que", "ky", "ky"),
    ("se", "sy", "sˈy"),
    ("me", "my", "my"),
    ("te", "ʧy", "ʧy"),
    ("lhe", "ʎy", "ʎˈy"),
    ("eu", "eʊ", "ˈeʊ"),
    ("tu", "tu", "tˈu"),
    ("ele", "ˌely", "ˈely"),
    ("ela", "ˌɛlæ", "ˈɛlæ"),
    ("você", "vosˌe", "vosˈe"),
    ("meu", "meʊ", "mˈeʊ"),
    ("meus", "meʊS", "mˈeʊS"),
    ("minha", "mˌiɲæ", "mˈiɲæ"),
    ("seu", "seʊ", "sˈeʊ"),
    ("seus", "seʊS", "sˈeʊS"),
    ("sua", "sˌuæ", "sˈuæ"),
    ("suas", "sˌuæS", "sˈuæS"),
    ("teu", "teʊ", "tˈeʊ"),
    ("nosso", "nˌɔsʊ", "nˈɔsʊ"),
    ("é", "ɛ", "ˈɛ"),
    ("são", "sɐ̃ʊ̃", "sɐ̃ʊ̃"),
    ("está", "estˌa", "estˌa"),
    ("estão", "estˌɐ̃ʊ̃", "estˌɐ̃ʊ̃"),
    ("estou", "estˌow", "estˌow"),
    ("estamos", "estˌɐ̃mʊS", "estˈɐ̃mʊS"),
    ("neste", "nˌesʧi", "nˈesʧy"),
    ("foi", "foɪ", "foɪ"),
    ("vai", "vI", "vˈI"),
    ("vou", "vow", "vˈow"),
    ("sou", "sow", "sow"),
    ("tem", "tAŋ", "tAŋ"),
    ("há", "a", "ˈa"),
    ("ao", "W", "W"),
    ("aos", "WS", "WS"),
    ("à", "ˌaː", "ˌaː"),
    ("às", "aːS", "aːS"),
    ("como", "kˌomʊ", "kˌomʊ"),
    ("onde", "ˌoŋʤy", "ˌoŋʤy"),
    ("até", "atˌɛ", "atˌɛ"),
    ("não", "nˌɐ̃ʊ̃", "nˈɐ̃ʊ̃"),
    ("esse", "ˌesi", "ˈesi"),
    ("essa", "ˌɛsæ", "ˈɛsæ"),
    ("este", "ˌesʧy", "ˈesʧy"),
    ("esta", "ˌɛstæ", "ˈɛstæ"),
    ("pode", "pˌɔʤy", "pˈɔʤy"),
    ("posso", "pˌɔsʊ", "pˈɔsʊ"),
    ("tenho", "tˌeɲʊ", "tˈeɲʊ"),
    ("vamos", "vˌɐ̃mʊS", "vˈɐ̃mʊS"),
    ("fazer", "fazˌer", "fazˈer"),
    ("faz", "faS", "faS"),
    ("ser", "ser", "sˈer"),
    ("ter", "ter", "tˈer"),
    ("pelo", "pˈelʊ", "pˈelʊ"),
    ("pela", "pˈelæ", "pˈelæ"),
    ("aquele", "ˌakˈely", "ˌakˈely"),
    ("porque", "pˈoɾəky", "pˈoɾəky"),
    ("muito", "mwˈiŋtʊ", "mwˈiŋtʊ"),
    ("quando", "kwˈɐ̃ŋdʊ", "kwˈɐ̃ŋdʊ"),
    ("também", "tɐ̃mbˈAŋ", "tɐ̃mbˈAŋ"),
];

/// Words the rules don't give: mostly English names espeak knows.
const EXCEPTIONS: &[(&str, &str)] = &[
    ("chrome", "krˈowmi"),
    ("whatsapp", "wˈatS ˈap"),
    ("google", "ɡˈuɡol"),
    ("iphone", "ˈi fˈony"),
    ("youtube", "jˈutubi"),
    ("netflix", "netflˈiks"),
    ("spotify", "spˌoʧˈifi"),
    ("excel", "esˈɛʊ"),
    ("word", "wˈoɾəd"),
    ("zoom", "zˈʊm"),
    ("teams", "teˈɐ̃mS"),
    ("wifi", "wifˈi"),
    ("house", "ˈowzy"),
    ("you", "jˈow"),
    ("thank", "tˈɐ̃ŋk"),
    ("timer", "ʧimˈer"),
    ("playlist", "plˈAlisʧ"),
    ("print", "prˈiŋʧ"),
    ("link", "lˈiŋk"),
    ("site", "sˈIʧy"),
    ("show", "ʃˈow"),
    ("download", "dWŋlˈowd"),
    ("downloads", "dWŋlˈowdS"),
    ("internet", "ˌiŋteɾənˈɛʧ"),
    ("e-mail", "imˈAl"),
    ("e-mails", "imˈAls"),
    ("email", "imˈAl"),
    ("emails", "imˈAlS"),
    ("pdf", "pˌedˌeˈɛfy"),
    ("esc", "ˈɛsk"),
    ("sol", "sˈɔl"),
    ("isso", "ˈisʊ"),
    ("abre", "ˈabri"),
    ("muita", "mwˈiŋtæ"),
    ("muitos", "mwˈiŋtʊS"),
    ("muitas", "mwˈiŋtæS"),
    ("hora", "ˈɔɾæ"),
    ("horas", "ˈɔɾæS"),
    ("projeto", "prˌoʒˈɛtʊ"),
    ("entrega", "ˌAŋtrˈɛɡæ"),
    ("dez", "dˈɛS"),
    ("erros", "ˈexʊS"),
    ("trânsito", "trˈɐ̃ŋzitʊ"),
    ("eiffel", "ˌeifˈɛʊ"),
    ("everest", "ˌeveɾˈesʧ"),
    ("quer", "kˈɛr"),
    ("sete", "sˈɛʧy"),
    ("logo", "lˈɔɡʊ"),
    ("voo", "vˈoʊ"),
    ("fecha", "fˈɛʃ"),
    ("começa", "kˌomˈɛsæ"),
    ("muito", "mwˈiŋtʊ"),
    ("porcento%", "pˌorsˈAŋtʊ"),
    ("euro€", "ˈeʊɾʊ"),
    ("dólar$", "dˈolar"),
    ("real$", "xeˈW dˈolar"),
    ("táxi", "tˈaksi"),
    ("próximo", "prˈɔsimʊ"),
    ("próxima", "prˈɔsimæ"),
    ("máxima", "mˈasimæ"),
    ("máximo", "mˈasimʊ"),
    ("exame", "ˌezˈɐ̃my"),
    ("chefe", "ʃˈɛfy"),
    ("hoje", "ˈoʒy"),
    ("ontem", "ˈoŋtAŋ"),
    ("novo", "nˈovʊ"),
    ("jogo", "ʒˈoɡʊ"),
    ("doze", "dˈozy"),
    ("nome", "nˈomy"),
    ("porto", "pˈoɾətʊ"),
    ("agora", "ˌaɡˈɔɾæ"),
    ("melhor", "meljˈɔr"),
    ("maior", "mIˈɔr"),
    ("menor", "menˈɔr"),
    ("boa", "bˈoæ"),
    ("bom", "bˈoŋ"),
];

fn word_phonemes(raw: &str) -> Vec<Word> {
    let lower = raw.to_lowercase();
    if let Some(w) = lookup(&lower) {
        return vec![w];
    }
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() >= 2
        && chars.iter().all(|c| c.is_uppercase())
        && !chars.iter().any(|c| "AEIOU".contains(*c))
    {
        let p = spell(&lower);
        return vec![Word { inner: p.clone(), last: p, first: 'p', func: false, num: false }];
    }
    if lower.chars().count() == 1 {
        let c = lower.chars().next().unwrap();
        if !"aeoéàáô".contains(c) {
            let p = letter_name(c).to_string();
            return vec![Word { inner: p.clone(), last: p, first: 'p', func: false, num: false }];
        }
    }
    // Hyphenated words are said as one: segunda-feira, guarda-chuva.
    let mut p = String::new();
    let parts: Vec<&str> = lower.split('-').filter(|s| !s.is_empty()).collect();
    for (k, part) in parts.iter().enumerate() {
        let mut q = match lookup(part) {
            Some(w) => w.inner,
            None => word(part),
        };
        if k + 1 < parts.len() {
            q = q.replace('S', "s");
        }
        p.push_str(&q);
    }
    let first = lower.chars().next().unwrap_or(' ');
    vec![Word { inner: p.clone(), last: p, first, func: false, num: false }]
}

fn lookup(w: &str) -> Option<Word> {
    for (f, inner, last) in FUNCTION {
        if *f == w {
            return Some(Word {
                inner: inner.to_string(),
                last: last.to_string(),
                first: w.chars().next().unwrap_or(' '),
                func: true,
                num: false,
            });
        }
    }
    for (f, p) in EXCEPTIONS {
        if *f == w {
            return Some(Word {
                inner: p.to_string(),
                last: p.to_string(),
                first: w.chars().next().unwrap_or(' '),
                func: false,
                num: false,
            });
        }
    }
    None
}

fn letter_name(c: char) -> &'static str {
    match c {
        'b' => "bˈe",
        'c' => "sˈe",
        'd' => "dˈe",
        'f' => "ˈɛfy",
        'g' => "ʒˈe",
        'h' => "aɡˈa",
        'i' => "ˈi",
        'j' => "ʒˈɔtæ",
        'k' => "kˈa",
        'l' => "ˈɛly",
        'm' => "ˈẽmy",
        'n' => "ˈẽny",
        'p' => "pˈe",
        'q' => "kˈe",
        'r' => "ˈɛxy",
        's' => "ˈɛsy",
        't' => "tˈe",
        'u' => "ˈu",
        'v' => "vˈe",
        'w' => "dˈablju",
        'x' => "ʃˈis",
        'y' => "ˈipsilõŋ",
        'z' => "zˈe",
        _ => "",
    }
}

fn spell(lower: &str) -> String {
    let names: Vec<&str> = lower.chars().map(letter_name).collect();
    let mut s = String::new();
    for (k, n) in names.iter().enumerate() {
        if k + 1 < names.len() {
            s.push_str(&n.replace('ˈ', "ˌ"));
        } else {
            s.push_str(n);
        }
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Letters to sounds

#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Cons,
    Vowel,
}

#[derive(Clone, Debug)]
struct Unit {
    k: K,
    ph: String,
    /// Vowel letter without accent; for consonants a tag.
    v: char,
    /// Accent: 'a' acute, 'c' circumflex, 't' tilde, 'g' grave, ' ' none.
    acc: char,
    nucleus: bool,
    /// Vowel followed by a nasal m/n that closes the syllable.
    nasal: bool,
}

fn cons(ph: &str, tag: char) -> Unit {
    Unit { k: K::Cons, ph: ph.to_string(), v: tag, acc: ' ', nucleus: false, nasal: false }
}

fn vowel_info(c: char) -> Option<(char, char)> {
    Some(match c {
        'a' | 'e' | 'i' | 'o' | 'u' => (c, ' '),
        'á' => ('a', 'a'),
        'à' => ('a', 'g'),
        'â' => ('a', 'c'),
        'ã' => ('a', 't'),
        'é' => ('e', 'a'),
        'ê' => ('e', 'c'),
        'í' => ('i', 'a'),
        'ó' => ('o', 'a'),
        'ô' => ('o', 'c'),
        'õ' => ('o', 't'),
        'ú' => ('u', 'a'),
        'ü' => ('u', ' '),
        _ => return None,
    })
}

fn is_v(c: char) -> bool {
    vowel_info(c).is_some()
}

fn word(lower: &str) -> String {
    let w: Vec<char> = lower.chars().collect();
    let n = w.len();
    if n == 0 {
        return String::new();
    }
    let at = |i: usize| -> char { if i < n { w[i] } else { ' ' } };
    let front = |c: char| matches!(c, 'e' | 'i' | 'é' | 'ê' | 'í');
    let mut u: Vec<Unit> = Vec::new();
    let mut i = 0;
    while i < n {
        let c = w[i];
        let nx = at(i + 1);
        if let Some((b, acc)) = vowel_info(c) {
            u.push(Unit { k: K::Vowel, ph: String::new(), v: b, acc, nucleus: false, nasal: false });
            i += 1;
            continue;
        }
        if c == 'y' {
            u.push(Unit { k: K::Vowel, ph: String::new(), v: 'i', acc: ' ', nucleus: false, nasal: false });
            i += 1;
            continue;
        }
        match c {
            'c' => {
                if nx == 'h' {
                    u.push(cons("ʃ", 'x'));
                    i += 2;
                } else if front(nx) {
                    u.push(cons("s", 'C'));
                    i += 1;
                } else {
                    u.push(cons("k", 'k'));
                    i += 1;
                }
            }
            'ç' => {
                u.push(cons("s", 'C'));
                i += 1;
            }
            'g' => {
                if nx == 'u' && front(at(i + 2)) {
                    u.push(cons("ɡ", 'g'));
                    i += 2;
                } else if front(nx) {
                    u.push(cons("ʒ", 'j'));
                    i += 1;
                } else if nx == 'u' && is_v(at(i + 2)) {
                    u.push(cons("ɡw", 'g'));
                    i += 2;
                } else {
                    u.push(cons("ɡ", 'g'));
                    i += 1;
                }
            }
            'q' => {
                if nx == 'u' && front(at(i + 2)) {
                    u.push(cons("k", 'k'));
                    i += 2;
                } else if nx == 'u' {
                    u.push(cons("kw", 'k'));
                    i += 2;
                } else {
                    u.push(cons("k", 'k'));
                    i += 1;
                }
            }
            'h' => {
                i += 1;
            }
            'l' => {
                if nx == 'h' {
                    u.push(cons("lj", 'L'));
                    i += 2;
                } else if nx == 'l' {
                    u.push(cons("l", 'l'));
                    i += 2;
                } else {
                    u.push(cons("l", 'l'));
                    i += 1;
                }
            }
            'n' => {
                if nx == 'h' {
                    u.push(cons("ɲ", 'N'));
                    i += 2;
                } else {
                    u.push(cons("n", 'n'));
                    i += 1;
                }
            }
            'm' => {
                u.push(cons("m", 'm'));
                i += 1;
            }
            'r' => {
                if nx == 'r' {
                    u.push(cons("x", 'R'));
                    i += 2;
                } else {
                    u.push(cons("r", 'r'));
                    i += 1;
                }
            }
            's' => {
                if nx == 's' || (nx == 'c' && front(at(i + 2))) {
                    u.push(cons("s", 'S'));
                    i += 2;
                } else {
                    u.push(cons("s", 's'));
                    i += 1;
                }
            }
            'x' => {
                let prev = if i > 0 { w[i - 1] } else { ' ' };
                let ph = if i == 0 || prev == 'i' || (i >= 2 && is_v(w[i - 2]) && (prev == 'u')) {
                    "ʃ"
                } else if prev == 'e' && i == 1 && is_v(nx) {
                    "z"
                } else if prev == 'e' && !is_v(nx) {
                    if nx == 'c' && front(at(i + 2)) {
                        i += 1;
                    }
                    "s"
                } else {
                    "ks"
                };
                u.push(cons(ph, 'X'));
                i += 1;
            }
            'z' => {
                u.push(cons("z", 'z'));
                i += 1;
            }
            'j' => {
                u.push(cons("ʒ", 'j'));
                i += 1;
            }
            'b' | 'd' | 'f' | 'k' | 'p' | 't' | 'v' | 'w' => {
                let ph = c.to_string();
                u.push(cons(&ph, c));
                i += if nx == c { 2 } else { 1 };
            }
            _ => {
                i += 1;
            }
        }
    }

    let m = u.len();
    // Nasal vowels: m/n closing a syllable (before a consonant or at the end).
    for x in 0..m {
        if u[x].k == K::Vowel && x + 1 < m && (u[x + 1].v == 'm' || u[x + 1].v == 'n') {
            let after = u.get(x + 2);
            if after.map(|a| a.k == K::Cons).unwrap_or(true) {
                u[x].nasal = true;
            }
        }
    }

    // Syllable nuclei.
    let mut x = 0;
    while x < m {
        if u[x].k != K::Vowel {
            x += 1;
            continue;
        }
        let s = x;
        while x < m && u[x].k == K::Vowel {
            x += 1;
        }
        for y in s..x {
            let v = u[y].v;
            let weak = (v == 'i' || v == 'u') && u[y].acc == ' ';
            if y == s {
                u[y].nucleus = true;
                continue;
            }
            // sa-iu: a weak vowel before a final weak vowel carries the syllable.
            if weak && y + 1 < x && y + 2 == x {
                let nv = u[y + 1].v;
                if (nv == 'i' || nv == 'u') && nv != v && u[y + 1].acc == ' ' {
                    u[y].nucleus = true;
                    continue;
                }
            }
            let pv = u[y - 1].v;
            let pacc = u[y - 1].acc;
            // ão, ãe, õe: one nasal diphthong.
            if pacc == 't' && (v == 'o' || v == 'e') {
                continue;
            }
            if !weak {
                u[y].nucleus = true;
                continue;
            }
            let pweak = (pv == 'i' || pv == 'u') && pacc == ' ';
            if pweak && !u[y - 1].nucleus {
                u[y].nucleus = true;
                continue;
            }
            let closes = matches!(u.get(y + 1), Some(c) if c.k == K::Cons && c.v != 's' && c.v != 'S')
                && u.get(y + 2).is_none();
            if pweak && pv != v && !closes {
                // iu, ui: falling (but ju-iz)
                continue;
            }
            // Weak vowel after another vowel: falling diphthong, unless it begins a closed
            // syllable (ra-iz, sa-ir, a-in-da) or comes before nh (campa-i-nha).
            let closed = match u.get(y + 1) {
                Some(c) if c.k == K::Cons => {
                    let onset = "bkdfgptvC".contains(c.v)
                        && u.get(y + 2).map(|d| d.v == 'r' || d.v == 'l').unwrap_or(false);
                    c.v == 'N'
                        || (!onset
                            && c.v != 's'
                            && c.v != 'S'
                            && u.get(y + 2).map(|d| d.k == K::Cons).unwrap_or(true))
                }
                _ => false,
            };
            u[y].nucleus = closed;
        }
    }
    let nuclei: Vec<usize> = (0..m).filter(|&x| u[x].k == K::Vowel && u[x].nucleus).collect();
    if nuclei.is_empty() {
        return u.iter().map(|x| x.ph.clone()).collect();
    }
    let ns = nuclei.len();

    // Stress.
    let mut stress = None;
    for (k, &p) in nuclei.iter().enumerate() {
        if matches!(u[p].acc, 'a' | 'c') {
            stress = Some(k);
        }
    }
    if stress.is_none() {
        for (k, &p) in nuclei.iter().enumerate() {
            if u[p].acc == 't' {
                stress = Some(k);
            }
        }
    }
    let stress = stress.unwrap_or_else(|| {
        if ns == 1 {
            return 0;
        }
        let s: String = w.iter().collect();
        let t = s.trim_end_matches('s');
        let penult = t.ends_with('a')
            || t.ends_with('e')
            || t.ends_with('o')
            || s.ends_with("em")
            || s.ends_with("ens")
            || s.ends_with("am");
        // A final weak vowel after another vowel (comprei, pagou) is part of the last syllable.
        if penult { ns - 2 } else { ns - 1 }
    });
    let sp = nuclei[stress];
    let mut marks = vec![' '; ns];
    marks[stress] = 'ˈ';
    if ns >= 3 && stress >= 1 {
        marks[0] = 'ˌ';
        let mut k = 2;
        while k + 2 <= stress {
            marks[k] = 'ˌ';
            k += 2;
        }
    }
    let syl_of = |x: usize| nuclei.iter().position(|&p| p == x);
    let last_nucleus = *nuclei.last().unwrap();

    // Write.
    let mut out = String::new();
    let mut x = 0;
    while x < m {
        let un = &u[x];
        let prev = if x > 0 { Some(&u[x - 1]) } else { None };
        let next = u.get(x + 1);
        if un.k == K::Cons {
            let pv = matches!(prev, Some(p) if p.k == K::Vowel);
            let nv = matches!(next, Some(p) if p.k == K::Vowel);
            // Sound of the next vowel, for t/d before i.
            let next_i = match next {
                Some(p) if p.k == K::Vowel => {
                    p.v == 'i' || (p.v == 'e' && x + 1 != sp && final_e(&u, x + 1))
                }
                _ => false,
            };
            let ph: String = match un.v {
                't' => if next_i || x + 1 == m { "ʧ".into() } else { "t".into() },
                'd' => if next_i { "ʤ".into() } else { "d".into() },
                's' => {
                    if x + 1 == m {
                        "S".into()
                    } else if (pv && nv)
                        || matches!(next, Some(p) if p.k == K::Cons && "bdgvzjmnlrRL".contains(p.v))
                    {
                        "z".into()
                    } else {
                        "s".into()
                    }
                }
                'z' => if x + 1 == m { "S".into() } else { "z".into() },
                'r' => {
                    let after_cons = matches!(prev, Some(p) if p.k == K::Cons);
                    if x == 0 || matches!(prev, Some(p) if p.k == K::Cons && "nls".contains(p.v)) {
                        "x".into()
                    } else if x + 1 == m {
                        "r".into()
                    } else if nv {
                        if after_cons { "r".into() } else { "ɾ".into() }
                    } else {
                        "ɾə".into()
                    }
                }
                'l' => {
                    if nv { "l".into() } else { String::new() }
                }
                'm' | 'n' => {
                    if matches!(prev, Some(p) if p.k == K::Vowel && p.nasal) {
                        // Written with the vowel.
                        String::new()
                    } else {
                        un.ph.clone()
                    }
                }
                _ => un.ph.clone(),
            };
            out.push_str(&ph);
            x += 1;
            continue;
        }
        // Vowel.
        let k = syl_of(x);
        if !un.nucleus {
            // Second half of a falling diphthong, written with its nucleus (see below).
            x += 1;
            continue;
        }
        let k = k.unwrap();
        let stressed = x == sp;
        let mark = marks[k];
        if mark != ' ' {
            out.push(mark);
        }
        // Falling diphthong partner.
        let glide = next.filter(|g| g.k == K::Vowel && !g.nucleus).map(|g| (g.v, g.acc));
        let after_glide = if glide.is_some() { u.get(x + 2) } else { next };
        let coda_l = matches!(after_glide, Some(c) if c.k == K::Cons && c.v == 'l')
            && !matches!(u.get(if glide.is_some() { x + 3 } else { x + 2 }), Some(v) if v.k == K::Vowel);
        let is_final = x == last_nucleus && !stressed;
        let final_tail: String = u[x + 1..]
            .iter()
            .map(|c| c.v)
            .collect();
        let s: String = match (un.v, glide) {
            ('a', Some(('i', _))) => "I".into(),
            ('a', Some(('u', _))) => "W".into(),
            ('a', Some(('o', _))) => "ɐ̃ʊ̃".into(),
            ('e', Some(('i', _))) => "A".into(),
            ('e', Some(('u', _))) => if un.acc == 'a' { "ɛʊ".into() } else { "eʊ".into() },
            ('o', Some(('i', _))) => "oɪ".into(),
            ('o', Some(('u', _))) => "ow".into(),
            ('o', Some(('e', _))) if un.acc == 't' => "õj".into(),
            ('a', Some(('e', _))) if un.acc == 't' => "ɐ̃y".into(),
            ('u', Some(('i', _))) => "uj".into(),
            ('i', Some(('u', _))) => "iʊ".into(),
            (v, _) => {
                let mut q = vowel_sound(&u, x, stressed, is_final, &final_tail, lower);
                if coda_l {
                    q = match v {
                        'a' => "W".into(),
                        'e' => format!("{}ʊ", q),
                        'i' => "iʊ".into(),
                        'o' if stressed && un.acc != ' ' && x + 2 < m => format!("{}l", q),
                        'o' => if x + 2 >= m { "ɔl".into() } else { "ow".into() },
                        'u' if stressed && un.acc != ' ' && x + 2 < m => "ul".into(),
                        'u' => "uw".into(),
                        _ => q,
                    };
                }
                q
            }
        };
        out.push_str(&s);
        // Nasal coda written after the vowel.
        if un.nasal && glide.is_none() {
            let nas = &u[x + 1];
            let following = u.get(x + 2);
            let end = following.is_none() || (following.map(|f| f.v == 's').unwrap_or(false) && x + 3 == m);
            if end && un.v == 'a' && nas.v == 'm' && !stressed {
                // -am: ão
                out.push_str("ʊ̃");
            } else if matches!(following, Some(f) if f.v == 'p' || f.v == 'b') {
                out.push('m');
            } else {
                out.push('ŋ');
            }
        }
        x += if glide.is_some() { 2 } else { 1 };
    }
    out
}

/// True if vowel `x` is a final unstressed e (alone or before s).
fn final_e(u: &[Unit], x: usize) -> bool {
    let m = u.len();
    u[x].v == 'e' && u[x].acc == ' ' && (x + 1 == m || (x + 2 == m && u[m - 1].v == 's'))
}

fn vowel_sound(u: &[Unit], x: usize, stressed: bool, is_final: bool, tail: &str, w: &str) -> String {
    let un = &u[x];
    let next = u.get(x + 1);
    let nasal_next = matches!(next, Some(c) if c.k == K::Cons && (c.v == 'm' || c.v == 'n' || c.v == 'N'));
    if un.nasal {
        return match un.v {
            'a' => "ɐ̃".into(),
            'e' => "A".into(),
            'i' => "i".into(),
            'o' => "o".into(),
            'u' => "ũ".into(),
            _ => String::new(),
        };
    }
    let final_syl = tail.chars().all(|c| c == 's' || c == 'S');
    let vafter = u[x..].iter().filter(|c| c.k == K::Vowel).count();
    if stressed {
        return match (un.v, un.acc) {
            ('a', 't') => "ɐ̃".into(),
            ('o', 't') => "õ".into(),
            ('a', 'c') => if nasal_next { "ɐ̃".into() } else { "a".into() },
            ('a', _) => if nasal_next { "ɐ̃".into() } else { "a".into() },
            ('u', 'a') if nasal_next => "u\u{303}".into(),
            ('u', ' ') if matches!(next, Some(c) if c.v == 'N') => "u\u{303}".into(),
            ('e', 'a') => "ɛ".into(),
            ('e', 'c') => "e".into(),
            ('o', 'a') => "ɔ".into(),
            ('o', 'c') => "o".into(),
            ('e', _) => e_quality(w, vafter, nasal_next).into(),
            ('o', _) => o_quality(w, vafter, nasal_next).into(),
            (v, _) => v.to_string(),
        };
    }
    // Unstressed.
    if is_final && final_syl {
        return match un.v {
            'a' => if un.acc == 't' { "ɐ̃".into() } else { "æ".into() },
            'e' => "y".into(),
            'o' => "ʊ".into(),
            v => v.to_string(),
        };
    }
    // After the stress, before the final syllable (pá-gi-na, sá-ba-do): a is æ.
    let in_last = !u[x + 1..].iter().any(|c| c.k == K::Vowel);
    let after_stress = !in_last && u[..x].iter().any(|c| c.k == K::Vowel && c.nucleus && c.acc != ' ' && c.acc != 't');
    match un.v {
        'a' => {
            if un.acc == 't' || matches!(next, Some(c) if c.v == 'N') {
                "ɐ̃".into()
            } else if nasal_next || after_stress {
                "æ".into()
            } else {
                "a".into()
            }
        }
        // Unstressed i/u before a vowel after the stress glide: ó-rio, fár-ma-cia.
        'i' if after_stress && matches!(next, Some(c) if c.k == K::Vowel) => "j".into(),
        v => v.to_string(),
    }
}

/// Stressed e without an accent: open unless the ending is one that is closed.
fn ending_matches(w: &str, e: &str, vafter: usize) -> bool {
    w.ends_with(e) && e.chars().filter(|c| "aeiouáéíóú".contains(*c)).count() == vafter
}

fn e_quality(w: &str, vafter: usize, nasal_next: bool) -> &'static str {
    if nasal_next {
        return "e";
    }
    const CLOSED: &[&str] = &[
        "eza", "ezas", "ez", "es", "er", "ete", "etes", "ede", "edo", "edro", "ega", "ego", "eba",
        "ebe", "eja", "ejo", "elho", "elha", "esa", "eso", "eio", "eia", "ecer", "era", "eram",
        "erca", "erça", "exto", "exta", "eça", "eço", "erde", "erdes", "eta", "etas", "eto",
        "etos", "erno", "ernos", "erda",
    ];
    for e in CLOSED {
        if ending_matches(w, e, vafter) {
            return "e";
        }
    }
    "ɛ"
}

/// Stressed o without an accent: open unless the ending is one that is closed.
fn o_quality(w: &str, vafter: usize, nasal_next: bool) -> &'static str {
    if nasal_next {
        return "o";
    }
    const CLOSED: &[&str] = &[
        "or", "ores", "oso", "ovo", "oço", "oze", "orto", "olo", "ome", "oa", "oas", "orpo", "orno", "osto", "ostos", "orro", "orros", "ora", "oras", "ogo",
        "ogos", "orco",
        "ouro", "oz", "ou",
    ];
    for e in CLOSED {
        if ending_matches(w, e, vafter) {
            return "o";
        }
    }
    "ɔ"
}

// ---------------------------------------------------------------------------------------------
// Numbers

const UNITS: [&str; 20] = [
    "zˈɛɾʊ", "ˈũŋ", "dˈoɪS", "trˈeS", "kwˈatrʊ", "sˈiŋkʊ", "sˈAS", "sˈɛʧy", "ˈoɪtʊ", "nˈɔvy",
    "dˈɛS", "ˈoŋzy", "dˈozy", "trˈezy", "kˌatˈoɾəzy", "kˈiŋzy", "dˌezesˈAS", "dˌezesˈɛʧy",
    "dˌezˈoɪtʊ", "dˌezenˈɔvy",
];
const TENS: [&str; 10] = [
    "", "", "vˈiŋʧy", "trˈiŋtæ", "kwˌaɾˈAŋtæ", "sˌiŋkwˈAŋtæ", "sˌesˈAŋtæ", "sˌetˈAŋtæ",
    "ˌoɪtˈAŋtæ", "nˌovˈAŋtæ",
];
const HUNDREDS: [&str; 10] = [
    "", "sˈAŋtʊ", "dˌuzˈAŋtʊS", "trˌezˈAŋtʊS", "kwˈatrʊsˈAŋtʊS", "kˌiɲˈAŋtʊS", "sˌAsˈAŋtʊS",
    "sˈɛʧysˈAŋtʊS", "ˈoɪtʊsˈAŋtʊS", "nˈɔvysˈAŋtʊS",
];

fn below_100(n: usize, out: &mut Vec<String>) {
    if n < 20 {
        out.push(UNITS[n].to_string());
        return;
    }
    let t = TENS[n / 10];
    if n % 10 == 0 {
        out.push(t.to_string());
    } else {
        out.push(format!("{}i{}", t, UNITS[n % 10]));
    }
}

fn drop_first_secondary(s: &str) -> String {
    match s.find('ˌ') {
        Some(p) if p < s.find('ˈ').unwrap_or(usize::MAX) => {
            let mut t = s.to_string();
            t.remove(p);
            t
        }
        _ => s.to_string(),
    }
}

fn below_1000(n: usize, out: &mut Vec<String>) {
    if n == 100 {
        out.push("sˈAŋ".into());
        return;
    }
    if n >= 100 {
        let rest = n % 100;
        if rest == 0 {
            out.push(HUNDREDS[n / 100].to_string());
            return;
        }
        let mut sub = Vec::new();
        below_100(rest, &mut sub);
        let first = sub.remove(0);
        let h = HUNDREDS[n / 100].trim_end_matches('S');
        let sec = first.starts_with('ˌ') || first[..first.find('ˈ').unwrap_or(0)].contains('ˌ');
        if n / 100 == 1 {
            if sec {
                out.push("sˈAŋtuˌi".into());
                out.push(drop_first_secondary(&first));
            } else {
                out.push("sˈAŋtui".into());
                out.push(first);
            }
        } else if first.starts_with('ˌ') || first[..first.find('ˈ').unwrap_or(0)].contains('ˌ') {
            out.push(format!("{}zˌi", h));
            out.push(drop_first_secondary(&first));
        } else {
            out.push(format!("{}zi", h));
            out.push(first);
        }
        out.extend(sub);
        return;
    }
    below_100(n, out);
}

fn cardinal(n: usize, out: &mut Vec<String>) {
    if n >= 1_000_000 {
        let m = n / 1_000_000;
        if m == 1 {
            out.push("ˈũmiljˈɐ̃ʊ̃".into());
        } else {
            cardinal(m, out);
            out.push("miljˈõjS".into());
        }
        if n % 1_000_000 != 0 {
            cardinal(n % 1_000_000, out);
        }
        return;
    }
    if n >= 1000 {
        let t = n / 1000;
        if t > 1 {
            below_1000(t, out);
        }
        out.push("mˈiʊ".into());
        let rest = n % 1000;
        if rest != 0 {
            if rest < 100 {
                out.push("i".into());
                below_100(rest, out);
            } else {
                let k = out.len();
                below_1000(rest, out);
                // After "mil" the next word loses its first secondary stress.
                out[k] = drop_first_secondary(&out[k]);
            }
        }
        return;
    }
    below_1000(n, out);
}

fn number_words(digits: &str, suffix: Option<char>) -> Vec<String> {
    if let Some(s) = suffix {
        let n: usize = digits.parse().unwrap_or(0);
        let m = match n {
            1 => "prˌimˈAɾʊ",
            2 => "sˌeɡˈũŋdʊ",
            3 => "tˌeɾəsˈAɾʊ",
            4 => "kwˈaɾətʊ",
            5 => "kˈiŋtʊ",
            6 => "sˈestʊ",
            7 => "sˈɛʧimʊ",
            8 => "ˌoɪtˈavʊ",
            9 => "nˈɔnʊ",
            10 => "dˈɛsimʊ",
            _ => "",
        };
        if !m.is_empty() {
            let mut w = m.to_string();
            if s == 'ª' {
                w = w.trim_end_matches('ʊ').to_string() + "æ";
            }
            return vec![w];
        }
    }
    let mut words = Vec::new();
    let trimmed = digits.trim_start_matches('0');
    for _ in 0..(digits.len() - trimmed.len()) {
        words.push(UNITS[0].to_string());
    }
    if !trimmed.is_empty() {
        if trimmed.len() > 12 {
            for c in trimmed.chars() {
                words.push(UNITS[c.to_digit(10).unwrap() as usize].to_string());
            }
        } else {
            cardinal(trimmed.parse().unwrap(), &mut words);
        }
    }
    // Two-word numbers: the hundreds' joining "i" belongs to the word before.
    words
}

#[cfg(test)]
mod tests {
    use super::phonemes;

    #[test]
    fn basics() {
        assert_eq!(phonemes("Abri o Chrome."), "abrˈi ʊ krˈowmi.");
        assert_eq!(phonemes("São 14:30."), "sɐ̃ʊ̃ kˌatˈoɾəzy:trˈiŋtæ.");
    }

    #[test]
    fn numbers() {
        assert_eq!(phonemes("2025"), "dˈoɪz mˈiʊ i vˈiŋʧyisˈiŋkʊ");
    }
}
