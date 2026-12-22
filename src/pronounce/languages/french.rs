//! French text to Kokoro phonemes.
//!
//! Kokoro's French voice was trained on the phonemes misaki 0.9.4 makes with espeak-ng
//! (`EspeakG2P('fr-fr')`). This file makes the same kind of output without espeak: standard
//! French spelling-to-sound rules (silent final letters, liaison, nasal vowels, e muet, `-ent`
//! verb endings, `ill`, `gn`, `ch`, `qu`, `tion`), numbers read as words, the stress mark on the
//! last vowel of each stressed word, and a short list of common irregular words. The rules and
//! the word list were written from standard French pronunciation, not taken from espeak; espeak
//! was only run to measure the result.
//!
//! Measured against misaki (projord-ai/training/pronounce/fr, phoneme error rate / sentences exactly equal):
//! held-out set 0.60% / 91%, tuning sets 0.42% / 96% and 0.17% / 95%. About 8 µs a sentence.
//! Known differences: espeak reads a few words as English (rythme, Édith) and says ordinals
//! like "2e" as "deux e"; this file says "deuxième".

// ---------------------------------------------------------------------------------------------
// Words: pronunciation, stress class and liaison
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Class {
    /// Stressed on the last vowel.
    N,
    /// Unstressed (function word); stressed when it ends a clause.
    U,
    /// Secondary stress; primary when it ends a clause.
    S,
    /// Stress marks already placed (spelled letters, foreign names).
    Pre,
    /// No vowel (elided l', d', ...).
    Bare,
}

#[derive(Clone, Debug)]
struct W {
    /// Pronunciation before a pause.
    ph: String,
    /// Pronunciation before a consonant, if different (six, dix, huit, tous).
    cons: Option<String>,
    /// Consonant added before a vowel.
    liaison: Option<String>,
    /// Whole form before a vowel, if it is not ph + liaison (six: siz).
    vow: Option<String>,
    class: Class,
    /// Begins with a vowel sound that takes liaison.
    vstart: bool,
    /// Blocks liaison (h aspiré, onze, huit, oui, the digit 1).
    block: bool,
    /// A spelled letter: numbers before it use their pause form (9 h, 6 h).
    letter: bool,
    /// No space after this word (elision, hyphen).
    glue: bool,
    /// Lower-case spelling, for neighbour checks.
    text: String,
}

impl W {
    fn new(ph: &str, class: Class) -> W {
        W {
            ph: ph.to_string(),
            cons: None,
            liaison: None,
            vow: None,
            class,
            vstart: false,
            block: false,
            letter: false,
            glue: false,
            text: String::new(),
        }
    }
}

enum Item {
    W(W),
    /// Punctuation with whether a space came before and after it in the text.
    P(String, bool, bool),
}

fn is_vowel_letter(c: char) -> bool {
    matches!(
        c,
        'a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'à' | 'â' | 'ä' | 'é' | 'è' | 'ê' | 'ë' | 'î' | 'ï'
            | 'ô' | 'ö' | 'û' | 'ù' | 'ü' | 'ÿ' | 'œ' | 'æ'
    )
}

fn is_cons_letter(c: char) -> bool {
    c.is_alphabetic() && !is_vowel_letter(c)
}

fn is_vowel_ph(c: char) -> bool {
    matches!(
        c,
        'a' | 'ɑ' | 'e' | 'ɛ' | 'i' | 'o' | 'ɔ' | 'u' | 'y' | 'ø' | 'œ' | 'ə' | 'ɪ' | 'ʊ' | 'ɒ'
            | 'ɜ' | 'ʌ' | 'æ' | 'I' | 'A' | 'O' | 'W' | 'Y' | 'Q' | 'ɐ'
    )
}

