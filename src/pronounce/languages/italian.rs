//! Italian text to Kokoro phonemes.
//!
//! Kokoro v1.0 learned Italian from misaki's `EspeakG2P('it')`, so this aims at the same
//! symbols: stress marks before the stressed vowel, long consonants as `tː` (and `S` for ss),
//! open ɛ/ɔ only under stress, unstressed u as ʊ and final unstressed i as ɪ.
//! The rules are written from standard Italian spelling-to-sound rules (stress on the
//! second-to-last syllable unless marked, common suffixes that pull it back, the usual
//! open/closed e and o tendencies); no espeak data is copied. Stressed e/o quality and
//! stress on the third-to-last syllable are only partly predictable from spelling, so a
//! small list of common words fixes them.
//! Numbers, times, money and percentages are read as Italian words.
//!
//! Against misaki (`projord-ai/training/pronounce/it`): 2.4% phoneme error rate and 51% of sentences
//! exactly equal on 99 sentences written after the rules (0.2% and 96% on the 310 used to tune
//! them). Most of what's left is open or closed stressed e/o, and stress on the third-to-last
//! syllable of words the lists don't hold. About 10 µs a sentence.

/// Phonemes for one sentence or paragraph of Italian text.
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
                    chunk.push(Word::plain(ph));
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

fn is_apos(c: char) -> bool {
    c == '\'' || c == '’'
}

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
            while i < chars.len()
                && (chars[i].is_alphabetic()
                    || (is_apos(chars[i]) && i + 1 < chars.len() && chars[i + 1].is_alphabetic()))
            {
                i += 1;
            }
            let mut w: String = chars[s..i].iter().collect();
            // "po'" keeps its apostrophe.
            if i < chars.len() && is_apos(chars[i]) && w.to_lowercase() == "po" {
                w.push('\'');
                i += 1;
            }
            toks.push(Tok::Word(w));
        } else if PUNCT.contains(c) {
            toks.push(Tok::Punct(c));
            i += 1;
        } else {
            match c {
                '%' => sym(&mut toks, "percento%"),
                '€' => sym(&mut toks, "euro€"),
                '$' => sym(&mut toks, "dollari$"),
                '£' => sym(&mut toks, "sterline£"),
                '&' => sym(&mut toks, "e"),
                '+' => sym(&mut toks, "più"),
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

/// One spoken word: the phonemes with the word's own stress, with stress lowered (function
/// words inside a chunk), and with it at the end of a chunk.
struct Word {
    full: String,
    inner: String,
    last: String,
}

impl Word {
    fn plain(ph: String) -> Word {
        Word { full: ph.clone(), inner: ph.clone(), last: ph }
    }
}

fn flush_chunk(chunk: &mut Vec<Word>, pending: &mut Vec<Piece>, out: &mut String) {
    let n = chunk.len();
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
            Piece::Word(i) => {
                let w = &chunk[i];
                out.push_str(if i + 1 == n { &w.last } else { &w.inner });
            }
        }
    }
    chunk.clear();
}

/// Function words said without stress inside a sentence.
const UNSTRESSED: &[&str] = &[
    "il", "lo", "la", "i", "gli", "le", "un", "di", "a", "da", "in", "con", "su", "per", "tra",
    "fra", "e", "ed", "o", "od", "ad", "ma", "che", "non", "mi", "ti", "si", "ci", "vi", "ne",
    "del", "al", "ai", "dal", "nel", "sul", "col", "ho", "hai", "ha", "è", "se", "più", "quel",
    "chi", "te", "me", "ve", "ce",
];
/// Function words with a weaker stress.
const SECONDARY: &[&str] = &[
    "una", "dello", "della", "dei", "degli", "delle", "allo", "alla", "agli", "alle", "dalla",
    "dalle", "dallo", "dagli", "sulla", "sulle", "sullo", "sugli", "abbiamo",
    "sono", "sei", "siamo", "come", "questo", "questa", "questi", "queste", "mio", "tuo", "suo",
    "mia", "tua", "sua", "miei", "tuoi", "suoi", "mie", "tue", "sue", "anche", "perché", "sia",
    "sarà", "vuole", "buon", "hanno", "ogni",
];

