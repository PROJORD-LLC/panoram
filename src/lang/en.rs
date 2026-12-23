//! English: the language the code is written in. Its phrases and lines are the code's own (see
//! mod.rs), so this table only names it, its voices and its speech model's hint.

use super::Language;

pub static LANG: Language = Language {
    code: "en",
    whisper: "en",
    english_name: "English",
    own_name: "English",
    names: &["english", "inglés", "ingles", "anglais", "inglese", "inglês", "अंग्रेज़ी", "अंग्रेजी", "इंग्लिश", "英語", "英语", "英文"],
    locales: &["en"],
    spaced: true,
    voices: &["af_heart", "am_fenrir", "bf_isabella", "bm_fable"],
    hint: "",
    filler: &[],
    phrases: &[],
    no_words: &[],
    switch_words: &["speak", "talk", "switch", "change", "use", "language", "reply", "answer"],
    moves: &[],
    verbs: &[],
    offer_yes: &[],
    verbs_last: false,
    topic_stops: &[],
    rude: &[],
    text: "",
};