/// Function words and irregular words: (spelling, phonemes, class, liaison).
/// Pronunciations are standard French, written for this file.
const LEXICON: &[(&str, &str, Class, &str)] = &[
    // articles, pronouns, determiners
    ("le", "lə", Class::U, ""),
    ("la", "la", Class::U, ""),
    ("les", "le", Class::U, "z"),
    ("de", "də", Class::U, ""),
    ("du", "dy", Class::U, ""),
    ("des", "de", Class::U, "z"),
    ("un", "œ̃", Class::U, "n"),
    ("une", "yn", Class::U, ""),
    ("au", "o", Class::U, ""),
    ("aux", "o", Class::U, "z"),
    ("je", "ʒə", Class::U, ""),
    ("tu", "ty", Class::U, ""),
    ("il", "il", Class::U, ""),
    ("ils", "il", Class::U, "z"),
    ("elle", "ɛl", Class::U, ""),
    ("elles", "ɛl", Class::U, "z"),
    ("on", "ɔ̃", Class::U, "n"),
    ("nous", "nu", Class::U, "z"),
    ("vous", "vu", Class::U, "z"),
    ("me", "mə", Class::U, ""),
    ("te", "tə", Class::U, ""),
    ("se", "sə", Class::U, ""),
    ("ce", "sə", Class::U, ""),
    ("ne", "nə", Class::U, ""),
    ("que", "kə", Class::U, ""),
    ("y", "i", Class::U, ""),
    ("en", "ɑ̃", Class::U, "n"),
    ("à", "a", Class::U, ""),
    ("a", "a", Class::U, ""),
    ("as", "a", Class::U, "z"),
    ("ai", "e", Class::U, ""),
    ("es", "ɛ", Class::U, "z"),
    ("est", "ɛ", Class::U, "t"),
    ("et", "e", Class::U, ""),
    ("ou", "u", Class::U, ""),
    ("où", "u", Class::U, ""),
    ("mon", "mɔ̃", Class::U, "n"),
    ("ton", "tɔ̃", Class::U, "n"),
    ("son", "sɔ̃", Class::U, "n"),
    ("ma", "ma", Class::U, ""),
    ("ta", "ta", Class::U, ""),
    ("sa", "sa", Class::U, ""),
    ("mes", "me", Class::U, "z"),
    ("tes", "te", Class::U, "z"),
    ("ses", "se", Class::U, "z"),
    ("ces", "se", Class::U, "z"),
    ("nos", "no", Class::U, "z"),
    ("vos", "vo", Class::U, "z"),
    ("notre", "notʁ", Class::U, ""),
    ("votre", "votʁ", Class::U, ""),
    ("leur", "lœʁ", Class::U, ""),
    ("leurs", "lœʁ", Class::U, "z"),
    ("cet", "sɛt", Class::U, ""),
    ("cette", "sɛt", Class::U, ""),
    ("qui", "ki", Class::U, ""),
    ("dont", "dɔ̃", Class::U, ""),
    ("sur", "syʁ", Class::U, ""),
    ("sous", "su", Class::U, "z"),
    ("dans", "dɑ̃", Class::U, "z"),
    ("pour", "puʁ", Class::U, ""),
    ("par", "paʁ", Class::U, ""),
    ("chez", "ʃe", Class::U, "z"),
    ("vers", "vɛʁ", Class::U, ""),
    ("sans", "sɑ̃", Class::U, "z"),
    ("dès", "dɛ", Class::U, "z"),
    ("entre", "ɑ̃tʁ", Class::U, ""),
    ("contre", "kɔ̃tʁ", Class::U, ""),
    ("très", "tʁɛ", Class::U, "z"),
    ("plus", "ply", Class::U, "z"),
    ("pas", "pa", Class::U, "z"),
    ("trop", "tʁo", Class::U, "p"),
    ("tout", "tu", Class::U, "t"),
    ("toutes", "tut", Class::U, "z"),
    ("toute", "tut", Class::U, ""),
    ("mais", "mɛ", Class::U, "z"),
    ("ni", "ni", Class::U, ""),
    ("quel", "kɛl", Class::U, ""),
    ("quelle", "kɛl", Class::U, ""),
    ("quels", "kɛl", Class::U, "z"),
    ("quelles", "kɛl", Class::U, "z"),
    ("peu", "pø", Class::U, ""),
    ("vaut", "vo", Class::U, "t"),
    ("faut", "fo", Class::U, "t"),
    ("comme", "kɔm", Class::U, ""),
    ("autre", "otʁ", Class::U, ""),
    ("autres", "otʁ", Class::U, "z"),
    ("ça", "sa", Class::U, ""),
    ("chaque", "ʃak", Class::U, ""),
    ("car", "kaʁ", Class::U, ""),
    ("tant", "tɑ̃", Class::U, ""),
    ("quand", "kɑ̃", Class::U, "t"),
    ("quant", "kɑ̃", Class::U, "t"),
    ("non", "nɔ̃", Class::U, ""),
    ("ceux", "sø", Class::U, "z"),
    ("eux", "ø", Class::U, "z"),
    ("près", "pʁɛ", Class::U, "z"),
    ("lors", "lɔʁ", Class::U, ""),
    ("tel", "tɛl", Class::U, ""),
    ("telle", "tɛl", Class::U, ""),
    ("tels", "tɛl", Class::U, "z"),
    ("sommes", "sɔm", Class::U, "z"),
    ("celle", "sɛl", Class::U, ""),
    ("jusque", "ʒyskə", Class::U, ""),
    // secondary stress
    ("quoi", "kwa", Class::S, ""),
    ("suis", "syi", Class::S, "z"),
    ("depuis", "dəpyi", Class::S, "z"),
    ("avant", "avɑ̃", Class::S, ""),
    ("encore", "ɑ̃kɔʁ", Class::S, ""),
    ("rien", "ʁjɛ̃", Class::S, "n"),
    ("toi", "twa", Class::S, ""),
    ("moi", "mwa", Class::S, ""),
    ("lui", "lyi", Class::S, ""),
    ("quelques", "kɛlkə", Class::S, "z"),
    ("quelque", "kɛlkə", Class::S, ""),
    ("presque", "pʁɛskə", Class::S, ""),
    ("jamais", "ʒamɛ", Class::S, "z"),
    ("toujours", "tuʒuʁ", Class::S, "z"),
    ("assez", "ase", Class::S, "z"),
    ("beaucoup", "boku", Class::S, "p"),
    ("après", "apʁɛ", Class::S, "z"),
    ("alors", "alɔʁ", Class::S, ""),
    ("ainsi", "ɛ̃si", Class::S, ""),
    ("aussi", "osi", Class::S, ""),
    ("avec", "avɛk", Class::S, ""),
    ("voici", "vwasi", Class::S, ""),
    ("voilà", "vwala", Class::S, ""),
    ("comment", "kɔmɑ̃", Class::S, ""),
    ("enfin", "ɑ̃fɛ̃", Class::S, ""),
    ("lorsque", "lɔʁskə", Class::S, ""),
    ("puisque", "pyiskə", Class::S, ""),
    ("pourquoi", "puʁkwa", Class::S, ""),
    ("cela", "səla", Class::S, ""),
    ("ceci", "səsi", Class::S, ""),
    ("plusieurs", "plyzjœʁ", Class::S, "z"),
    ("mieux", "mjø", Class::S, "z"),
    ("oui", "wi", Class::S, ""),
    ("soi", "swa", Class::S, ""),
    ("loin", "lwɛ̃", Class::S, ""),
    ("parmi", "paʁmi", Class::S, ""),
    ("afin", "afɛ̃", Class::S, ""),
    ("pourtant", "puʁtɑ̃", Class::S, ""),
    ("durant", "dyʁɑ̃", Class::S, ""),
    ("hélas", "elas", Class::S, ""),
    ("quelqu'un", "kɛlkœ̃", Class::S, ""),
    ("qu'est-ce", "kɛskə", Class::S, ""),
    // stressed words with irregular spelling or liaison
    ("sont", "sɔ̃", Class::N, "t"),
    ("ont", "ɔ̃", Class::N, "t"),
    ("font", "fɔ̃", Class::N, "t"),
    ("vont", "vɔ̃", Class::N, "t"),
    ("fait", "fɛ", Class::N, "t"),
    ("dit", "di", Class::N, "t"),
    ("petit", "pəti", Class::N, "t"),
    ("grand", "ɡʁɑ̃", Class::N, "t"),
    ("bon", "bɔ̃", Class::N, "n"),
    ("bien", "bjɛ̃", Class::N, "n"),
    ("plein", "plɛ̃", Class::N, "n"),
    ("certain", "sɛʁtɛ̃", Class::N, "n"),
    ("aucun", "okœ̃", Class::N, "n"),
    ("ancien", "ɑ̃sjɛ̃", Class::N, ""),
    ("premier", "pʁəmje", Class::N, "ʁ"),
    ("dernier", "dɛʁnje", Class::N, "ʁ"),
    ("léger", "leʒe", Class::N, "ʁ"),
    ("si", "si", Class::N, ""),
    ("souvent", "suvɑ̃", Class::N, ""),
    ("pendant", "pɑ̃dɑ̃", Class::N, ""),
    ("aujourd'hui", "oʒuʁdyi", Class::N, ""),
    ("monsieur", "məsjø", Class::N, ""),
    ("messieurs", "mesjø", Class::N, ""),
    ("madame", "madam", Class::N, ""),
    ("femme", "fam", Class::N, ""),
    ("femmes", "fam", Class::N, "z"),
    ("second", "səɡɔ̃", Class::N, ""),
    ("seconde", "səɡɔ̃d", Class::N, ""),
    ("secondes", "səɡɔ̃d", Class::N, "z"),
    ("août", "ut", Class::N, ""),
    ("fils", "fis", Class::N, ""),
    ("os", "ɔs", Class::N, ""),
    ("ours", "uʁs", Class::N, ""),
    ("sens", "sɑ̃s", Class::N, ""),
    ("mœurs", "mœʁ", Class::N, ""),
    ("mars", "maʁs", Class::N, ""),
    ("tous", "tus", Class::U, "z"),
    ("gens", "ʒɑ̃", Class::N, ""),
    ("clef", "kle", Class::N, ""),
    ("pied", "pje", Class::N, ""),
    ("pieds", "pje", Class::N, "z"),
    ("sud", "syd", Class::N, ""),
    ("ouest", "wɛst", Class::N, ""),
    ("respect", "ʁɛspɛ", Class::N, ""),
    ("aspect", "aspɛ", Class::N, ""),
    ("instinct", "ɛ̃stɛ̃", Class::N, ""),
    ("gentil", "ʒɑ̃ti", Class::N, ""),
    ("fusil", "fyzi", Class::N, ""),
    ("outil", "uti", Class::N, ""),
    ("outils", "uti", Class::N, "z"),
    ("sourcil", "suʁsi", Class::N, ""),
    ("œufs", "ø", Class::N, ""),
    ("bœufs", "bø", Class::N, "z"),
    ("tabac", "taba", Class::N, ""),
    ("estomac", "ɛstɔma", Class::N, ""),
    ("cerf", "sɛʁ", Class::N, ""),
    ("nerf", "nɛʁ", Class::N, ""),
    ("hier", "jɛʁ", Class::N, ""),
    ("hiver", "ivɛʁ", Class::N, ""),
    ("enfer", "ɑ̃fɛʁ", Class::N, ""),
    ("cancer", "kɑ̃sɛʁ", Class::N, ""),
    ("super", "sypɛʁ", Class::N, ""),
    ("laser", "lazɛʁ", Class::N, ""),
    ("amer", "amɛʁ", Class::N, ""),
    ("fier", "fjɛʁ", Class::N, ""),
    ("examen", "ɛɡzamɛ̃", Class::N, ""),
    ("parfum", "paʁfœ̃", Class::N, ""),
    ("pays", "pɛi", Class::N, "z"),
    ("vrai", "vʁɛ", Class::N, ""),
    ("mai", "mɛ", Class::N, ""),
    ("oignon", "ɔɲɔ̃", Class::N, ""),
    ("oignons", "ɔɲɔ̃", Class::N, "z"),
    ("soixante", "swasɑ̃t", Class::N, ""),
    ("bruxelles", "bʁysɛl", Class::N, ""),
    ("deuxième", "døzjɛm", Class::N, ""),
    ("sixième", "sizjɛm", Class::N, ""),
    ("dixième", "dizjɛm", Class::N, ""),
    ("ennemi", "ɛnmi", Class::N, ""),
    ("ennemis", "ɛnmi", Class::N, "z"),
    ("solennel", "sɔlanɛl", Class::N, ""),
    ("abdomen", "abdɔmɛn", Class::N, ""),
    ("dessus", "dəsy", Class::N, ""),
    ("dessous", "dəsu", Class::N, ""),
    ("médecin", "medəsɛ̃", Class::N, ""),
    ("médecins", "medəsɛ̃", Class::N, "z"),
    ("chrome", "kʁom", Class::N, ""),
    
    ("noël", "nɔɛl", Class::N, ""),
    ("eu", "y", Class::U, ""),
    ("mois", "mwa", Class::S, "z"),
    ("automne", "otɔn", Class::N, ""),
    ("examens", "ɛɡzamɛ̃", Class::N, "z"),
    ("eue", "y", Class::N, ""),
    ("eus", "y", Class::N, "z"),
    ("eut", "y", Class::N, "t"),
    ("baptême", "batɛm", Class::N, ""),
    ("compte", "kɔ̃t", Class::N, ""),
    ("sept", "sɛt", Class::N, ""),
    ("vingt", "vɛ̃", Class::N, "t"),
    ("cent", "sɑ̃", Class::N, ""),
    ("cents", "sɑ̃", Class::N, ""),
    ("mille", "mil", Class::N, ""),
    ("ville", "vil", Class::N, ""),
    ("villes", "vil", Class::N, "z"),
    ("tranquille", "tʁɑ̃kil", Class::N, ""),
    ("ok", "oke", Class::S, ""),
    ("wagon", "vaɡɔ̃", Class::N, ""),
    ("album", "albɔm", Class::N, ""),
    ("client", "kliɑ̃", Class::N, ""),
    ("clients", "kliɑ̃", Class::N, "z"),
    ("patient", "pasjɑ̃", Class::N, ""),
    ("patients", "pasjɑ̃", Class::N, "z"),
    ("quotient", "kɔsjɑ̃", Class::N, ""),
    ("orient", "ɔʁjɑ̃", Class::N, ""),
    ("net", "nɛt", Class::N, ""),
    ("but", "byt", Class::N, ""),
    ("buts", "byt", Class::N, ""),
    ("brut", "bʁyt", Class::N, ""),
    ("huit", "yit", Class::N, ""),
    ("six", "sis", Class::N, "z"),
    ("dix", "dis", Class::N, "z"),
    ("deux", "dø", Class::N, "z"),
    ("trois", "tʁwa", Class::N, "z"),
    ("neuf", "nœf", Class::N, ""),
    ("cinq", "sɛ̃k", Class::N, ""),
    ("onze", "ɔ̃z", Class::N, ""),
    ("équipe", "ekip", Class::N, ""),
    ("équipes", "ekip", Class::N, "z"),
    ("pizza", "pidza", Class::N, ""),
    ("stromae", "stʁomaj", Class::N, ""),
    ("hugo", "yɡo", Class::N, ""),
    ("paris", "paʁi", Class::N, ""),
    ("emmener", "ɑ̃mne", Class::N, ""),
    ("budget", "byʤɛ", Class::N, ""),
    ("jazz", "ʤaz", Class::N, ""),
    ("paul", "pɔl", Class::N, ""),
    ("internet", "ɛ̃tɛʁnɛt", Class::N, ""),
    ("agenda", "aʒɛ̃da", Class::N, ""),
    ("scanner", "skanœʁ", Class::N, ""),
    ("km", "kilomɛtʁ", Class::N, ""),
    ("kg", "kiloɡʁam", Class::N, ""),
    ("cm", "sɑ̃timɛtʁ", Class::N, ""),
    ("mm", "milimɛtʁ", Class::N, ""),
    ("cappuccino", "kaputʃino", Class::N, ""),
];