/// Words the rules get wrong: phonemes as said alone (stress marks included).
const EXCEPTIONS: &[(&str, &str)] = &[
    ("ho", "o"),
    ("hai", "aj"),
    ("ha", "a"),
    ("hanno", "ˈanno"),
    ("è", "e"),
    ("e", "e"),
    ("o", "o"),
    ("gli", "ʎɪ"),
    ("dei", "dˈA"),
    ("sei", "sˈɛi"),
    ("buon", "bwˈɔn"),
    ("buona", "bʊˈɔna"),
    ("buonasera", "bwˌɔnasˈera"),
    ("buongiorno", "bʊonʤˈɔrno"),
    ("buonanotte", "bʊonanˈɔtːe"),
    ("grazie", "ɡrˈaʦje"),
    ("chrome", "krˈome"),
    ("whatsapp", "wˈɔʦ ˈapː"),
    ("google", "ɡˈuːɡəl"),
    ("iphone", "ˈI fon"),
    ("youtube", "jutˈub"),
    ("email", "ˈemIl"),
    ("download", "dˈaːwnlˌoːd"),
    ("house", "oˈuze"),
    ("you", "jˈoʊ"),
    ("thank", "tˈaŋk"),
    ("teams", "tˈiːmz"),
    ("timer", "tˈImer"),
    ("zoom", "ʣˈuːm"),
    ("spotify", "spˌotifˈI"),
    ("excel", "ˌɛksˈɛl"),
    ("internet", "ˈinternet"),
    ("password", "pˈaSword"),
    ("playlist", "plaˈilist"),
    ("screenshot", "skreˈenʃot"),
    ("computer", "kompjˈuter"),
    ("netflix", "nˈetfliks"),
    ("word", "wˈɔrd"),
    ("wifi", "wˈifɪ"),
    ("percento%", "perʧˈɛŋto"),
    ("euro€", "ˈɛʊro"),
    ("dollari$", "dˈɔllarɪ"),
    ("euro", "ˈɛʊro"),
    ("trenta", "trˈenta"),
    ("pdf", "pˌid̪ˌiːˈɛffe"),
    ("farmacia", "farmaʧˈiːa"),
    ("batteria", "batːerˈia"),
    ("scrivania", "skrivanˈia"),
    ("ortografia", "ortoɡrafˈia"),
    ("luigi", "lʊˈiːʤɪ"),
    ("dispiace", "dispɪˈaːʧe"),
    ("riavvio", "riavvˈio"),
    ("cardiaco", "kardˈiako"),
    ("compleanno", "kompleˈanno"),
    ("meteo", "mˈeteo"),
    ("nient", "njˌɛnt"),
    ("po'", "pˈɔ"),
    ("qui", "kwˈi"),
    ("qua", "kwˈa"),
    ("blu", "blˈu"),
    ("giù", "ʤˈu"),
    ("tuo", "tˈuo"),
    ("suo", "sˈuo"),
    ("inter", "intˈɛr"),
    ("voler", "volˈɛr"),
    ("eiffel", "Afˈɛl"),
    ("everest", "ˈeverest"),
    ("budget", "bˈaːʤet"),
    ("wikipedia", "wikipˈedia"),
    ("esc", "ˈesk"),
    ("link", "lˈiŋk"),
    ("ottobre", "ˌɔtːˈobre"),
];

