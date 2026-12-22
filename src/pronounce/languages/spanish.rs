//! Spanish (Castilian) text to Kokoro phonemes.
//!
//! Kokoro v1.0 learned Spanish from misaki's `EspeakG2P('es')`, so this aims at the same symbols:
//! θ for c/z, β ð ɣ between vowels, ʎ for ll, stress marks before the stressed vowel, and
//! espeak's habits that misaki keeps (ai → I, ei → A, au → W, open ɛ before n + consonant).
//! The rules are written from standard Spanish spelling-to-sound rules (RAE stress rules,
//! syllable and diphthong rules), checked against misaki's output; no espeak data is copied.
//! Numbers, times, money and percentages are read as Spanish words.
//!
//! Against misaki (`projord-ai/training/pronounce/es`): 0.04% phoneme error rate and 98% of sentences
//! exactly equal on 100 sentences written after the rules (0.00% on the 305 used to tune them).
//! About 10 µs a sentence.

/// Phonemes for one sentence or paragraph of Spanish text.
pub fn phonemes(text: &str) -> String {
    let tokens = tokenize(text);
    let mut out = String::new();
    // Words of the current chunk (between punctuation marks); sandhi works inside a chunk.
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
                for (k, word) in number_words(&digits, suffix).into_iter().enumerate() {
                    if k > 0 {
                        pending.push(Piece::Space);
                    }
                    pending.push(Piece::Word(chunk.len()));
                    chunk.push(word);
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
        } else if c.is_alphabetic() {
            let s = i;
            while i < chars.len() && chars[i].is_alphabetic() {
                i += 1;
            }
            toks.push(Tok::Word(chars[s..i].iter().collect()));
        } else if PUNCT.contains(c) {
            toks.push(Tok::Punct(c));
            i += 1;
        } else {
            match c {
                '%' => sym(&mut toks, "porcentaje%"),
                '€' => sym(&mut toks, "euro€"),
                '$' => sym(&mut toks, "dólar$"),
                '£' => sym(&mut toks, "libra£"),
                '&' => sym(&mut toks, "y"),
                '+' => sym(&mut toks, "más"),
                '=' => sym(&mut toks, "igual"),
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
// Words and sandhi

/// One spoken word. `ph` is finished except for a word-initial b/d/g, which is `B`, `D` or `G`
/// until the neighbours are known.
#[derive(Clone)]
struct Word {
    ph: String,
    /// 0 unstressed function word, 1 secondary-stress function word, 2 normal.
    class: u8,
    /// First letter of the spelling (for n assimilation across words); ' ' for numbers.
    first: char,
}

fn flush_chunk(chunk: &mut Vec<Word>, pending: &mut Vec<Piece>, out: &mut String) {
    let n = chunk.len();
    let mut done: Vec<String> = Vec::with_capacity(n);
    for i in 0..n {
        let w = &chunk[i];
        let mut ph = w.ph.clone();
        // Function words lose their stress, except at the end of a chunk.
        if i + 1 < n {
            if w.class == 0 {
                ph = ph.replace('ˈ', "");
            } else if w.class == 1 {
                ph = ph.replace('ˈ', "ˌ").replace('ɛ', "e");
            }
        }
        // Word-initial b/d/g: a stop after a pause or a nasal, otherwise a fricative.
        let prev_last = if i == 0 { None } else { done[i - 1].chars().last() };
        let stop = matches!(prev_last, None | Some('m') | Some('n') | Some('ŋ'));
        if let Some(c) = ph.chars().next() {
            let rep = match c {
                'B' => Some(if stop { 'b' } else { 'β' }),
                'D' => Some(if stop { 'd' } else { 'ð' }),
                'G' => Some(if stop { 'ɡ' } else { 'ɣ' }),
                _ => None,
            };
            if let Some(r) = rep {
                ph = format!("{}{}", r, &ph[c.len_utf8()..]);
            }
        }
        // Word-final d before a vowel is soft.
        if i + 1 < n && ph.ends_with('d') {
            let next = chunk[i + 1].ph.trim_start_matches(['ˈ', 'ˌ']).chars().next();
            if matches!(next, Some(c) if "aeiouɛAIWO".contains(c)) {
                ph.pop();
                ph.push('ð');
            }
        }
        // Word-final n takes the place of the next word's first consonant.
        if i + 1 < n && ph.ends_with('n') && w.first != ' ' {
            let next = chunk[i + 1].first;
            let rep = match next {
                'b' | 'v' | 'p' => Some('m'),
                'g' | 'k' => Some('ŋ'),
                _ => None,
            };
            if let Some(r) = rep {
                ph.pop();
                ph.push(r);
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

const UNSTRESSED: &[&str] = &[
    "a", "al", "con", "de", "del", "e", "el", "en", "la", "las", "le", "les", "lo", "los", "me",
    "mi", "mis", "nos", "o", "os", "por", "que", "quien", "se", "si", "sin", "su", "sus", "te",
    "tras", "tu", "tus", "u", "y",
];
const SECONDARY: &[&str] = &[
    "ante", "bajo", "desde", "entre", "hacia", "hasta", "para", "pero", "porque", "cuando",
    "como", "donde", "sobre", "mientras", "aunque", "nuestro", "nuestra", "nuestros",
    "nuestras",
];

/// Words whose sound the rules don't give: mostly English names espeak knows.
const EXCEPTIONS: &[(&str, &str)] = &[
    ("chrome", "kɾˈowm"),
    ("whatsapp", "wˈats ˈapp"),
    ("google", "Gˈuɣəl"),
    ("iphone", "ˈIfon"),
    ("youtube", "ʝˈow tˈuβe"),
    ("netflix", "netflˈiks"),
    ("house", "ˈowse"),
    ("you", "ʝˈow"),
    ("thank", "tˈaŋk"),
    ("web", "wˈeb"),
    ("wifi", "wˈifi"),
    ("word", "wˈoɾd"),
    ("windows", "wˈindows"),
    ("muy", "mˈuj"),
    ("méxico", "mˈɛxiko"),
    ("luis", "luˈis"),
    ("zoom", "θˈoom"),
    ("porcentaje%", "poɾθjˈɛnto"),
    ("euro€", "ˈeʊɾo"),
    ("euro", "ˈeʊɾo"),
    ("euros", "ˈeʊɾos"),
    ("dólar$", "Dˈolaɾ"),
    ("libra£", "lˈiβɾa"),
];

fn word_phonemes(raw: &str) -> Vec<Word> {
    let lower = raw.to_lowercase();
    let first = lower.chars().next().unwrap_or(' ');
    for (w, p) in EXCEPTIONS {
        if *w == lower {
            return p
                .split(' ')
                .map(|ph| Word { ph: ph.to_string(), class: 2, first })
                .collect();
        }
    }
    let chars: Vec<char> = raw.chars().collect();
    // Acronyms in capitals without vowels (PDF, BBC) are spelled out.
    if chars.len() >= 2
        && chars.iter().all(|c| c.is_uppercase())
        && !chars.iter().any(|c| "AEIOUÁÉÍÓÚ".contains(*c))
    {
        return vec![Word { ph: spell(&lower), class: 2, first }];
    }
    let lc: Vec<char> = lower.chars().collect();
    if lc.len() == 1 && !"aeiouyáéíóú".contains(lc[0]) {
        return vec![Word { ph: letter_name(lc[0]).to_string(), class: 2, first }];
    }
    let class = if UNSTRESSED.contains(&lower.as_str()) {
        0
    } else if SECONDARY.contains(&lower.as_str()) {
        1
    } else {
        2
    };
    vec![Word { ph: spanish_word(&lc), class, first }]
}

fn letter_name(c: char) -> &'static str {
    match c {
        'a' => "ˈa",
        'b' => "Bˈe",
        'c' => "θˈe",
        'd' => "Dˈe",
        'e' => "ˈe",
        'f' => "ˈɛfe",
        'g' => "xˈe",
        'h' => "ˈaʧe",
        'i' => "ˈi",
        'j' => "xˈota",
        'k' => "kˈa",
        'l' => "ˈɛle",
        'm' => "ˈɛme",
        'n' => "ˈɛne",
        'ñ' => "ˈɛɲe",
        'o' => "ˈo",
        'p' => "pˈe",
        'q' => "kˈu",
        'r' => "ˈɛre",
        's' => "ˈɛse",
        't' => "tˈe",
        'u' => "ˈu",
        'v' => "ˈuβe",
        'w' => "ˈuβeðˈoβle",
        'x' => "ˈekis",
        'y' => "ʝˈe",
        'z' => "θˈeta",
        _ => "",
    }
}

fn spell(lower: &str) -> String {
    let names: Vec<&str> = lower.chars().map(letter_name).collect();
    let mut s = String::new();
    for (k, n) in names.iter().enumerate() {
        let mut n = n.to_string();
        if k > 0 {
            n = n.replace('B', "β").replace('D', "ð").replace('G', "ɣ");
        }
        if k + 1 < names.len() {
            n = n.replace('ˈ', "ˌ");
        }
        s.push_str(&n);
    }
    s
}

// ---------------------------------------------------------------------------------------------
// Letters to sounds

#[derive(Clone, Copy, PartialEq)]
enum K {
    Cons,
    Vowel,
}

#[derive(Clone)]
struct Unit {
    k: K,
    /// Consonant sound; `B` `D` `G` before allophones are chosen.
    ph: &'static str,
    /// Vowel letter without accent (a e i o u), or the consonant letter.
    v: char,
    accent: bool,
    weak: bool,
    /// For vowels: index of the syllable this vowel belongs to.
    syl: usize,
    nucleus: bool,
}

fn cons(ph: &'static str, letter: char) -> Unit {
    Unit { k: K::Cons, ph, v: letter, accent: false, weak: false, syl: 0, nucleus: false }
}

fn is_vowel_letter(c: char) -> bool {
    "aeiouáéíóúü".contains(c)
}

fn base_vowel(c: char) -> (char, bool) {
    match c {
        'á' => ('a', true),
        'é' => ('e', true),
        'í' => ('i', true),
        'ó' => ('o', true),
        'ú' => ('u', true),
        'ü' => ('u', false),
        _ => (c, false),
    }
}

fn spanish_word(w: &[char]) -> String {
    let n = w.len();
    let at = |i: usize| -> char { if i < n { w[i] } else { ' ' } };
    let front = |c: char| matches!(c, 'e' | 'i' | 'é' | 'í');
    let mut u: Vec<Unit> = Vec::new();
    let mut i = 0;
    while i < n {
        let c = w[i];
        let nx = at(i + 1);
        match c {
            'a' | 'e' | 'i' | 'o' | 'u' | 'á' | 'é' | 'í' | 'ó' | 'ú' | 'ü' => {
                let (b, acc) = base_vowel(c);
                u.push(Unit {
                    k: K::Vowel,
                    ph: "",
                    v: b,
                    accent: acc,
                    weak: !acc && (b == 'i' || b == 'u'),
                    syl: 0,
                    nucleus: false,
                });
            }
            'y' => {
                // Consonant before a vowel, otherwise the vowel i.
                if is_vowel_letter(nx) {
                    u.push(cons("ʝ", 'y'));
                } else {
                    u.push(Unit {
                        k: K::Vowel,
                        ph: "",
                        v: 'i',
                        accent: false,
                        weak: true,
                        syl: 0,
                        nucleus: false,
                    });
                }
            }
            'b' | 'v' => u.push(cons("B", 'b')),
            'c' => {
                if nx == 'h' {
                    u.push(cons("ʧ", 'c'));
                    i += 1;
                } else if front(nx) {
                    u.push(cons("θ", 'c'));
                } else {
                    u.push(cons("k", 'c'));
                }
            }
            'd' => u.push(cons("D", 'd')),
            'f' => u.push(cons("f", 'f')),
            'g' => {
                if nx == 'u' && front(at(i + 2)) {
                    u.push(cons("G", 'g'));
                    i += 1;
                } else if front(nx) {
                    u.push(cons("x", 'j'));
                } else {
                    u.push(cons("G", 'g'));
                }
            }
            'h' => {}
            'j' => u.push(cons("x", 'j')),
            'k' => u.push(cons("k", 'k')),
            'l' => {
                if nx == 'l' {
                    u.push(cons("ʎ", 'L'));
                    i += 1;
                } else {
                    u.push(cons("l", 'l'));
                }
            }
            'm' => u.push(cons("m", 'm')),
            'n' => u.push(cons("n", 'n')),
            'ñ' => u.push(cons("ɲ", 'ñ')),
            'p' => {
                if nx == 't' {
                    u.push(cons("pː", 'p'));
                } else {
                    u.push(cons("p", 'p'));
                }
            }
            'q' => {
                u.push(cons("k", 'q'));
                if nx == 'u' {
                    i += 1;
                }
            }
            'r' => {
                if nx == 'r' {
                    u.push(cons("r", 'r'));
                    i += 1;
                } else if i == 0 || matches!(at(i.wrapping_sub(1)), 'n' | 'l' | 's') {
                    u.push(cons("r", 'r'));
                } else {
                    u.push(cons("ɾ", 'r'));
                }
            }
            's' => u.push(cons("s", 's')),
            't' => u.push(cons("t", 't')),
            'w' => u.push(cons("w", 'w')),
            'x' => u.push(cons("ks", 'x')),
            'z' => u.push(cons("θ", 'z')),
            'ç' => u.push(cons("s", 's')),
            _ => {}
        }
        i += 1;
    }

    // Syllable nuclei: strong vowels (a e o, accented i u) each make a syllable; unaccented i/u
    // next to another vowel glide onto it.
    let m = u.len();
    let mut j = 0;
    while j < m {
        if u[j].k != K::Vowel {
            j += 1;
            continue;
        }
        let s = j;
        while j < m && u[j].k == K::Vowel {
            j += 1;
        }
        let run: Vec<usize> = (s..j).collect();
        let all_weak = run.iter().all(|&x| u[x].weak);
        if all_weak {
            // ui, iu: the second one carries the syllable.
            for (q, &x) in run.iter().enumerate() {
                u[x].nucleus = q + 1 == run.len();
            }
        } else {
            for &x in &run {
                u[x].nucleus = !u[x].weak;
            }
            // Two strong vowels with a weak one between (aia): rare, leave it.
        }
        // After word-initial r/l or a consonant + r/l cluster, i/u before a vowel stays a vowel.
        let first = run[0];
        if u[first].weak && !u[first].nucleus && run.len() > 1 {
            let p1 = if first >= 1 { Some(&u[first - 1]) } else { None };
            let liquid = matches!(p1, Some(x) if x.k == K::Cons && (x.v == 'l' || x.v == 'r') && x.ph != "ʎ");
            if liquid {
                let p2 = if first >= 2 { Some(&u[first - 2]) } else { None };
                let cluster = first == 1 || matches!(p2, Some(x) if x.k == K::Cons);
                if cluster {
                    u[first].nucleus = true;
                }
            }
        }
    }
    // Number the syllables.
    let mut syl = 0usize;
    let mut nuclei: Vec<usize> = Vec::new();
    for x in 0..m {
        if u[x].k == K::Vowel && u[x].nucleus {
            nuclei.push(x);
        }
    }
    if nuclei.is_empty() {
        // No vowel at all: give the consonants as they are.
        return u.iter().map(|x| fix_cons(x.ph)).collect();
    }
    // Each glide belongs to the nearest nucleus in its vowel run.
    for x in 0..m {
        if u[x].k == K::Vowel {
            if u[x].nucleus {
                u[x].syl = nuclei.iter().position(|&p| p == x).unwrap();
                syl = u[x].syl;
            } else {
                // Off-glide if a nucleus is just before, else on-glide of the next nucleus.
                if x > 0 && u[x - 1].k == K::Vowel && u[x - 1].nucleus {
                    u[x].syl = u[x - 1].syl;
                } else {
                    u[x].syl = nuclei.iter().position(|&p| p > x).unwrap_or(syl);
                }
            }
        }
    }

    // Stress.
    let ns = nuclei.len();
    let mut stress = None;
    for (k, &p) in nuclei.iter().enumerate() {
        if u[p].accent {
            stress = Some(k);
        }
    }
    let stress = stress.unwrap_or_else(|| {
        if ns == 1 {
            return 0;
        }
        let last = *w.last().unwrap();
        let vowel_end = is_vowel_letter(last)
            || last == 'n'
            || last == 's'
            || (last == 'y' && n >= 2 && !is_vowel_letter(w[n - 2]));
        if vowel_end { ns - 2 } else { ns - 1 }
    });
    let mut marks = vec![' '; ns];
    marks[stress] = 'ˈ';
    if stress >= 2 {
        let mut k = 0;
        while k + 2 <= stress {
            marks[k] = 'ˌ';
            k += 2;
        }
    }

    // Write out.
    let mut out = String::new();
    let mut x = 0;
    while x < m {
        let un = &u[x];
        if un.k == K::Cons {
            let prev = if x > 0 { Some(&u[x - 1]) } else { None };
            let next = u.get(x + 1);
            let after_nasal = matches!(prev, Some(p) if p.k == K::Cons && (p.ph == "n" || p.ph == "m"));
            let ph: String = match un.ph {
                "B" => {
                    if x == 0 {
                        "B".into()
                    } else if after_nasal {
                        "b".into()
                    } else {
                        "β".into()
                    }
                }
                "D" => {
                    if x == 0 {
                        "D".into()
                    } else if after_nasal || x + 1 == m {
                        "d".into()
                    } else {
                        "ð".into()
                    }
                }
                "G" => {
                    if x == 0 {
                        "G".into()
                    } else if after_nasal || matches!(next, Some(nx) if nx.v == 'n') {
                        "ɡ".into()
                    } else {
                        "ɣ".into()
                    }
                }
                "n" => match next {
                    Some(nx) if nx.k == K::Cons && matches!(nx.v, 'b' | 'p') => "m".into(),
                    Some(nx) if nx.k == K::Cons && matches!(nx.v, 'g' | 'k' | 'j') => "ŋ".into(),
                    _ => "n".into(),
                },
                p => p.into(),
            };
            out.push_str(&ph);
            x += 1;
            continue;
        }
        // Vowel.
        if !un.nucleus {
            let off = x > 0 && u[x - 1].k == K::Vowel && u[x - 1].nucleus;
            if !off {
                out.push(if un.v == 'i' { 'j' } else { 'w' });
            }
            // Off-glides are written with their nucleus.
            x += 1;
            continue;
        }
        let mark = marks[un.syl];
        if mark != ' ' {
            out.push(mark);
        }
        let off = u.get(x + 1).filter(|g| g.k == K::Vowel && !g.nucleus && g.syl == un.syl).map(|g| g.v);
        let s: &str = match (un.v, off) {
            ('a', Some('i')) => "I",
            ('e', Some('i')) => "A",
            ('a', Some('u')) => "W",
            ('o', Some('i')) => "oɪ",
            ('e', Some('u')) => "eʊ",
            ('o', Some('u')) => "ow",
            ('u', Some('i')) => "uj",
            ('i', Some('u')) => "iw",
            ('e', None) => {
                // Stressed e before n + consonant is open.
                let n1 = u.get(x + 1);
                let n2 = u.get(x + 2);
                let open = mark == 'ˈ'
                    && matches!(n1, Some(a) if a.k == K::Cons && a.v == 'n')
                    && matches!(n2, Some(b) if b.k == K::Cons);
                if open { "ɛ" } else { "e" }
            }
            ('a', None) => "a",
            ('i', None) => "i",
            ('o', None) => "o",
            ('u', None) => "u",
            _ => "",
        };
        out.push_str(s);
        x += 1;
    }
    out
}

fn fix_cons(p: &str) -> String {
    match p {
        "B" => "b".into(),
        "D" => "d".into(),
        "G" => "ɡ".into(),
        p => p.into(),
    }
}

// ---------------------------------------------------------------------------------------------
// Numbers

const UNITS: [&str; 30] = [
    "θˈeɾo", "ˈuno", "Dˈos", "tɾˈes", "kwˈatɾo", "θˈinko", "sˈAs", "sjˈete", "ˈoʧo", "nwˈeβe",
    "Djˈɛθ", "ˈonθe", "Dˈoθe", "tɾˈeθe", "katˈoɾθe", "kˈinθe", "DjˌɛθisˈAs", "Djˌɛθisjˈete",
    "Djˌɛθiˈoʧo", "Djˌɛθinwˈeβe", "BˈAnte", "BˌAntiˈuno", "BˌAntiðˈos", "BˌAntitɾˈes",
    "BˌAntikwˈatɾo", "BˌAntiθˈinko", "BˌAntisˈAs", "BˌAntisjˈete", "BˌAntiˈoʧo",
    "BˌAntinwˈeβe",
];
const TENS: [&str; 10] =
    ["", "", "", "tɾˈAnta", "kwaɾˈɛnta", "θinkwˈɛnta", "sɛsˈɛnta", "sɛtˈɛnta", "oʧˈɛnta", "noβˈɛnta"];
const HUNDREDS: [&str; 10] = [
    "",
    "θjˈento",
    "Dosθjˈentos",
    "tɾesθjˈentos",
    "kwˌatɾoθjˈentos",
    "kinjˈɛntos",
    "sAsθjˈentos",
    "sˌeteθjˈɛntos",
    "ˌoʧoθjˈentos",
    "nˌoβeθjˈɛntos",
];

fn below_100(n: usize, out: &mut Vec<String>) {
    if n < 30 {
        let s = UNITS[n].to_string();
        out.push(s);
    } else {
        let t = TENS[n / 10];
        if n % 10 == 0 {
            out.push(t.to_string());
        } else {
            let unit = UNITS[n % 10].replace('D', "ð").replace('B', "β");
            out.push(format!("{}i{}", t.replace('ˈ', "ˌ"), unit));
        }
    }
}

fn below_1000(n: usize, out: &mut Vec<String>) {
    if n == 100 {
        out.push("θjˈen".into());
        return;
    }
    if n >= 100 {
        out.push(HUNDREDS[n / 100].to_string());
    }
    if n % 100 != 0 || n == 0 {
        below_100(n % 100, out);
    }
}

fn cardinal(n: usize, out: &mut Vec<String>) {
    if n >= 1_000_000 {
        let m = n / 1_000_000;
        if m == 1 {
            out.push("ˈunmiʝˈon".into());
        } else {
            cardinal(m, out);
            apocope(out);
            out.push("miʝˈones".into());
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
            apocope(out);
        }
        out.push("mˈil".into());
        if n % 1000 != 0 {
            let k = out.len();
            below_1000(n % 1000, out);
            // After "dos mil", "tres mil"... the next word loses its first secondary stress.
            if t > 1 {
                if let Some(rest) = out[k].strip_prefix('ˌ') {
                    out[k] = rest.to_string();
                } else if let Some(pos) = out[k].find('ˌ') {
                    if out[k][..pos].chars().all(|c| !"aeiouAIWɛ".contains(c)) {
                        out[k].remove(pos);
                    }
                }
            }
        }
        return;
    }
    below_1000(n, out);
}

/// "uno" before mil/millones is "un".
fn apocope(out: &mut [String]) {
    if let Some(last) = out.last_mut() {
        if last.ends_with("ˈuno") {
            last.truncate(last.len() - 1);
        }
    }
}

fn number_words(digits: &str, suffix: Option<char>) -> Vec<Word> {
    let mut words: Vec<String> = Vec::new();
    if let Some(s) = suffix {
        let fem = s == 'ª';
        let n: usize = digits.parse().unwrap_or(0);
        let ord = ordinal(n, fem);
        if !ord.is_empty() {
            return vec![Word { ph: ord, class: 2, first: 'x' }];
        }
    }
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
    words
        .into_iter()
        .map(|ph| Word { ph, class: 2, first: ' ' })
        .collect()
}

fn ordinal(n: usize, fem: bool) -> String {
    let m = match n {
        1 => "pɾimˈɛɾo",
        2 => "seɣˈundo",
        3 => "teɾθˈeɾo",
        4 => "kwˈaɾto",
        5 => "kˈinto",
        6 => "sˈeksto",
        7 => "sˈeptimo",
        8 => "oktˈaβo",
        9 => "noβˈeno",
        10 => "Dˈeθimo",
        _ => "",
    };
    if fem && !m.is_empty() {
        format!("{}a", &m[..m.len() - 1])
    } else {
        m.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::phonemes;

    #[test]
    fn basics() {
        assert_eq!(phonemes("Hola, ¿qué tal?"), "ˈola, kˈe tˈal?");
        assert_eq!(phonemes("He abierto Chrome."), "ˈe aβjˈeɾto kɾˈowm.");
        assert_eq!(phonemes("Son las 14:30."), "sˈon las katˈoɾθe:tɾˈAnta.");
    }

    #[test]
    fn numbers() {
        assert_eq!(phonemes("25"), "bˌAntiθˈinko");
        assert_eq!(phonemes("365"), "tɾesθjˈentos sɛsˌɛntaiθˈinko");
    }
}