/// Foreign names with their own stress marks, in Kokoro's symbols (my own transcriptions of
/// the English pronunciation).
const FOREIGN: &[(&str, &str)] = &[
    ("spotify", "spˈɒtɪfˌI"),
    ("wikipédia", "wˌɪkipˈidiə"),
    ("wikipedia", "wˌɪkipˈidiə"),
    ("word", "wˈɜːd"),
    ("firefox", "fˈIəfɒks"),
    ("bluetooth", "blˈuːtuːθ"),
    ("cloud", "klˈWd"),
    ("apple", "ˈapəl"),
    ("google", "ɡˈuːɡəl"),
    ("youtube", "jˈuːtjuːb"),
    ("windows", "wˈɪndQz"),
    ("outlook", "ˈWtlʊk"),
    ("facebook", "fˈAsbʊk"),
    ("whatsapp", "wˈɒtsap"),
    ("teams", "tˈiːmz"),
    ("steam", "stˈiːm"),
    ("email", "ˈiːmAl"),
    ("mail", "mˈAl"),
    ("gmail", "ʤˈiːmAl"),
    ("photoshop", "fˈQtQʃˌɒp"),
    ("dropbox", "dɹˈɒpbɒks"),
    ("powerpoint", "pˈWəpɔɪnt"),
    ("iphone", "ˈIfQn"),
    ("netflix", "nɛtflˈiks"),
    ("week", "wˈiːk"),
    ("end", "ˈɛnd"),
    ("parking", "pˈɑːkɪŋ"),
    ("camping", "kˈampɪŋ"),
    ("marketing", "mˈɑːkɪtɪŋ"),
    ("streaming", "stɹˈiːmɪŋ"),
    ("meeting", "mˈiːtɪŋ"),
];

/// Words beginning with an h that blocks liaison and elision (h aspiré), plus a few others.
const BLOCKING: &[&str] = &[
    "hache", "haie", "haine", "hall", "halte", "hamac", "hamburger", "hameau", "hamster", "hanche",
    "handicap", "hangar", "hanter", "harceler", "harcèlement", "hardi", "hareng", "haricot",
    "haricots", "harpe", "hasard", "hâte", "hausse", "haut", "haute", "hauts", "hautes",
    "hauteur", "héros", "hérisson", "hernie", "héron", "hêtre", "heurter", "hibou", "hiérarchie",
    "hippie", "hockey", "hollande", "homard", "honte", "hors", "hotte", "houx", "hublot", "huée",
    "hurler", "hutte", "hongrie", "hongrois", "huit", "huitième", "onze", "onzième", "oui",
    "yaourt", "yaourts", "yoga", "hashtag", "hobby", "high-tech", "hip-hop", "huitaine",
];

/// Nouns and adjectives in -ent (the -ent is said ɑ̃); other -ent words are taken as verbs.
const ENT_NOUNS: &[&str] = &[
    "absent", "accent", "accident", "adjacent", "adolescent", "agent", "apparent", "ardent",
    "argent", "client", "coefficient", "compétent", "concurrent", "conscient", "content",
    "continent", "couvent", "décent", "dent", "différent", "efficient", "éminent", "équivalent",
    "évident", "excellent", "fervent", "fréquent", "gent", "impatient", "imprudent", "incident",
    "incompétent", "inconscient", "inconvénient", "indécent", "indifférent", "indulgent",
    "influent", "ingrédient", "innocent", "insolent", "intelligent", "lent", "occident",
    "orient", "parent", "patient", "permanent", "pertinent", "précédent", "présent", "président",
    "prudent", "quotient", "récent", "récipient", "régent", "réticent", "serpent", "souvent",
    "strident", "succulent", "talent", "torrent", "transparent", "urgent", "vent", "violent",
    "cent", "trident", "pourcent", "accent", "omniscient", "consent", "cohérent", "incohérent",
    "adhérent", "afférent", "ambivalent", "astringent", "contingent", "convergent", "divergent",
    "décadent", "détergent", "effluent", "éloquent", "émergent", "expédient", "fluorescent",
    "indigent", "inhérent", "négligent", "omnipotent", "opulent", "résident", "sergent",
    "turbulent", "virulent", "diligent", "concupiscent", "incandescent", "dissident",
];

/// Verbs ending in -ment (3rd person plural), whose -ent is silent.
const MENT_VERBS: &[&str] = &[
    "aiment", "ferment", "dorment", "impriment", "suppriment", "expriment", "estiment", "animent",
    "calment", "forment", "informent", "transforment", "confirment", "affirment", "sèment",
    "assument", "résument", "alarment", "arment", "charment", "nomment", "consomment",
    "programment", "chôment", "enferment", "germent", "priment", "compriment", "déforment",
    "réforment", "fument", "allument", "rallument", "endorment", "riment", "déciment",
    "abîment", "réclament", "proclament", "acclament", "affament", "chament", "filment",
    "dégomment", "assomment", "renomment", "surnomment", "embaument", "parfument", "écument",
    "sement", "slament", "plument", "hument", "aimeraient",
];

fn lexicon(w: &str) -> Option<(&'static str, Class, &'static str)> {
    LEXICON.iter().find(|e| e.0 == w).map(|e| (e.1, e.2, e.3))
}

fn foreign(w: &str) -> Option<&'static str> {
    FOREIGN.iter().find(|e| e.0 == w).map(|e| e.1)
}

// ---------------------------------------------------------------------------------------------
// Spelling-to-sound rules for one word
// ---------------------------------------------------------------------------------------------

/// Marks an e muet that may be dropped (resolved in `drop_schwas`).
const SCHWA: char = '\u{1}';

fn vowel_groups(w: &[char]) -> usize {
    let mut n = 0;
    let mut prev = false;
    for &c in w {
        let v = is_vowel_letter(c);
        if v && !prev {
            n += 1;
        }
        prev = v;
    }
    n
}

fn ends(w: &[char], s: &str) -> bool {
    let s: Vec<char> = s.chars().collect();
    w.len() >= s.len() && w[w.len() - s.len()..] == s[..]
}

fn starts_at(w: &[char], i: usize, s: &str) -> bool {
    let mut k = i;
    for c in s.chars() {
        if k >= w.len() || w[k] != c {
            return false;
        }
        k += 1;
    }
    true
}

/// Is a word ending in -ent a verb (silent -ent)?
fn ent_is_verb(word: &str, prev: &str) -> bool {
    let w: Vec<char> = word.chars().collect();
    if w.len() < 5 || !ends(&w, "ent") {
        return false;
    }
    if matches!(prev, "ils" | "elles" | "qu'ils" | "qu'elles" | "qui") {
        return !word.ends_with("ient") || !(word.ends_with("vient") || word.ends_with("tient"));
    }
    if matches!(
        prev,
        "le" | "un" | "du" | "au" | "ce" | "cet" | "mon" | "ton" | "son" | "notre" | "votre"
            | "leur" | "très" | "plus" | "si" | "trop" | "aussi" | "l'" | "d'" | "moins" | "est"
            | "était" | "sont"
    ) {
        return false;
    }
    if ENT_NOUNS.contains(&word) {
        return false;
    }
    if word.ends_with("ment") {
        return MENT_VERBS.contains(&word);
    }
    // vient, tient and their compounds are singular verbs: -ient said jɛ̃
    if word.ends_with("vient") || word.ends_with("tient") {
        return false;
    }
    true
}

/// Letters before a final silent t/d that still give liaison t.
fn t_liaison(w: &[char]) -> bool {
    ends(w, "ait") || ends(w, "aît") || ends(w, "aut") || ends(w, "eut") || ends(w, "vient")
        || ends(w, "ont")
}