/// Stressed vowel quality and stress for common words the rules miss: (word, stressed vowel
/// index counted from the end in syllables (1 = last), stressed vowel quality or ' ').
const STRESS: &[(&str, u8, char)] = &[
    // third-to-last
    ("macchina", 3, ' '),
    ("subito", 3, ' '),
    ("utile", 3, ' '),
    ("attimo", 3, ' '),
    ("ultimo", 3, ' '),
    ("ultima", 3, ' '),
    ("prossima", 3, 'ɔ'),
    ("prossimo", 3, 'ɔ'),
    ("massima", 3, ' '),
    ("pagina", 3, ' '),
    ("pagine", 3, ' '),
    ("ordine", 3, 'ɔ'),
    ("numero", 3, ' '),
    ("sabato", 3, ' '),
    ("napoli", 3, ' '),
    ("genova", 3, 'ɛ'),
    ("italo", 3, ' '),
    ("battito", 3, ' '),
    ("battiti", 3, ' '),
    ("libero", 3, ' '),
    ("liberi", 3, ' '),
    ("copriti", 3, 'ɔ'),
    ("ricordati", 3, 'ɔ'),
    ("microfono", 3, 'ɔ'),
    ("telefono", 3, 'ɛ'),
    ("chilometro", 3, 'o'),
    ("chilometri", 3, 'o'),
    ("capitolo", 3, ' '),
    ("occupa", 3, 'o'),
    ("traffico", 3, ' '),
    ("medico", 3, 'ɛ'),
    ("musica", 3, ' '),
    ("domenica", 3, 'e'),
    ("vendite", 3, 'e'),
    ("ripetere", 3, 'e'),
    ("leggere", 3, 'ɛ'),
    ("leggerti", 3, 'e'),
    ("prendere", 3, 'ɛ'),
    ("condividere", 3, ' '),
    ("scrivere", 3, ' '),
    ("chiudere", 3, ' '),
    ("rispondere", 3, 'o'),
    ("mettere", 3, 'e'),
    ("credere", 3, 'e'),
    ("vivere", 3, ' '),
    ("essere", 3, 'ɛ'),
    ("dollari", 3, 'ɔ'),
    ("sto", 1, 'ɔ'),
    ("sentono", 3, 'e'),
    ("dodici", 3, 'o'),
    ("permesso", 2, 'e'),
    ("esce", 2, 'e'),
    ("esci", 2, 'e'),
    ("mega", 2, 'e'),
    ("ossa", 2, 'o'),
    ("gnocchi", 2, 'o'),
    ("torre", 2, 'o'),
    ("schermo", 2, 'e'),
    ("sveglia", 2, 'e'),
    ("sveglie", 2, 'e'),
    ("suona", 2, 'o'),
    ("fuori", 2, 'o'),
    ("cuoci", 2, 'o'),
    // second-to-last with a quality the rules miss
    ("bene", 2, 'ɛ'),
    ("mese", 2, 'ɛ'),
    ("cose", 2, 'ɔ'),
    ("cosa", 2, 'ɔ'),
    ("nota", 2, 'ɔ'),
    ("note", 2, 'ɔ'),
    ("foto", 2, 'ɔ'),
    ("trovo", 2, 'ɔ'),
    ("provi", 2, 'ɔ'),
    ("riprova", 2, 'ɔ'),
    ("riposa", 2, 'ɔ'),
    ("piove", 2, 'ɔ'),
    ("pochi", 2, 'ɔ'),
    ("poco", 2, 'ɔ'),
    ("gioia", 2, 'ɔ'),
    ("gioca", 2, 'ɔ'),
    ("parola", 2, 'ɔ'),
    ("scuola", 2, 'ɔ'),
    ("treno", 2, 'ɛ'),
    ("breve", 2, 'ɛ'),
    ("neve", 2, 'ɛ'),
    ("devi", 2, 'ɛ'),
    ("bevi", 2, 'ɛ'),
    ("premi", 2, 'ɛ'),
    ("collega", 2, 'ɛ'),
    ("impiega", 2, 'ɛ'),
    ("serie", 2, 'ɛ'),
    ("venezia", 2, 'ɛ'),
    ("commedia", 2, 'ɛ'),
    ("lei", 2, 'ɛ'),
    ("dove", 2, 'o'),
    ("dopo", 2, 'o'),
    ("ora", 2, 'o'),
    ("ore", 2, 'o'),
    ("sole", 2, 'o'),
    ("roma", 2, 'o'),
    ("sono", 2, 'o'),
    ("volo", 2, 'o'),
    ("solo", 2, 'o'),
    ("nome", 2, 'o'),
    ("giorno", 2, 'o'),
    ("giorni", 2, 'o'),
    ("rosso", 2, 'o'),
    ("posto", 2, 'o'),
    ("risposta", 2, 'o'),
    ("risposto", 2, 'o'),
    ("borsa", 2, 'o'),
    ("forno", 2, 'o'),
    ("bolle", 2, 'o'),
    ("ascolto", 2, 'o'),
    ("molto", 2, 'o'),
    ("verde", 2, 'e'),
    ("sera", 2, 'e'),
    ("spesa", 2, 'e'),
    ("spese", 2, 'e'),
    ("speso", 2, 'e'),
    ("preso", 2, 'e'),
    ("accesa", 2, 'e'),
    ("acceso", 2, 'e'),
    ("attesa", 2, 'e'),
    ("metta", 2, 'e'),
    ("metto", 2, 'e'),
    ("messo", 2, 'e'),
    ("stesso", 2, 'e'),
    ("freddo", 2, 'e'),
    ("sembra", 2, 'e'),
    ("quello", 2, 'e'),
    ("quella", 2, 'e'),
    ("nella", 2, 'e'),
    ("nello", 2, 'e'),
    ("bollettta", 2, 'e'),
    ("bolletta", 2, 'e'),
    ("biglietti", 2, 'e'),
    ("biglietto", 2, 'e'),
    ("scelto", 2, 'e'),
    ("meglio", 2, 'ɛ'),
    ("mezza", 2, 'ɛ'),
    ("mezzo", 2, 'ɛ'),
    ("prezzo", 2, 'ɛ'),
    ("entro", 2, 'e'),
    ("cena", 2, 'e'),
    ("vero", 2, 'e'),
    ("vera", 2, 'e'),
];

fn word_phonemes(raw: &str) -> Vec<Word> {
    let lower = raw.to_lowercase();
    // Elided articles and prepositions join the next word: l'una, dell'anno, c'è.
    if lower.contains(is_apos) && lower != "po'" {
        let parts: Vec<&str> = lower.split(is_apos).collect();
        let mut prefix = String::new();
        for p in &parts[..parts.len() - 1] {
            prefix.push_str(&elided(p));
        }
        let main = parts[parts.len() - 1];
        let mut w = single_word(main);
        let pre = |s: &str| format!("{}{}", prefix, s);
        // c'è, l'ha: the verb stays unstressed.
        w.full = pre(&w.full);
        w.inner = pre(&w.inner);
        w.last = pre(&w.last);
        return vec![w];
    }
    let chars: Vec<char> = raw.chars().collect();
    if chars.len() >= 2
        && chars.iter().all(|c| c.is_uppercase())
        && !chars.iter().any(|c| "AEIOU".contains(*c))
    {
        return vec![Word::plain(spell(&lower))];
    }
    let lc: Vec<char> = lower.chars().collect();
    if lc.len() == 1 && !"aeiouèéàòù".contains(lc[0]) {
        return vec![Word::plain(letter_name(lc[0]).to_string())];
    }
    lower.split('-').filter(|s| !s.is_empty()).map(single_word).collect()
}

fn elided(p: &str) -> String {
    match p {
        "l" => "l".into(),
        "d" => "d".into(),
        "c" => "ʧ".into(),
        "s" => "s".into(),
        "m" => "m".into(),
        "t" => "t".into(),
        "v" => "v".into(),
        "n" => "n".into(),
        "un" => "ʊn".into(),
        "dell" => "dell".into(),
        "nell" => "nell".into(),
        "all" => "all".into(),
        "dall" => "dall".into(),
        "sull" => "sʊll".into(),
        "quell" => "kwell".into(),
        "bell" => "bɛll".into(),
        "nient" => "njˌɛnt".into(),
        "anch" => "ˌank".into(),
        "com" => "kom".into(),
        "dov" => "dov".into(),
        "quest" => "kwest".into(),
        "tutt" => "tʊtː".into(),
        other => render(other, 0),
    }
}

fn letter_name(c: char) -> &'static str {
    match c {
        'b' => "bˈi",
        'c' => "ʧˈi",
        'd' => "dˈi",
        'f' => "ˈɛffe",
        'g' => "ʤˈi",
        'h' => "ˈakːa",
        'j' => "ilˈuŋɡa",
        'k' => "kˈappa",
        'l' => "ˈɛlle",
        'm' => "ˈɛmme",
        'n' => "ˈɛnne",
        'p' => "pˈi",
        'q' => "kˈu",
        'r' => "ˈɛrre",
        's' => "ˈɛSe",
        't' => "tˈi",
        'v' => "vˈu",
        'w' => "doppjovˈu",
        'x' => "ˈiks",
        'y' => "ˈipsilon",
        'z' => "ʣˈɛta",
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

fn single_word(lower: &str) -> Word {
    for (w, p) in EXCEPTIONS {
        if *w == lower {
            let full = p.to_string();
            let class = word_class(lower);
            let inner = demote(&full, class);
            let last = chunk_final(lower).map(|s| s.to_string()).unwrap_or_else(|| {
                if class < 2 && !full.contains('ˈ') { stress_first(&full) } else { full.clone() }
            });
            return Word { full, inner, last };
        }
    }
    let class = word_class(lower);
    let full = render(lower, 2);
    let inner = if class == 2 { full.clone() } else { render(lower, class) };
    let last = chunk_final(lower).map(|s| s.to_string()).unwrap_or_else(|| full.clone());
    Word { full, inner, last }
}

fn word_class(lower: &str) -> u8 {
    if UNSTRESSED.contains(&lower) {
        0
    } else if SECONDARY.contains(&lower) {
        1
    } else {
        2
    }
}

/// Lowers the stress of an exception's phonemes.
fn demote(p: &str, class: u8) -> String {
    match class {
        0 => p.replace('ˈ', ""),
        1 => p.replace('ˈ', "ˌ").replace("ˌu", "ˌʊ"),
        _ => p.to_string(),
    }
}

fn stress_first(p: &str) -> String {
    let i = p.find(|c: char| "aeiouɛɔɪʊAI".contains(c));
    match i {
        Some(i) => format!("{}ˈ{}", &p[..i], &p[i..]),
        None => p.to_string(),
    }
}

/// Short function words at the end of a chunk are stressed and long.
fn chunk_final(w: &str) -> Option<&'static str> {
    Some(match w {
        "il" => "ˈiːl",
        "in" => "ˈiːn",
        "a" => "ˈaː",
        "e" => "ˈeː",
        "o" => "ˈɔː",
        "è" => "ˈɛː",
        "ho" => "ˈɔ",
        "ha" => "ˈa",
        "hai" => "ˈaj",
        "non" => "non",
        "gli" => "ʎɪ",
        _ => return None,
    })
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
    ph: String,
    /// Vowel letter without accent, or a consonant tag.
    v: char,
    /// For vowels: 'g' grave (open), 'a' acute (closed), 'x' any accent, ' ' none.
    acc: char,
    nucleus: bool,
    /// For vowels that are not syllables: written as a glide j/w (true) or as a vowel.
    glide: bool,
}

fn cons(ph: &str, tag: char) -> Unit {
    Unit { k: K::Cons, ph: ph.to_string(), v: tag, acc: ' ', nucleus: false, glide: false }
}

fn vowel_info(c: char) -> Option<(char, char)> {
    Some(match c {
        'a' | 'e' | 'i' | 'o' | 'u' => (c, ' '),
        'à' | 'á' => ('a', 'x'),
        'è' => ('e', 'g'),
        'é' => ('e', 'a'),
        'ì' | 'í' | 'î' => ('i', 'x'),
        'ò' => ('o', 'g'),
        'ó' => ('o', 'a'),
        'ù' | 'ú' => ('u', 'x'),
        _ => return None,
    })
}

fn is_v(c: char) -> bool {
    vowel_info(c).is_some()
}