/// Rules for one lower-case word (no apostrophe, no hyphen).
/// Returns phonemes (with SCHWA marks) and the liaison consonant.
fn spell(word: &str, prev: &str) -> (String, Option<&'static str>) {
    let w: Vec<char> = word.chars().collect();
    let n = w.len();
    if n == 0 {
        return (String::new(), None);
    }
    let at = |k: usize| -> char { if k < n { w[k] } else { '\0' } };
    let groups = vowel_groups(&w);

    // ---- silent ending ----
    let mut end = n;
    let mut lia: Option<&'static str> = None;
    let mut ent_noun = false;
    let mut e_gone = false;
    let base_vowels = if n > 1 { vowel_groups(&w[..n - 1]) } else { 0 };
    if ends(&w, "ent") && n >= 5 {
        if ent_is_verb(word, prev) {
            end -= 3;
            lia = Some("t");
        } else if !(word.ends_with("vient") || word.ends_with("tient"))
            || ENT_NOUNS.contains(&word)
        {
            ent_noun = true;
        }
    }
    if end == n {
        let last = w[n - 1];
        if last == 's' && n > 1 && w[n - 2] != 's' && !keep_s(word) {
            end -= 1;
            lia = Some("z");
            if end >= 2 && w[end - 1] == 'e' && vowel_groups(&w[..end - 1]) >= 1 {
                end -= 1; // -es
                e_gone = true;
            } else if ends(&w[..end], "ent") && n >= 6 {
                ent_noun = true;
            }
        } else if last == 'x' && silent_x(&w) {
            end -= 1;
            lia = Some("z");
        } else if last == 'z' && !matches!(word, "gaz" | "jazz" | "quiz" | "fez") {
            end -= 1;
            lia = Some("z");
        } else if last == 'e' && base_vowels >= 1 {
            end -= 1;
            e_gone = true;
        }
    }
    // silent final consonants
    loop {
        if end < 2 || e_gone || end + 3 == n && lia == Some("t") {
            break;
        }
        let c = w[end - 1];
        let b = w[end - 2];
        let core = &w[..end];
        let silent = match c {
            't' => {
                let keep = matches!(b, 's' | 'p' | 'f' | 'l' | 'x')
                    || (b == 'c' && !(end >= 3 && w[end - 3] == 'n'));
                !keep
            }
            'd' => true,
            'p' => !matches!(core.iter().collect::<String>().as_str(), "cap" | "stop" | "top" | "handicap" | "slip" | "clip" | "flop" | "cep" | "jeep" | "scalp" | "gap" | "pop" | "rap" | "hop" | "cup" | "ketchup" | "hip"),
            'g' => (b == 'n' && !ends(core, "ing")) || b == 'r',
            'c' => b == 'n',
            _ => false,
        };
        if !silent {
            break;
        }
        if lia.is_none() {
            lia = match c {
                't' if t_liaison(core) => Some("t"),
                'd' if ends(core, "and") || ends(core, "end") => Some("t"),
                _ => None,
            };
        }
        end -= 1;
        if c == 'c' || c == 'g' {
            break;
        }
        // -ts, -ds, -ps: keep stripping only one more letter
        if !matches!(w[end - 1], 'p' | 't' | 'd') {
            break;
        }
    }
    // -er, -ier: r silent in words of two or more syllables
    let mut er_silent = false;
    if end >= 3 && w[end - 1] == 'r' && w[end - 2] == 'e' && (vowel_groups(&w[..end]) >= 2 || matches!(w[end - 3], 'u' | 'i' | 'y' | 'o')) && (end == n || end + 1 == n && w[n - 1] == 's') {
        er_silent = true;
        end -= 1;
    }
    let tail: Option<char> = if end < n { Some(w[end]) } else { None };
    let tail = if er_silent { Some('r') } else { tail };

    // ---- letters ----
    let mut out = String::new();
    let nasal_ok = |j: usize| -> bool {
        // w[j] is n or m, is it closing a nasal vowel?
        if j + 1 >= end {
            return !is_vowel_letter(at(j + 1));
        }
        let d = at(j + 1);
        is_cons_letter(d) && d != 'n' && d != 'm' && d != 'h'
    };
    let is_v = |k: usize| -> bool { k < end && is_vowel_letter(w[k]) };
    let is_c = |k: usize| -> bool { k < end && is_cons_letter(w[k]) };
    let mut i = 0;
    while i < end {
        let c = w[i];
        match c {
            'a' | 'â' | 'à' | 'ä' => {
                if c == 'a' && (at(i + 1) == 'i' || at(i + 1) == 'î') {
                    if at(i + 2) == 'l' && (i + 3 >= end || at(i + 3) == 'l') && i + 2 < end {
                        out.push_str("aj");
                        i += if at(i + 3) == 'l' { 4 } else { 3 };
                        continue;
                    }
                    if (at(i + 2) == 'n' || at(i + 2) == 'm') && i + 2 < end && nasal_ok(i + 2) {
                        out.push_str("ɛ̃");
                        i += 3;
                        continue;
                    }
                    out.push('ɛ');
                    i += 2;
                    continue;
                }
                if c == 'a' && at(i + 1) == 'u' {
                    out.push('o');
                    i += 2;
                    continue;
                }
                if c == 'a' && at(i + 1) == 'y' {
                    if is_v(i + 2) {
                        out.push_str("ɛj");
                    } else {
                        out.push('ɛ');
                    }
                    i += 2;
                    continue;
                }
                if c == 'a' && at(i + 1) == 'e' && i + 2 >= end {
                    out.push('e');
                    i += 2;
                    continue;
                }
                if c == 'a' && (at(i + 1) == 'n' || at(i + 1) == 'm') && i + 1 < end {
                    if nasal_ok(i + 1) {
                        out.push_str("ɑ̃");
                        i += 2;
                        continue;
                    }
                }
                out.push('a');
                if c == 'â' && !w[i + 1..end].iter().any(|&x| is_vowel_letter(x)) {
                    out.push('ː');
                }
                i += 1;
            }
            'e' => {
                if starts_at(&w, i, "eau") {
                    out.push('o');
                    i += 3;
                    continue;
                }
                if at(i + 1) == 'u' || (at(i + 1) == 'û') {
                    i = eu(&w, i, i + 2, end, &mut out);
                    continue;
                }
                if at(i + 1) == 'i' || at(i + 1) == 'î' {
                    if at(i + 2) == 'l' && i + 2 < end && (i + 3 >= end || at(i + 3) == 'l') {
                        out.push_str("ɛj");
                        i += if at(i + 3) == 'l' { 4 } else { 3 };
                        continue;
                    }
                    if (at(i + 2) == 'n' || at(i + 2) == 'm') && i + 2 < end && nasal_ok(i + 2) {
                        out.push_str("ɛ̃");
                        i += 3;
                        continue;
                    }
                    out.push('ɛ');
                    i += 2;
                    continue;
                }
                if at(i + 1) == 'y' {
                    out.push_str(if is_v(i + 2) { "ɛj" } else { "ɛ" });
                    i += 2;
                    continue;
                }
                if (at(i + 1) == 'n' || at(i + 1) == 'm') && i + 1 < end {
                    // -emment: a
                    if at(i + 1) == 'm' && at(i + 2) == 'm' && starts_at(&w, i + 3, "en") && i > 0 {
                        out.push_str("am");
                        i += 3;
                        continue;
                    }
                    if i == 0 && (starts_at(&w, 0, "emm") || starts_at(&w, 0, "enn")) {
                        out.push_str(if at(1) == 'm' { "ɑ̃m" } else { "ɑ̃n" });
                        i = 3;
                        continue;
                    }
                    if nasal_ok(i + 1) {
                        let pv = if i > 0 { w[i - 1] } else { '\0' };
                        let after = at(i + 2);
                        let at_end = i + 2 >= end;
                        if matches!(pv, 'i' | 'y' | 'é')
                            && (at_end && !(ent_noun && pv == 'i' && ends(&w, "ient") || ent_noun && pv == 'i' && ends(&w, "ients"))
                                || (!at_end && (!matches!(after, 'c' | 't' | 's') || after == 't' && at(i + 3) == 'ô')))
                        {
                            out.push_str("ɛ̃");
                        } else if at_end && i >= 2 && groups >= 2 && !matches!(pv, 'i' | 'y' | 'é') && tail.is_none() && at(i + 1) == 'n' {
                            out.push_str("ɛn");
                        } else {
                            out.push_str("ɑ̃");
                        }
                        i += 2;
                        continue;
                    }
                }
                // e at the end of the pronounced part
                if i + 1 >= end {
                    match tail {
                        Some('t') => out.push('ɛ'),
                        Some('z') | Some('r') | Some('d') | Some('s') | Some('f') => out.push('e'),
                        _ => {
                            if groups <= 1 {
                                out.push('ə');
                            }
                        }
                    }
                    i += 1;
                    continue;
                }
                let n1 = at(i + 1);
                let n2 = if i + 2 < end { at(i + 2) } else { '\0' };
                let after_u = i > 1 && w[i - 1] == 'u' && matches!(w[i - 2], 'q' | 'g');
                if i > 0 && is_vowel_letter(w[i - 1]) && !after_u && is_cons_letter(n1) && i + 2 < end && is_vowel_letter(n2) {
                    i += 1;
                    continue;
                }
                if n1 == 'x' {
                    out.push('ɛ');
                } else if i == 0 && matches!((n1, n2), ('s', 's') | ('f', 'f') | ('c', 'c')) {
                    out.push('e');
                } else if i == 1 && w[0] == 'r' && n1 == 's' && n2 == 's' {
                    out.push('ə');
                } else if is_c(i + 1) && i + 2 >= end {
                    out.push('ɛ'); // final pronounced consonant: sel, avec, chef
                } else if is_c(i + 1) && is_cons_letter(n2) && i + 2 < end {
                    let cl = matches!(n2, 'r' | 'l')
                        && matches!(n1, 'p' | 'b' | 't' | 'd' | 'c' | 'g' | 'f' | 'v');
                    let dg = matches!((n1, n2), ('c', 'h') | ('p', 'h') | ('t', 'h') | ('g', 'n'))
                        && !(n1 == 'c' && is_cons_letter(at(i + 3)));
                    if cl || dg {
                        out.push(SCHWA);
                    } else {
                        out.push('ɛ');
                    }
                } else {
                    out.push(SCHWA);
                }
                i += 1;
            }
            'é' => {
                out.push('e');
                i += 1;
            }
            'è' | 'ê' | 'ë' => {
                out.push('ɛ');
                i += 1;
            }
            'i' | 'î' | 'ï' => {
                if (at(i + 1) == 'n' || at(i + 1) == 'm') && i + 1 < end && nasal_ok(i + 1) {
                    out.push_str("ɛ̃");
                    i += 2;
                    continue;
                }
                if at(i + 1) == 'l' && at(i + 2) == 'l' && i + 2 < end {
                    let pre: String = w[..i].iter().collect();
                    let il = (i == 0)
                        || matches!(pre.as_str(), "v" | "m" | "tranqu" | "l" | "osc" | "dist" | "pup" | "achi" | "codic")
                        || starts_at(&w, 0, "vill") || starts_at(&w, 0, "mill") || starts_at(&w, 0, "tranquill");
                    if il {
                        out.push_str("il");
                        i += 3;
                        if i < end && w[i] == 'i' && is_v(i + 1) {
                            out.push('j');
                            i += 1;
                        }
                        continue;
                    }
                    out.push_str("ij");
                    i += 3;
                    if i < end && w[i] == 'i' {
                        i += 1;
                    }
                    continue;
                }
                let pv = if i > 0 { w[i - 1] } else { '\0' };
                let ppv = if i > 1 { w[i - 2] } else { '\0' };
                let cluster = matches!(pv, 'r' | 'l') && is_cons_letter(ppv) && ppv != pv;
                if is_v(i + 1) && !cluster && c != 'î' {
                    out.push('j');
                } else {
                    out.push('i');
                }
                i += 1;
            }
            'o' | 'ô' | 'ö' => {
                if c == 'o' && (at(i + 1) == 'i' || at(i + 1) == 'î') {
                    if at(i + 2) == 'n' && i + 2 < end && nasal_ok(i + 2) {
                        out.push_str("wɛ̃");
                        i += 3;
                    } else {
                        out.push_str("wa");
                        i += 2;
                    }
                    continue;
                }
                if c == 'o' && at(i + 1) == 'y' {
                    out.push_str(if is_v(i + 2) { "waj" } else { "wa" });
                    i += 2;
                    continue;
                }
                if c == 'o' && matches!(at(i + 1), 'u' | 'ù' | 'û') {
                    if at(i + 2) == 'i' && at(i + 3) == 'l' && (i + 4 >= end || at(i + 4) == 'l') && i + 3 < end {
                        out.push_str("uj");
                        i += if at(i + 4) == 'l' { 5 } else { 4 };
                        continue;
                    }
                    if is_v(i + 2) && !(at(i + 2) == 'e' && i + 3 >= end) {
                        out.push('w');
                    } else {
                        out.push('u');
                    }
                    i += 2;
                    continue;
                }
                if c == 'o' && at(i + 1) == 'o' {
                    out.push('u');
                    i += 2;
                    continue;
                }
                if c == 'o' && (at(i + 1) == 'n' || at(i + 1) == 'm') && i + 1 < end && nasal_ok(i + 1) {
                    out.push_str("ɔ̃");
                    i += 2;
                    continue;
                }
                if c == 'o' && at(i + 1) == 'e' && i + 1 < end && at(i + 2) != 'u' {
                    out.push_str("wa");
                    i += 2;
                    continue;
                }
                if c != 'o' {
                    out.push('o');
                    if c == 'ô' && !w[i + 1..end].iter().any(|&x| is_vowel_letter(x)) {
                        out.push('ː');
                    }
                    i += 1;
                    continue;
                }
                // plain o
                let mut k = i + 1;
                while k < end && is_cons_letter(w[k]) {
                    k += 1;
                }
                let mut ncons = k - (i + 1);
                for q in i + 1..k.min(end).saturating_sub(1) {
                    if matches!((w[q], w[q + 1]), ('c', 'h') | ('p', 'h') | ('t', 'h') | ('g', 'n') | ('q', 'u')) {
                        ncons -= 1;
                    }
                }
                let o = if ncons == 0 {
                    'o'
                } else if k >= end {
                    // closed last syllable
                    let rest: String = w[i + 1..end].iter().collect();
                    let full: String = w[i + 1..].iter().collect();
                    if (rest == "s" || rest == "z") && full.starts_with(&rest) && end < n {
                        'o'
                    } else if rest == "m" && end < n {
                        'o'
                    } else {
                        'ɔ'
                    }
                } else if (ncons >= 2 && !(ncons == 2 && w[i + 1] == 'r' && w[i + 2] == 'r')) || w[i + 1] == 'x' {
                    'ɔ'
                } else {
                    'o'
                };
                out.push(o);
                i += 1;
            }
            'œ' => {
                if at(i + 1) == 'u' {
                    i = eu(&w, i, i + 2, end, &mut out);
                    continue;
                }
                if at(i + 1) == 'i' && at(i + 2) == 'l' {
                    out.push_str("œj");
                    i += 3;
                    continue;
                }
                out.push('e');
                i += 1;
            }
            'u' | 'ù' | 'û' | 'ü' => {
                if c == 'u' && (at(i + 1) == 'n' || at(i + 1) == 'm') && i + 1 < end && nasal_ok(i + 1) {
                    if at(i + 1) == 'm' && i + 2 >= n {
                        out.push_str("ɔm");
                    } else {
                        out.push_str("œ̃");
                    }
                    i += 2;
                    continue;
                }
                if c == 'u' && at(i + 1) == 'e' && at(i + 2) == 'i' && at(i + 3) == 'l' && i > 0 && matches!(w[i - 1], 'c' | 'g') {
                    out.push_str("œj");
                    i += 4;
                    if at(i) == 'l' {
                        i += 1;
                    }
                    continue;
                }
                out.push('y');
                if c == 'û' && !w[i + 1..end].iter().any(|&x| is_vowel_letter(x)) {
                    out.push('ː');
                }
                i += 1;
            }
            'y' | 'ÿ' => {
                if (at(i + 1) == 'n' || at(i + 1) == 'm') && i + 1 < end && nasal_ok(i + 1) {
                    out.push_str("ɛ̃");
                    i += 2;
                    continue;
                }
                if is_v(i + 1) {
                    out.push('j');
                } else {
                    out.push('i');
                }
                i += 1;
            }
            'b' => {
                out.push('b');
                i += if at(i + 1) == 'b' { 2 } else { 1 };
            }
            'c' => {
                let d = at(i + 1);
                if d == 'h' {
                    let k = if i + 2 < n { w[i + 2] } else { '\0' };
                    let hard = matches!(k, 'r' | 'l')
                        || (i + 2 < end && is_cons_letter(k))
                        || starts_at(&w, 0, "orch")
                        || starts_at(&w, 0, "psych")
                        || starts_at(&w, 0, "techn")
                        || starts_at(&w, 0, "chœur")
                        || word == "écho" || word == "échos"
                        || starts_at(&w, 0, "archéo")
                        || starts_at(&w, 0, "chaos")
                        || starts_at(&w, 0, "chorale");
                    out.push(if hard { 'k' } else { 'ʃ' });
                    i += 2;
                    continue;
                }
                if d == 'c' {
                    if matches!(at(i + 2), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') {
                        out.push_str("ks");
                    } else {
                        out.push('k');
                    }
                    i += 2;
                    continue;
                }
                if d == 'k' || (d == 'q' && at(i + 2) == 'u') {
                    i += 1;
                    continue;
                }
                if matches!(d, 'e' | 'i' | 'y' | 'é' | 'è' | 'ê' | 'ë' | 'î' | 'ï') {
                    if !(i > 0 && w[i - 1] == 'x') {
                        out.push('s');
                    }
                } else {
                    out.push('k');
                }
                i += 1;
            }
            'ç' => {
                out.push('s');
                i += 1;
            }
            'd' => {
                out.push('d');
                i += if at(i + 1) == 'd' { 2 } else { 1 };
            }
            'f' => {
                out.push('f');
                i += if at(i + 1) == 'f' { 2 } else { 1 };
            }
            'g' => {
                let d = at(i + 1);
                if d == 'n' && i + 1 < end {
                    if i + 2 >= end {
                        out.push_str(if end + 1 == n && w[n - 1] == 'e' { "ɲ" } else { "nj" });
                    } else if at(i + 2) == 'i' && (ends(&w, "gnie") || ends(&w, "gnies")) {
                        out.push('n');
                    } else if at(i + 2) == 'i' {
                        out.push('ɲ');
                    } else {
                        out.push_str("nj");
                    }
                    i += 2;
                    continue;
                }
                if d == 'u' && matches!(at(i + 2), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') {
                    out.push('ɡ');
                    i += 2;
                    continue;
                }
                if d == 'g' {
                    out.push('ɡ');
                    i += 2;
                    continue;
                }
                if matches!(d, 'e' | 'i' | 'y' | 'é' | 'è' | 'ê' | 'î') {
                    out.push('ʒ');
                    if d == 'e' && matches!(at(i + 2), 'a' | 'o' | 'â' | 'ô') {
                        i += 2;
                        continue;
                    }
                } else if i + 1 >= end && ends(&w[..end], "ing") {
                    if out.ends_with("ɛ̃") {
                        out.truncate(out.len() - "ɛ̃".len());
                    }
                    out.push_str("iŋ");
                } else {
                    out.push('ɡ');
                }
                i += 1;
            }
            'h' => {
                i += 1;
            }
            'j' => {
                out.push('ʒ');
                i += 1;
            }
            'k' => {
                out.push('k');
                i += if at(i + 1) == 'h' { 2 } else { 1 };
            }
            'l' => {
                out.push('l');
                i += if at(i + 1) == 'l' { 2 } else { 1 };
            }
            'm' => {
                out.push('m');
                i += if at(i + 1) == 'm' { 2 } else { 1 };
            }
            'n' => {
                out.push('n');
                i += if at(i + 1) == 'n' { 2 } else { 1 };
            }
            'p' => {
                if at(i + 1) == 'h' {
                    out.push('f');
                    i += 2;
                    continue;
                }
                if i > 0 && w[i - 1] == 'm' && matches!(at(i + 1), 't' | 's') {
                    i += 1;
                    continue;
                }
                out.push('p');
                i += if at(i + 1) == 'p' { 2 } else { 1 };
            }
            'q' => {
                out.push('k');
                i += if at(i + 1) == 'u' { 2 } else { 1 };
            }
            'r' => {
                out.push('ʁ');
                i += if at(i + 1) == 'r' || at(i + 1) == 'h' { 2 } else { 1 };
            }
            's' => {
                let d = at(i + 1);
                if d == 'c' && at(i + 2) == 'h' {
                    out.push('ʃ');
                    i += 3;
                    continue;
                }
                if d == 'h' {
                    out.push('ʃ');
                    i += 2;
                    continue;
                }
                if d == 'c' && matches!(at(i + 2), 'e' | 'i' | 'y' | 'é' | 'è' | 'ê') {
                    out.push('s');
                    i += 2;
                    continue;
                }
                if d == 's' {
                    out.push('s');
                    i += 2;
                    continue;
                }
                let pv = if i > 0 { w[i - 1] } else { '\0' };
                if i > 0 && is_vowel_letter(pv) && is_vowel_letter(at(i + 1)) {
                    out.push('z');
                } else {
                    out.push('s');
                }
                i += 1;
            }
            't' => {
                let d = at(i + 1);
                if d == 'h' {
                    out.push('t');
                    i += 2;
                    continue;
                }
                if d == 't' {
                    out.push('t');
                    i += 2;
                    continue;
                }
                let pv = if i > 0 { w[i - 1] } else { '\0' };
                if d == 'i' && i > 0 && !matches!(pv, 's' | 'x') {
                    let r: String = w[i + 2..].iter().collect();
                    let soft = r.starts_with("on")
                        || r.starts_with("el")
                        || r.starts_with("al")
                        || r.starts_with("eux")
                        || r.starts_with("ence")
                        || (r.starts_with("ent") && ent_noun)
                        || (r.starts_with("en") && (starts_at(&w, 0, "patien") || starts_at(&w, 0, "impatien")))
                        || (r == "e" || r == "es") && ends(&w[..i], "a") && i >= 4;
                    if soft {
                        out.push('s');
                        i += 1;
                        continue;
                    }
                }
                out.push('t');
                i += 1;
            }
            'v' => {
                out.push('v');
                i += 1;
            }
            'w' => {
                out.push('w');
                i += 1;
            }
            'x' => {
                let pv = if i > 0 { w[i - 1] } else { '\0' };
                if pv == 'e' && (i == 1 || starts_at(&w, 0, "inex") || starts_at(&w, 0, "hex")) && (is_v(i + 1) || at(i + 1) == 'h') {
                    out.push_str("ɡz");
                } else {
                    out.push_str("ks");
                }
                i += 1;
            }
            'z' => {
                out.push('z');
                i += if at(i + 1) == 'z' { 2 } else { 1 };
            }
            _ => {
                i += 1;
            }
        }
    }
    (out, lia)
}