/// Spelling to phonemes. `level`: 2 the word's own stress, 1 secondary, 0 none.
fn render(lower: &str, level: u8) -> String {
    let w: Vec<char> = lower.chars().collect();
    let n = w.len();
    let at = |i: usize| -> char { if i < n { w[i] } else { ' ' } };
    let front = |c: char| matches!(c, 'e' | 'i' | 'è' | 'é' | 'ì' | 'í');
    let mut u: Vec<Unit> = Vec::new();
    let mut i = 0;
    while i < n {
        let c = w[i];
        let nx = at(i + 1);
        if let Some((b, acc)) = vowel_info(c) {
            u.push(Unit { k: K::Vowel, ph: String::new(), v: b, acc, nucleus: false, glide: false });
            i += 1;
            continue;
        }
        let double = nx == c && c != 'h';
        match c {
            'c' => {
                if nx == 'q' {
                    u.push(cons("kː", 'k'));
                    i += 2;
                    if at(i) == 'u' {
                        u.push(Unit { k: K::Vowel, ph: String::new(), v: 'u', acc: 'w', nucleus: false, glide: true });
                        i += 1;
                    }
                    continue;
                }
                let (gem, j) = if nx == 'c' { (true, i + 1) } else { (false, i) };
                let after = at(j + 1);
                if after == 'h' {
                    u.push(cons(if gem { "kː" } else { "k" }, 'k'));
                    i = j + 2;
                } else if front(after) {
                    u.push(cons(if gem { "ʧː" } else { "ʧ" }, 'C'));
                    i = j + 1;
                    // ci + a/o/u: the i only softens the c.
                    if after == 'i' && matches!(at(i + 1), 'a' | 'o' | 'u' | 'e') {
                        i += 1;
                    }
                } else if after == 'q' || (nx == 'q') {
                    u.push(cons("kː", 'k'));
                    i = j + 1;
                } else {
                    u.push(cons(if gem { "kː" } else { "k" }, 'k'));
                    i = j + 1;
                }
                continue;
            }
            'g' => {
                let (gem, j) = if nx == 'g' { (true, i + 1) } else { (false, i) };
                let after = at(j + 1);
                if after == 'h' {
                    u.push(cons(if gem { "ɡː" } else { "ɡ" }, 'g'));
                    i = j + 2;
                } else if !gem && after == 'l' && at(j + 2) == 'i' {
                    u.push(cons("ʎ", 'L'));
                    i = j + 2;
                    if is_v(at(i + 1)) {
                        i += 1;
                    }
                } else if !gem && after == 'n' {
                    u.push(cons("ɲ", 'N'));
                    i = j + 2;
                } else if front(after) {
                    u.push(cons(if gem { "ʤː" } else { "ʤ" }, 'J'));
                    i = j + 1;
                    if after == 'i' && matches!(at(i + 1), 'a' | 'o' | 'u' | 'e' | 'ò' | 'à' | 'ù') {
                        i += 1;
                    }
                } else {
                    u.push(cons(if gem { "ɡː" } else { "ɡ" }, 'g'));
                    i = j + 1;
                    if after == 'u' && is_v(at(i + 1)) {
                        u.push(Unit { k: K::Vowel, ph: String::new(), v: 'u', acc: 'w', nucleus: false, glide: true });
                        i += 1;
                    }
                }
                continue;
            }
            'q' => {
                u.push(cons("k", 'k'));
                i += 1;
                if at(i) == 'u' {
                    u.push(Unit { k: K::Vowel, ph: String::new(), v: 'u', acc: 'w', nucleus: false, glide: true });
                    i += 1;
                }
                continue;
            }
            's' => {
                if nx == 'c' && front(at(i + 2)) {
                    u.push(cons("ʃ", 'S'));
                    i += 2;
                    if at(i) == 'i' && matches!(at(i + 1), 'a' | 'o' | 'u' | 'e') {
                        i += 1;
                    }
                } else if nx == 's' {
                    u.push(cons("S", 's'));
                    i += 2;
                } else {
                    u.push(cons("s", 's'));
                    i += 1;
                }
                continue;
            }
            'z' => {
                if double {
                    let soft = lower.starts_with("mezz") || lower.starts_with("azzurr");
                    u.push(cons(if soft { "ʣː" } else { "ʦː" }, 'z'));
                    i += 2;
                } else {
                    u.push(cons(if i == 0 { "ʣ" } else { "ʦ" }, 'z'));
                    i += 1;
                }
                continue;
            }
            'r' => {
                if double {
                    u.push(cons("rɾ", 'r'));
                    i += 2;
                } else {
                    u.push(cons("r", 'r'));
                    i += 1;
                }
                continue;
            }
            'h' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let (ph, tag): (&str, char) = match c {
            'b' => ("b", 'b'),
            'd' => ("d", 'd'),
            'f' => ("f", 'f'),
            'j' => ("j", 'j'),
            'k' => ("k", 'k'),
            'l' => ("l", 'l'),
            'm' => ("m", 'm'),
            'n' => ("n", 'n'),
            'p' => ("p", 'p'),
            't' => ("t", 't'),
            'v' => ("v", 'v'),
            'w' => ("w", 'w'),
            'x' => ("ks", 'x'),
            'y' => ("i", 'y'),
            _ => ("", ' '),
        };
        if ph.is_empty() {
            i += 1;
            continue;
        }
        if double {
            let g = match c {
                'b' | 'd' | 'p' | 't' | 'k' => format!("{}ː", ph),
                _ => format!("{}{}", ph, ph),
            };
            u.push(cons(&g, tag));
            i += 2;
        } else {
            u.push(cons(ph, tag));
            i += 1;
        }
    }

    // Syllable nuclei.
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
        let run: Vec<usize> = (s..j).filter(|&x| u[x].acc != 'w').collect();
        let len = run.len();
        for (q, &x) in run.iter().enumerate() {
            let v = u[x].v;
            let weak = (v == 'i' || v == 'u') && u[x].acc == ' ';
            if !weak {
                u[x].nucleus = true;
                continue;
            }
            let prev_v = if q > 0 { Some(run[q - 1]) } else { None };
            let next_v = if q + 1 < len { Some(run[q + 1]) } else { None };
            match (prev_v, next_v) {
                (None, None) => u[x].nucleus = true,
                (Some(_), None) => {
                    // Off-glide (ai, ei, oi, au, eu) unless after another weak vowel (ui, iu).
                    let pv = u[prev_v.unwrap()].v;
                    let pweak = (pv == 'i' || pv == 'u') && u[prev_v.unwrap()].acc == ' ';
                    u[x].nucleus = pweak;
                }
                (_, Some(nv)) => {
                    let nvv = u[nv].v;
                    let nweak = (nvv == 'i' || nvv == 'u') && u[nv].acc == ' ';
                    if v == 'u' {
                        if s == 0 && x == s {
                            // uova, uomo
                            u[x].glide = true;
                        } else if nvv == 'o' {
                            // buono, nuovo: said as a short u, not a syllable
                        } else {
                            u[x].nucleus = true;
                        }
                    } else if nweak && v == 'u' {
                        // ui: both syllables
                        u[x].nucleus = true;
                    } else if prev_v.is_some() {
                        // between vowels (gennaio): not a syllable, said as i
                    } else {
                        // i before a vowel: j, or i after l, vv, nv, st, and in -zion-.
                        let p1 = if x >= 1 { u[x - 1].v } else { ' ' };
                        let p2 = if x >= 2 { u[x - 2].v } else { ' ' };
                        let p1ph = if x >= 1 { u[x - 1].ph.as_str() } else { "" };
                        let zion = p1 == 'z' && nvv == 'o' && u.get(nv + 1).map(|c| c.v == 'n').unwrap_or(false);
                        let final_run = nv + 1 == m || (nv + 2 == m && u[m - 1].k == K::Cons);
                        let vowel_i = x == 0
                            || p1 == 'l'
                            || p1ph == "vv"
                            || (p1 == 'v' && p2 == 'n')
                            || (p1 == 't' && p2 == 's')
                            || p1 == 'r'
                            || zion
                            || (final_run && nv + 1 == m && u[nv].acc == ' ');
                        u[x].glide = !vowel_i;
                        if x == 0 {
                            u[x].glide = true;
                        }
                    }
                }
            }
        }
    }
    let mut nuclei: Vec<usize> = (0..m).filter(|&x| u[x].k == K::Vowel && u[x].nucleus).collect();
    if nuclei.is_empty() {
        // Only glides: make the last vowel a syllable.
        if let Some(x) = (0..m).rev().find(|&x| u[x].k == K::Vowel && u[x].acc != 'w') {
            u[x].nucleus = true;
            u[x].glide = false;
            nuclei.push(x);
        } else {
            return u.iter().map(|x| x.ph.clone()).collect();
        }
    }
    // zio, via, mio: a word whose only vowel pair is final i + vowel stresses the i.
    if nuclei.len() == 1 {
        let x = nuclei[0];
        if x >= 1 && u[x - 1].k == K::Vowel && u[x - 1].v == 'i' && !u[x - 1].nucleus && x + 1 == m && u[x].acc == ' ' {
            u[x - 1].nucleus = true;
            u[x - 1].glide = false;
            nuclei.insert(0, x - 1);
            let stress = 0;
            return write(&u, &nuclei, stress, level, ' ', lower);
        }
    }
    let ns = nuclei.len();

    // Stress.
    let mut stress = None;
    let mut quality = ' ';
    for (k, &p) in nuclei.iter().enumerate() {
        if u[p].acc != ' ' && u[p].acc != 'w' {
            stress = Some(k);
        }
    }
    if stress.is_none() {
        for (wd, back, q) in STRESS {
            if *wd == lower && (*back as usize) <= ns {
                stress = Some(ns - *back as usize);
                quality = *q;
            }
        }
    }
    let stress = stress.unwrap_or_else(|| {
        if ns == 1 {
            0
        } else if ns >= 3 && antepenult(lower) {
            ns - 3
        } else {
            ns - 2
        }
    });
    write(&u, &nuclei, stress, level, quality, lower)
}