/// eu / œu: ø in an open syllable, œ before a pronounced consonant at the end.
fn eu(w: &[char], _start: usize, j: usize, end: usize, out: &mut String) -> usize {
    let at = |k: usize| -> char { if k < w.len() { w[k] } else { '\0' } };
    // euil, euill
    if at(j) == 'i' && at(j + 1) == 'l' && j + 1 < end {
        out.push_str("œj");
        return if at(j + 2) == 'l' { j + 3 } else { j + 2 };
    }
    if j >= end {
        out.push('ø');
        return j;
    }
    let mut k = j;
    while k < end && is_cons_letter(w[k]) {
        k += 1;
    }
    if k >= end {
        // closed final syllable
        let r: String = w[j..end].iter().collect();
        if r == "s" || r == "t" || r == "z" || r == "tr" || r == "n" {
            out.push('ø');
        } else {
            out.push('œ');
        }
    } else {
        out.push('ø');
    }
    j
}

fn keep_s(w: &str) -> bool {
    matches!(
        w,
        "bus" | "virus" | "campus" | "cactus" | "terminus" | "bonus" | "corpus" | "consensus"
            | "focus" | "lotus" | "papyrus" | "processus" | "prospectus" | "sinus" | "typhus"
            | "utérus" | "eucalyptus" | "hiatus" | "blocus" | "humus" | "rébus" | "vénus"
            | "tennis" | "iris" | "oasis" | "lys" | "maïs" | "jadis" | "vis" | "gratis" | "ibis"
            | "palmarès" | "aloès" | "albatros" | "rhinocéros" | "pathos" | "texas" | "reims"
            | "cassis" | "express" | "atlas" | "biceps" | "forceps" | "mars" | "plexus" | "anus"
            | "fœtus" | "minus" | "rictus" | "agnès" | "lapsus" | "thermos" | "cosmos" | "chaos"
            | "lexus" | "antivirus" | "linux" | "airbus" | "gps" | "sms" | "ios" | "macos" | "news"
    )
}