/// Endings that usually put the stress on the third syllable from the end.
fn antepenult(w: &str) -> bool {
    const ENDS: &[&str] = &[
        "abile", "abili", "ibile", "ibili", "evole", "evoli", "issimo", "issima", "issimi",
        "issime", "ico", "ica", "ici", "iche", "ichi", "dici", "ologo", "ofono", "ometro",
        "ometri", "esimo", "esima", "agine", "igine", "udine", "colo", "coli", "camera", "camere",
        "ficile", "ficili", "imile", "imili", "atile", "atili", "tavolo", "tavoli",
    ];
    const NOT: &[&str] = &[
        "amico", "amica", "amici", "amiche", "persone", "persona", "antico", "antica", "fatica", "formica", "lettica",
        "vicini", "felici", "radici", "pudica", "mendica",
    ];
    if NOT.contains(&w) {
        return false;
    }
    // Third person plural verbs: mancano, restano, sentono.
    let wc: Vec<char> = w.chars().collect();
    let n = wc.len();
    if n >= 6 && (w.ends_with("ono") || w.ends_with("ano")) {
        let c1 = wc[n - 4];
        let c2 = wc[n - 5];
        let cons = |c: char| !"aeiouàèéìòù".contains(c);
        if w.ends_with("ono") || (cons(c1) && cons(c2)) {
            return true;
        }
    }
    ENDS.iter().any(|e| w.ends_with(e))
}

fn write(u: &[Unit], nuclei: &[usize], stress: usize, level: u8, quality: char, lower: &str) -> String {
    let m = u.len();
    let sp = nuclei[stress];
    let mut out = String::new();
    for x in 0..m {
        let un = &u[x];
        if un.k == K::Cons {
            let prev = if x > 0 { Some(&u[x - 1]) } else { None };
            let next = u.get(x + 1);
            let pv = matches!(prev, Some(p) if p.k == K::Vowel);
            let nv = matches!(next, Some(p) if p.k == K::Vowel);
            let ph: String = match un.v {
                's' if un.ph == "s" => {
                    // s between vowels, or before a voiced consonant, is z.
                    let voiced_next = matches!(next, Some(p) if p.k == K::Cons && "bdgvlmnrJ".contains(p.v));
                    if (pv && nv) || voiced_next { "z".into() } else { "s".into() }
                }
                'n' => {
                    if matches!(next, Some(p) if p.k == K::Cons && p.v == 'g') {
                        un.ph.replace('n', "ŋ")
                    } else {
                        un.ph.clone()
                    }
                }
                'N' => {
                    // gn is long after a stressed vowel.
                    if x >= 1 && x - 1 == sp && level >= 1 { "ɲɲ".into() } else { "ɲ".into() }
                }
                'r' if un.ph == "r" => {
                    // r before a final stressed vowel (-rà, -rò) is a tap.
                    let pa = x >= 1 && u[x - 1].v == 'a';
                    let nxt = next.map(|c| c.v).unwrap_or(' ');
                    let tap = pv
                        && nv
                        && ((x + 1 == sp && sp + 1 == m)
                            || (pa && (nxt == 'a' || (nxt == 'o' && x + 1 == sp))));
                    let tap = tap && un.ph == "r";
                    if tap { "ɾ".into() } else { "r".into() }
                }
                _ => un.ph.clone(),
            };
            out.push_str(&ph);
            continue;
        }
        // Vowels.
        if !un.nucleus {
            let off = x > 0 && u[x - 1].k == K::Vowel && u[x - 1].nucleus;
            if un.acc == 'w' || un.glide {
                out.push(if un.v == 'i' { 'j' } else { 'w' });
            } else if un.v == 'u' {
                out.push('ʊ');
            } else if off && un.v == 'i' && x + 1 == m && u[x - 1].v == 'a' {
                out.push('j');
            } else if un.v == 'i' {
                out.push('i');
            } else {
                out.push(un.v);
            }
            continue;
        }
        let is_stress = x == sp;
        let lvl = if is_stress { level } else { 0 };
        if lvl == 2 {
            out.push('ˈ');
        } else if lvl == 1 {
            out.push('ˌ');
        }
        let after_u = x >= 1 && u[x - 1].k == K::Vowel && u[x - 1].v == 'u' && u[x - 1].acc != 'w';
        let v = match un.v {
            'e' if is_stress && level == 2 && (nuclei.len() > 1 || quality != ' ') => {
                if un.acc == 'g' { 'ɛ' } else if un.acc == 'a' { 'e' } else if quality != ' ' { quality } else { e_quality(u, x, lower) }
            }
            'o' if is_stress && (level == 2 && (nuclei.len() > 1 || quality != ' ') || after_u) => {
                if un.acc == 'g' { 'ɔ' } else if un.acc == 'a' { 'o' } else if quality != ' ' { quality } else { o_quality(u, x, lower) }
            }
            'e' if is_stress && un.acc == 'g' => 'ɛ',
            'o' if is_stress && un.acc == 'g' => 'ɔ',
            'u' if lvl < 2 => 'ʊ',
            'i' if lvl == 0 && x + 1 == m && x > 0 && u[x - 1].k == K::Cons => 'ɪ',
            c => c,
        };
        out.push(v);
    }
    out
}

/// Stressed e: open by default; closed in endings that are closed in standard Italian.
fn e_quality(u: &[Unit], x: usize, w: &str) -> char {
    if x >= 1 && u[x - 1].k == K::Vowel && u[x - 1].v == 'i' {
        return 'ɛ'; // ie
    }
    if ["mento", "menti", "mente"].iter().any(|e| w.ends_with(e)) {
        return 'e';
    }
    const CLOSED: &[&str] = &[
        "ese", "esi", "eso", "esa", "ezza", "ezze", "eto", "eta", "eti", "ete", "ere", "egno",
        "egna", "egni", "eglia", "eglie", "eglio", "egli", "esco", "esca", "eschi", "erde",
        "ende", "endo", "endi",
    ];
    if CLOSED.iter().any(|e| ends_at(w, e, u, x)) { 'e' } else { 'ɛ' }
}

/// Vowels said in a spelling (the i of ci/gi/gli/sci before a vowel is silent).
fn vowel_count(e: &str) -> usize {
    let c: Vec<char> = e.chars().collect();
    let mut n = 0;
    for i in 0..c.len() {
        if !"aeiou".contains(c[i]) {
            continue;
        }
        let silent = c[i] == 'i'
            && i >= 1
            && "cgl".contains(c[i - 1])
            && i + 1 < c.len()
            && "aeou".contains(c[i + 1]);
        if !silent {
            n += 1;
        }
    }
    n
}