fn silent_x(w: &[char]) -> bool {
    ends(w, "aux") || ends(w, "eux") || ends(w, "oux") || ends(w, "oix") || ends(w, "aix")
        || ends(w, "rix") || ends(w, "ux") && !ends(w, "lux") || ends(w, "eix")
}

/// Drop e muet: after one consonant that follows a vowel, outside the first syllable.
fn drop_schwas(ph: &str) -> String {
    let p: Vec<char> = ph.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(p.len());
    for (k, &c) in p.iter().enumerate() {
        if c != SCHWA {
            out.push(c);
            continue;
        }
        let seen_vowel = out.iter().any(|&x| is_vowel_ph(x));
        let next_vowel_after = p[k + 1..].iter().any(|&x| is_vowel_ph(x) || x == SCHWA);
        let mut drop = false;
        if seen_vowel && next_vowel_after && out.len() >= 2 {
            let a = out[out.len() - 1];
            let mut b = out[out.len() - 2];
            if b == '\u{303}' && out.len() >= 3 {
                b = out[out.len() - 3];
            }
            let a_cons = !is_vowel_ph(a) && a != '\u{303}';
            // the consonant before must follow a vowel (or a glide after a vowel)
            if a_cons && (is_vowel_ph(b) || b == '\u{303}') {
                // keep it before a consonant + liquid or before another consonant cluster
                let n1 = p.get(k + 1).copied().unwrap_or('\0');
                let n2 = p.get(k + 2).copied().unwrap_or('\0');
                let cluster_after = !is_vowel_ph(n1) && !is_vowel_ph(n2) && n2 != '\u{303}' && n2 != '\0' && n2 != SCHWA && n2 != 'j' && n2 != 'w';
                if !cluster_after {
                    drop = true;
                }
            }
        }
        if !drop {
            out.push('ə');
        }
    }
    out.into_iter().collect()
}

// ---------------------------------------------------------------------------------------------
// Numbers
// ---------------------------------------------------------------------------------------------

const UNITS: [&str; 17] = [
    "zeʁo", "œ̃", "dø", "tʁwa", "katʁ", "sɛ̃k", "sis", "sɛt", "yit", "nœf", "dis", "ɔ̃z", "duz",
    "tʁɛz", "katɔʁz", "kɛ̃z", "sɛz",
];

/// 0..99 as one word, with forms (pause, before consonant, before vowel).
fn below100(n: u64) -> (String, String, String) {
    let tens = ["", "", "vɛ̃", "tʁɑ̃t", "kaʁɑ̃t", "sɛ̃kɑ̃t", "swasɑ̃t", "swasɑ̃t", "katʁəvɛ̃", "katʁəvɛ̃"];
    let (stem, last): (String, u64) = if n < 17 {
        (String::new(), n)
    } else if n < 20 {
        return match n {
            17 => ("disɛt".into(), "disɛt".into(), "disɛt".into()),
            18 => ("dizyit".into(), "dizyi".into(), "dizyit".into()),
            _ => ("diznœf".into(), "diznœf".into(), "diznœf".into()),
        };
    } else {
        let t = (n / 10) as usize;
        let mut u = n % 10;
        if t == 7 || t == 9 {
            u += 10;
        }
        let mut s = tens[t].to_string();
        if u == 0 {
            return forms_of(&s, n);
        }
        if u == 1 && t != 8 || u == 11 && t == 7 {
            s.push_str(if s.ends_with('t') { "e" } else { "te" });
        } else if t != 8 && t != 9 && !s.ends_with('t') {
            s.push('t');
        }
        if u >= 17 {
            let teen = below100(u);
            return (format!("{s}{}", teen.0), format!("{s}{}", teen.1), format!("{s}{}", teen.2));
        } else {
            (s, u)
        }
    };
    let (a, b, c) = unit_forms(last);
    (format!("{stem}{a}"), format!("{stem}{b}"), format!("{stem}{c}"))
}

fn forms_of(s: &str, n: u64) -> (String, String, String) {
    if n == 20 {
        return ("vɛ̃".into(), "vɛ̃".into(), "vɛ̃t".into());
    }
    (s.to_string(), s.to_string(), s.to_string())
}

fn unit_forms(u: u64) -> (String, String, String) {
    let base = UNITS[u as usize];
    match u {
        6 => ("sis".into(), "si".into(), "siz".into()),
        10 => ("dis".into(), "di".into(), "diz".into()),
        8 => ("yit".into(), "yi".into(), "yit".into()),
        2 => ("dø".into(), "dø".into(), "døz".into()),
        3 => ("tʁwa".into(), "tʁwa".into(), "tʁwaz".into()),
        _ => (base.into(), base.into(), base.into()),
    }
}

fn num_word(forms: (String, String, String), class: Class) -> W {
    let (p, c, v) = forms;
    let mut w = W::new(&p, class);
    if c != p {
        w.cons = Some(c);
    }
    if v != p {
        if let Some(rest) = v.strip_prefix(p.as_str()) {
            w.liaison = Some(rest.to_string());
        } else {
            w.vow = Some(v);
        }
    }
    w.vstart = p.starts_with(|c: char| is_vowel_ph(c));
    w.block = true;
    w.text = "#".into();
    w
}

/// Words for 1..999 (hundreds joined: døsɑ̃).
fn below1000(n: u64, out: &mut Vec<W>) {
    let h = n / 100;
    let r = n % 100;
    if h > 0 {
        let s = if h == 1 {
            "sɑ̃".to_string()
        } else {
            let pre = match h {
                6 => "si",
                8 => "yi",
                10 => "di",
                _ => UNITS[h as usize],
            };
            format!("{pre}sɑ̃")
        };
        out.push(num_word((s.clone(), s.clone(), s), Class::U));
    }
    if r > 0 {
        out.push(num_word(below100(r), Class::U));
    }
}