/// True if the word ends in `e` and that ending starts at vowel unit `x`.
fn ends_at(w: &str, e: &str, u: &[Unit], x: usize) -> bool {
    if !w.ends_with(e) {
        return false;
    }
    let after = u[x..].iter().filter(|c| c.k == K::Vowel && c.acc != 'w').count();
    vowel_count(e) == after
}

/// Stressed o: open by default; closed in endings that are closed in standard Italian.
fn o_quality(u: &[Unit], x: usize, w: &str) -> char {
    if x >= 1 && u[x - 1].k == K::Vowel && u[x - 1].v == 'u' {
        return 'ɔ'; // uo
    }
    const CLOSED: &[&str] = &[
        "one", "oni", "ona", "ore", "ori", "ora", "oso", "osa", "osi", "ose", "ogno", "ogna",
        "ogni", "olto", "onto", "onti", "onta", "onte", "ondo", "onda", "ondi", "omba", "ombo",
        "orno", "orni", "oce", "ome",
    ];
    if CLOSED.iter().any(|e| ends_at(w, e, u, x)) { 'o' } else { 'ɔ' }
}

// ---------------------------------------------------------------------------------------------
// Numbers

const UNITS: [&str; 20] = [
    "ʣˈɛɾo", "ˈuno", "dˈue", "trˈe", "kwˈatːro", "ʧˈinkwe", "sˈɛj", "sˈɛtːe", "ˈɔtːo", "nˈɔve",
    "djˈɛʧɪ", "ˈundiʧɪ", "dˈodiʧɪ", "trˈediʧɪ", "kwatːˈordiʧɪ", "kwˈimdiʧɪ", "sˈediʧɪ",
    "diʧaSˈɛtːe", "diʧˈɔtːo", "diʧannˈɔve",
];
const TENS: [&str; 10] = [
    "", "", "vˈentɪ", "trˈeːnta", "kʊaɾˈaːnta", "ʧinkwˈanta", "seSˈanta", "setːˈanta",
    "otːˈanta", "novˈanta",
];
const HUNDREDS: [&str; 10] = [
    "", "ʧˈɛnto", "dʊeʧˈɛnto", "treʧˈɛnto", "kʊatːroʧˈɛnto", "ʧɪnkʊeʧˈɛnto", "sejʧˈɛnto",
    "setːeʧˈɛnto", "otːoʧˈɛnto", "noveʧˈɛnto",
];

fn below_100(n: usize, out: &mut Vec<String>) {
    if n < 20 {
        out.push(UNITS[n].to_string());
        return;
    }
    let t = n / 10;
    let un = n % 10;
    if un == 0 {
        out.push(TENS[t].to_string());
        return;
    }
    let unit = UNITS[un];
    if t == 2 {
        let s = match un {
            1 => "ventˈuno".to_string(),
            2 => "vˈentɪdˈue".to_string(),
            8 => "ventˈɔtːo".to_string(),
            _ => format!("venti{}", unit.replace('ˈ', "")).replacen(
                &unit.replace('ˈ', ""),
                unit,
                1,
            ),
        };
        out.push(s);
        return;
    }
    let tens = TENS[t];
    if un == 1 || un == 8 {
        out.push(format!("{}{}", &tens[..tens.len() - 1], unit));
    } else {
        out.push(format!("{}{}", tens, unit));
    }
}

fn below_1000(n: usize, out: &mut Vec<String>) {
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
            out.push("ʊnmiliˈone".into());
        } else {
            cardinal(m, out);
            out.push("miliˈonɪ".into());
        }
        if n % 1_000_000 != 0 {
            cardinal(n % 1_000_000, out);
        }
        return;
    }
    if n >= 1000 {
        let t = n / 1000;
        if t == 1 {
            out.push("mˈille".into());
        } else {
            below_1000(t, out);
            out.push("mˈiːla".into());
        }
        if n % 1000 != 0 {
            below_1000(n % 1000, out);
        }
        return;
    }
    below_1000(n, out);
}

fn number_words(digits: &str, suffix: Option<char>) -> Vec<String> {
    if let Some(s) = suffix {
        let n: usize = digits.parse().unwrap_or(0);
        let m = match n {
            1 => "prˈimo",
            2 => "sekˈondo",
            3 => "tˈɛrʦo",
            4 => "kwˈarto",
            5 => "kwˈinto",
            6 => "sˈɛsto",
            7 => "sˈɛtːimo",
            8 => "otːˈavo",
            9 => "nˈono",
            10 => "dˈɛʧimo",
            _ => "",
        };
        if !m.is_empty() {
            let mut w = m.to_string();
            if s == 'ª' {
                w.pop();
                w.push('a');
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
    words
}

#[cfg(test)]
mod tests {
    use super::phonemes;

    #[test]
    fn basics() {
        assert_eq!(phonemes("Ho aperto Chrome."), "o apˈɛrto krˈome.");
        assert_eq!(phonemes("Sono le 14:30."), "sˌono le kwatːˈordiʧɪ:trˈeːnta.");
        assert_eq!(phonemes("Gli gnocchi."), "ʎɪ ɲˈokːɪ.");
    }

    #[test]
    fn numbers() {
        assert_eq!(phonemes("2025"), "dˈue mˈiːla ventiʧˈinkwe");
        assert_eq!(phonemes("365"), "treʧˈɛnto seSˈantaʧˈinkwe");
    }
}