fn number_words(digits: &str, spaced: bool) -> Vec<W> {
    let mut out = Vec::new();
    let d = digits.trim_start_matches('0');
    let zeros = digits.len() - d.len();
    let lead = if d.is_empty() { zeros - 1 } else { zeros };
    for _ in 0..lead {
        out.push(num_word(("zeʁo".into(), "zeʁo".into(), "zeʁo".into()), Class::U));
    }
    if d.is_empty() {
        out.push(num_word(("zeʁo".into(), "zeʁo".into(), "zeʁo".into()), Class::U));
    } else if d.len() > 15 {
        for ch in d.chars() {
            let v = ch.to_digit(10).unwrap() as u64;
            out.push(num_word(unit_forms(v), Class::U));
        }
    } else {
        let n: u64 = d.parse().unwrap();
        let big = spaced || n >= 10000;
        let bil = n / 1_000_000_000;
        let mil = (n / 1_000_000) % 1000;
        let th = (n / 1000) % 1000;
        let rest = n % 1000;
        if bil > 0 {
            below1000(bil, &mut out);
            out.push(num_word(("miljaʁ".into(), "miljaʁ".into(), "miljaʁ".into()), Class::N));
        }
        if mil > 0 {
            below1000(mil, &mut out);
            out.push(num_word(("miljɔ̃".into(), "miljɔ̃".into(), "miljɔ̃".into()), Class::N));
        }
        if th > 0 {
            if th > 1 {
                below1000(th, &mut out);
            }
            out.push(num_word(("mil".into(), "mil".into(), "mil".into()), if big { Class::N } else { Class::U }));
        }
        if rest > 0 {
            below1000(rest, &mut out);
        }
    }
    if let Some(l) = out.last_mut() {
        l.class = Class::N;
    }
    if let Some(f) = out.first_mut() {
        if f.ph.starts_with("ɔ̃z") || f.ph.starts_with("yi") {
            f.block = true;
        } else {
            f.block = false;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Letters, acronyms, roman numerals
// ---------------------------------------------------------------------------------------------

fn letter_name(c: char) -> &'static str {
    match c {
        'a' | 'à' | 'â' => "a",
        'b' => "be",
        'c' | 'ç' => "se",
        'd' => "de",
        'e' => "ə",
        'é' => "e",
        'è' | 'ê' => "ɛ",
        'f' => "ɛf",
        'g' => "ʒe",
        'h' => "aʃ",
        'i' | 'î' => "i",
        'j' => "ʒi",
        'k' => "ka",
        'l' => "ɛl",
        'm' => "ɛm",
        'n' => "ɛn",
        'o' | 'ô' => "o",
        'p' => "pe",
        'q' => "ky",
        'r' => "ɛʁ",
        's' => "ɛs",
        't' => "te",
        'u' | 'ù' | 'û' => "y",
        'v' => "ve",
        'w' => "dubləve",
        'x' => "iks",
        'y' => "iɡʁɛk",
        'z' => "zɛd",
        _ => "",
    }
}

/// Spell a word letter by letter: secondary stress on each letter, primary on the last.
fn spelled(word: &str) -> W {
    let letters: Vec<&str> = word
        .chars()
        .flat_map(|c| c.to_lowercase())
        .map(letter_name)
        .filter(|s| !s.is_empty())
        .collect();
    let mut s = String::new();
    for (k, l) in letters.iter().enumerate() {
        let mark = if k + 1 == letters.len() { 'ˈ' } else { 'ˌ' };
        s.push_str(&put_stress(l, Some(mark)));
    }
    let mut w = W::new(&s, Class::Pre);
    w.vstart = letters.first().map_or(false, |l| l.starts_with(|c: char| is_vowel_ph(c)));
    w.letter = true;
    w.text = word.to_lowercase();
    w
}

fn roman(s: &str) -> Option<u64> {
    if s.is_empty() || !s.chars().all(|c| "IVXLC".contains(c)) {
        return None;
    }
    let val = |c| match c {
        'I' => 1,
        'V' => 5,
        'X' => 10,
        'L' => 50,
        'C' => 100,
        _ => 0,
    };
    let v: Vec<u64> = s.chars().map(val).collect();
    let mut t = 0i64;
    for k in 0..v.len() {
        if k + 1 < v.len() && v[k] < v[k + 1] {
            t -= v[k] as i64;
        } else {
            t += v[k] as i64;
        }
    }
    if t > 0 { Some(t as u64) } else { None }
}

/// Ordinal ending: "-ième" added to a number word.
fn ordinal(n: u64) -> W {
    if n == 1 {
        let mut w = W::new("pʁəmje", Class::N);
        w.liaison = Some("ʁ".into());
        return w;
    }
    let mut words = number_words(&n.to_string(), false);
    let last = words.pop().unwrap();
    let mut s = last.ph.clone();
    // cinq → cinquième, neuf → neuvième, final e dropped
    if s.ends_with("sɛ̃k") {
        s.push('j');
    } else if s.ends_with("nœf") {
        s.pop();
        s.push('v');
    } else if s.ends_with("œ̃") {
        s = format!("{}yn", &s[..s.len() - "œ̃".len()]);
    } else if s.ends_with("sis") || s.ends_with("dis") || s.ends_with("tʁwa") || s.ends_with("dø") {
        if s.ends_with("sis") || s.ends_with("dis") {
            s.pop();
        }
        s.push('z');
    } else if s.ends_with("sɑ̃") || s.ends_with("vɛ̃") || s.ends_with("mil") {
        if s.ends_with("vɛ̃") || s.ends_with("sɑ̃") {
            s.push('t');
        }
    }
    s.push_str("jɛm");
    let mut w = W::new(&s, Class::N);
    w.text = "#".into();
    w
}

// ---------------------------------------------------------------------------------------------
// Words in context
// ---------------------------------------------------------------------------------------------

fn h_blocks(w: &str) -> bool {
    BLOCKING.contains(&w)
}

/// One plain word (lower case) to W.
fn word(lw: &str, prev: &str) -> W {
    if let Some(f) = foreign(lw) {
        let mut w = W::new(f, Class::Pre);
        w.text = lw.to_string();
        w.vstart = lw.starts_with(|c: char| is_vowel_letter(c));
        return w;
    }
    let (ph, class, lia) = if let Some((p, c, l)) = lexicon(lw) {
        (p.to_string(), c, if l.is_empty() { None } else { Some(l.to_string()) })
    } else {
        let (p, l) = spell(lw, prev);
        let p = drop_schwas(&p);
        // words with silent -s, -x, -z take z; -ent verbs and listed -t words take t
        let mut l = l.map(|s| s.to_string());
        let ch: Vec<char> = lw.chars().collect();
        if l.as_deref() == Some("z")
            && ((ends(&ch, "is") && !ends(&ch, "uis") && !ends(&ch, "ais") && !ends(&ch, "ois"))
                || ends(&ch, "ix"))
        {
            l = None;
        }
        if ends(&ch, "ès") {
            l = None;
        }
        (p, Class::N, l)
    };
    let class = if lw == "que" && prev.to_lowercase() == "qu'est-ce" { Class::S } else { class };
    let mut w = W::new(&ph, class);
    w.liaison = lia;
    w.text = lw.to_string();
    let first = lw.chars().next().unwrap_or(' ');
    w.vstart = is_vowel_letter(first) || (first == 'h' && !h_blocks(lw));
    w.block = h_blocks(lw);
    if lw == "tous" {
        w.cons = Some("tu".into());
    }
    if lw == "six" || lw == "dix" {
        w.cons = Some(ph[..ph.len() - 1].to_string());
    }
    if lw == "huit" {
        w.cons = Some("yi".into());
    }
    if lw == "vingt" {
        w.liaison = Some("t".into());
    }
    w
}

const CLITICS: &[(&str, &str)] = &[
    ("l", "l"),
    ("d", "d"),
    ("j", "ʒ"),
    ("m", "m"),
    ("t", "t"),
    ("s", "s"),
    ("n", "n"),
    ("c", "s"),
    ("qu", "k"),
    ("jusqu", "ʒysk"),
    ("lorsqu", "lɔʁsk"),
    ("puisqu", "pyisk"),
    ("quoiqu", "kwak"),
    ("presqu", "pʁɛsk"),
];

/// A run of letters with apostrophes and hyphens (original case).
fn word_run(raw: &str, prev_text: &str, out: &mut Vec<Item>) {
    let lower = raw.to_lowercase();
    // whole-word entries first (aujourd'hui, quelqu'un, qu'est-ce)
    if lower == "qu'est-ce" {
        let mut w = W::new("kɛs", Class::Bare);
        w.glue = true;
        w.text = lower.clone();
        out.push(Item::W(w));
        return;
    }
    if lexicon(&lower).is_some() || foreign(&lower).is_some() {
        out.push(Item::W(word(&lower, prev_text)));
        return;
    }
    // hyphen compounds
    if lower.contains('-') {
        let parts: Vec<&str> = raw.split('-').filter(|p| !p.is_empty()).collect();
        let lparts: Vec<String> = parts.iter().map(|p| p.to_lowercase()).collect();
        let mut prev = prev_text.to_string();
        for (k, p) in parts.iter().enumerate() {
            let lp = &lparts[k];
            if lp == "ce" && k > 0 && lparts[k - 1] == "est" {
                // est-ce: "ɛs", then a space before que
                if let Some(Item::W(last)) = out.last_mut() {
                    last.ph = "ɛs".into();
                    last.liaison = None;
                    last.glue = false;
                }
                continue;
            }
            if lp == "t" && k > 0 {
                let mut w = W::new("t", Class::Bare);
                w.glue = true;
                out.push(Item::W(w));
                continue;
            }
            if lp == "je" && k > 0 {
                let mut w = W::new("ʒ", Class::Bare);
                w.text = "je".into();
                out.push(Item::W(w));
            } else {
                word_run(p, &prev, out);
            }
            if k + 1 < parts.len() {
                if let Some(Item::W(last)) = out.last_mut() {
                    last.glue = true;
                }
            }
            prev = lp.clone();
        }
        return;
    }
    // elision
    if let Some(pos) = lower.find('\'') {
        let head = &lower[..pos];
        let tail_raw = &raw[raw.find('\'').unwrap() + 1..];
        if let Some(cl) = CLITICS.iter().find(|c| c.0 == head) {
            let mut w = W::new(cl.1, Class::Bare);
            w.glue = true;
            w.text = format!("{head}'");
            out.push(Item::W(w));
            if !tail_raw.is_empty() {
                let pt = format!("{head}'");
                word_run(tail_raw, &pt, out);
            }
            return;
        }
        // unknown: drop the apostrophe
        let joined: String = raw.chars().filter(|&c| c != '\'').collect();
        word_run(&joined, prev_text, out);
        return;
    }
    // roman ordinals: XXIe, IIIe, Ier
    for suf in ["ème", "er", "e"] {
        if let Some(r) = raw.strip_suffix(suf) {
            if let Some(v) = roman(r) {
                if r.len() >= 1 && (r.len() >= 2 || suf != "e") {
                    out.push(Item::W(ordinal(v)));
                    return;
                }
            }
        }
    }
    // acronyms and single letters
    let chars: Vec<char> = raw.chars().collect();
    let upper = chars.len() >= 2 && chars.iter().all(|c| c.is_uppercase());
    if upper {
        if let Some(v) = roman(raw) {
            if prev_text.chars().next().map_or(false, |c| c.is_uppercase()) || v >= 2 && raw.len() >= 2 && is_name(prev_text) {
                out.extend(number_words(&v.to_string(), false).into_iter().map(Item::W));
                return;
            }
        }
        let pronounceable = matches!(lower.as_str(), "nasa" | "otan" | "covid" | "unesco" | "ovni" | "sida" | "unicef" | "insee" | "cnil");
        if !pronounceable && (chars.len() <= 3 || !chars.iter().any(|c| "AEIOUY".contains(*c))) {
            out.push(Item::W(spelled(raw)));
            return;
        }
    }
    if lexicon(&lower).is_none() && !chars.iter().any(|c| is_vowel_letter(c.to_lowercase().next().unwrap_or(*c))) {
        out.push(Item::W(spelled(raw)));
        return;
    }
    if chars.len() == 1 && !matches!(lower.as_str(), "a" | "à" | "y" | "ô" | "ù") {
        out.push(Item::W(spelled(raw)));
        return;
    }
    out.push(Item::W(word(&lower, prev_text)));
}

fn is_name(s: &str) -> bool {
    s.chars().next().map_or(false, |c| c.is_uppercase())
}

// ---------------------------------------------------------------------------------------------
// Text to items
// ---------------------------------------------------------------------------------------------

fn sym_word(ph: &str, vstart: bool) -> W {
    let mut w = W::new(ph, Class::N);
    w.vstart = vstart;
    w.text = ph.into();
    w
}

fn tokenize(text: &str) -> Vec<Item> {
    let text = text.replace('’', "'").replace('«', "“").replace('»', "”");
    let c: Vec<char> = text.chars().collect();
    let n = c.len();
    let mut out: Vec<Item> = Vec::new();
    let mut i = 0;
    let mut prev_text = String::new();
    let is_letter = |x: char| x.is_alphabetic();
    while i < n {
        let ch = c[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit() {
            // digits, with thousands groups "1 250"
            let mut digits = String::new();
            let mut spaced = false;
            let mut j = i;
            while j < n && c[j].is_ascii_digit() {
                digits.push(c[j]);
                j += 1;
            }
            loop {
                if j + 3 < n + 1
                    && j < n
                    && (c[j] == ' ' || c[j] == '\u{a0}' || c[j] == '\u{202f}')
                    && j + 3 < n + 1
                    && (j + 1..j + 4).all(|k| k < n && c[k].is_ascii_digit())
                    && !(j + 4 < n && c[j + 4].is_ascii_digit())
                    && digits.len() <= 3 + if spaced { 1000 } else { 0 }
                {
                    for k in j + 1..j + 4 {
                        digits.push(c[k]);
                    }
                    spaced = true;
                    j += 4;
                } else {
                    break;
                }
            }
            // ordinal suffix
            let mut k = j;
            let mut suf = String::new();
            while k < n && is_letter(c[k]) {
                suf.push(c[k]);
                k += 1;
            }
            let suf_l = suf.to_lowercase();
            let num: u64 = digits.trim_start_matches('0').parse().unwrap_or(0);
            match suf_l.as_str() {
                "er" | "re" | "ère" | "ier" | "ière" if num == 1 => {
                    let mut w = ordinal(1);
                    if suf_l != "er" && suf_l != "ier" {
                        w.ph = "pʁəmjɛʁ".into();
                        w.liaison = None;
                    }
                    out.push(Item::W(w));
                    i = k;
                    prev_text = "#".into();
                    continue;
                }
                "e" | "è" | "ème" | "eme" | "ième" | "nd" | "nde" if num > 0 => {
                    out.push(Item::W(ordinal(num)));
                    i = k;
                    prev_text = "#".into();
                    continue;
                }
                "h" => {
                    out.extend(number_words(&digits, spaced).into_iter().map(Item::W));
                    out.push(Item::W(spelled("h")));
                    i = j + 1;
                    prev_text = "h".into();
                    continue;
                }
                _ => {}
            }
            out.extend(number_words(&digits, spaced).into_iter().map(Item::W));
            prev_text = "#".into();
            i = j;
            continue;
        }
        if is_letter(ch) {
            let mut j = i;
            while j < n
                && (is_letter(c[j])
                    || ((c[j] == '\'' || c[j] == '-') && j + 1 < n && is_letter(c[j + 1]) && j > i))
            {
                j += 1;
            }
            // trailing apostrophe (jusqu' at end of run)
            if j < n && c[j] == '\'' {
                j += 1;
            }
            let raw: String = c[i..j].iter().collect();
            word_run(&raw, &prev_text, &mut out);
            prev_text = raw.to_lowercase();
            if raw.chars().next().map_or(false, |x| x.is_uppercase()) {
                prev_text = raw.clone();
                // keep case for roman numerals after names
            }
            i = j;
            continue;
        }
        let space_before = i > 0 && c[i - 1].is_whitespace();
        match ch {
            '%' => out.push(Item::W(sym_word("puʁsɑ̃", false))),
            '€' => out.push(Item::W(sym_word("əʁo", true))),
            '$' => out.push(Item::W(sym_word("dɔlaʁ", false))),
            '£' => out.push(Item::W(sym_word("livʁ", false))),
            '+' => out.push(Item::W(sym_word("plys", false))),
            '&' => out.push(Item::W(sym_word("e", true))),
            '@' => out.push(Item::W(sym_word("aʁɔbaz", true))),
            '°' => out.push(Item::W(sym_word("dəɡʁe", false))),
            ',' | '.' | '!' | '?' | ';' | ':' | '…' | '—' | '"' | '(' | ')' | '“' | '”' => {
                // runs like "..." count as one
                let mut j = i;
                let mut s = String::new();
                while j < n && ",.!?;:…—\"()“”".contains(c[j]) {
                    s.push(c[j]);
                    j += 1;
                }
                let sa = j < n && c[j].is_whitespace();
                out.push(Item::P(s, space_before, sa || j >= n));
                i = j;
                prev_text = String::new();
                continue;
            }
            '-' | '/' | '\'' | '*' | '#' | '_' | '=' | '<' | '>' | '|' | '[' | ']' | '{' | '}' => {}
            _ => {}
        }
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Stress and output
// ---------------------------------------------------------------------------------------------

/// Put a stress mark before the last vowel.
fn put_stress(ph: &str, mark: Option<char>) -> String {
    let Some(m) = mark else { return ph.to_string() };
    let v: Vec<char> = ph.chars().collect();
    let Some(mut pos) = v.iter().rposition(|&c| is_vowel_ph(c)) else { return ph.to_string() };
    if v[pos] == 'ə' {
        if let Some(p2) = v[..pos].iter().rposition(|&c| is_vowel_ph(c)) {
            pos = p2;
        }
    }
    let mut s: String = v[..pos].iter().collect();
    s.push(m);
    s.extend(v[pos..].iter());
    s
}

fn render(items: &[Item]) -> String {
    let mut out = String::new();
    let mut need_space = false;
    for (k, it) in items.iter().enumerate() {
        match it {
            Item::P(s, before, after) => {
                if *before && !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(s);
                need_space = *after;
            }
            Item::W(w) => {
                if need_space && !out.is_empty() {
                    out.push(' ');
                }
                let next = match items.get(k + 1) {
                    Some(Item::W(nw)) => Some(nw),
                    _ => None,
                };
                let clause_end = next.is_none();
                let mut ph = match next {
                    Some(nw) if nw.letter => w.ph.clone(),
                    Some(nw) if nw.vstart && !nw.block => w.vow.clone().unwrap_or_else(|| w.ph.clone()),
                    Some(_) => w.cons.clone().unwrap_or_else(|| w.ph.clone()),
                    None => w.ph.clone(),
                };
                let mark = match w.class {
                    Class::N => Some('ˈ'),
                    Class::U => if clause_end { Some('ˈ') } else { None },
                    Class::S => Some(if clause_end { 'ˈ' } else { 'ˌ' }),
                    Class::Pre | Class::Bare => None,
                };
                ph = put_stress(&ph, mark);
                if let Some(nw) = next {
                    if nw.vstart && !nw.block && !nw.letter {
                        if let Some(l) = &w.liaison {
                            if l == "v" || w.text == "neuf" {
                            } else {
                                ph.push_str(l);
                            }
                        }
                        if w.ph.ends_with("nœf") && w.text == "#" && matches!(nw.text.as_str(), "heures" | "heure" | "ans" | "an") {
                            ph.pop();
                            ph.push('v');
                        }
                    }
                }
                out.push_str(&ph);
                need_space = !w.glue;
            }
        }
    }
    out.trim().to_string()
}

/// French text to Kokoro phonemes.
pub fn phonemes(text: &str) -> String {
    let items = tokenize(text);
    render(&items)
}

#[cfg(test)]
mod tests {
    use super::phonemes;

    #[test]
    fn words_and_liaison() {
        assert_eq!(phonemes("J'ai ouvert Chrome."), "ʒe uvˈɛʁ kʁˈom.");
        assert_eq!(phonemes("Les enfants ont fini."), "lez ɑ̃fˈɑ̃z ˈɔ̃ finˈi.");
        assert_eq!(phonemes("Ils parlent avec la fille."), "il pˈaʁlt avˌɛk la fˈij.");
        assert_eq!(phonemes("C'est un bon ami."), "sɛt œ̃ bˈɔ̃n amˈi.");
        assert_eq!(phonemes("le président, ils président"), "lə pʁezidˈɑ̃, il pʁezˈid");
    }

    #[test]
    fn numbers() {
        assert_eq!(phonemes("Il est 14:30."), "il ɛ katˈɔʁz:tʁˈɑ̃t.");
        assert_eq!(phonemes("Ça coûte 12,99 €."), "sa kˈut dˈuz,katʁəvɛ̃diznˈœf əʁˈo.");
        assert_eq!(phonemes("en 1889"), "ɑ̃ mil yisɑ̃ katʁəvɛ̃nˈœf");
        assert_eq!(phonemes("6 heures, 6 jours"), "sˈiz ˈœʁ, sˈi ʒˈuʁ");
        assert_eq!(phonemes("le 1er mai"), "lə pʁəmjˈe mˈɛ");
    }

    #[test]
    fn odd_input_does_not_panic() {
        for t in ["", "...", "'", "-", "12345678901234567890", "😀", "A-t-il", "« x »", "3e", "IIe"] {
            let _ = phonemes(t);
        }
    }
}
