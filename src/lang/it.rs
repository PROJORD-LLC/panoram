//! Italian.

use super::Language;

pub static LANG: Language = Language {
    code: "it",
    whisper: "it",
    english_name: "Italian",
    own_name: "italiano",
    names: &["italian", "italiano", "italien", "इतालवी", "イタリア語", "意大利语", "意大利文"],
    locales: &["it"],
    spaced: true,
    voices: &["if_sara", "im_nicola"],
    hint: " Apri Chrome. Clicca sulla barra di ricerca, scrivi YouTube e premi Invio. Scorri giù. Fermati. Passa a Spotify. Ancora un po'. Chiudi questa scheda.",
    filler: &["ehi", "pano", "panoram", "per", "favore", "ora", "adesso", "dai", "allora", "puoi", "potresti", "senti"],
    phrases: &[
        ("fermati", "stop"), ("ferma", "stop"), ("stop", "stop"), ("basta", "stop"), ("aspetta", "stop"), ("annulla", "stop"), ("lascia perdere", "stop"),
        ("no no", "stop"), ("ferma tutto", "stop"), ("alt", "stop"),
        ("spegniti", "turn off"), ("spegni il programma", "turn off"), ("smetti di ascoltare", "turn off"), ("disattivati", "turn off"),
        ("vai a dormire", "go to sleep"), ("dormi", "go to sleep"), ("a nanna", "go to sleep"), ("mettiti in pausa", "go to sleep"),
        ("stai zitto", "turn off voice"), ("stai zitta", "turn off voice"), ("zitto", "turn off voice"), ("silenzio", "turn off voice"), ("smetti di parlare", "turn off voice"), ("non parlare", "turn off voice"),
        ("parlami", "turn on voice"), ("parla ad alta voce", "turn on voice"), ("attiva la voce", "turn on voice"), ("rimetti la voce", "turn on voice"),
        ("cancella", "clear"), ("cancella il messaggio", "clear"), ("togli il messaggio", "clear"), ("nascondi il messaggio", "clear"), ("togli quello", "clear"),
        ("sei in mezzo", "you're in the way"), ("mi dai fastidio", "you're in the way"), ("spostati", "you're in the way"), ("levati di mezzo", "you're in the way"),
        ("sì", "yes"), ("si", "yes"), ("sì vai", "yes"), ("vai", "go ahead"), ("vai pure", "go ahead"), ("certo", "yes"), ("fallo", "yes"),
        ("va bene", "yes"), ("d'accordo", "yes"), ("confermo", "yes"), ("sì fallo", "yes"), ("ok", "yes"),
        ("no", "no"), ("no grazie", "no"),
    ],
    no_words: &["no", "aspetta", "annulla", "mai", "ma", "non"],
    switch_words: &["parla", "parlami", "parlare", "cambia", "lingua", "rispondi", "usa", "passa"],
    moves: &[
        ("spostati", "move"), ("sposta", "move"), ("vai", "move"), ("mettiti", "move"), ("torna", "back"),
        ("a", ""), ("in", ""), ("al", ""), ("alla", ""), ("la", ""), ("il", ""), ("verso", ""), ("lato", ""), ("angolo", ""), ("dello", ""), ("schermo", ""),
        ("sinistra", "left"), ("destra", "right"), ("alto", "top"), ("su", "top"), ("basso", "bottom"), ("giù", "bottom"), ("centro", "middle"), ("mezzo", "middle"),
        ("un po'", "a little"), ("un pochino", "a little"), ("al tuo posto", "back"),
    ],
    verbs: &["apri", "chiudi", "clicca", "premi", "scrivi", "cerca", "scorri", "metti", "avvia", "riproduci", "copia", "incolla", "salva", "invia", "manda", "vai", "riduci", "seleziona", "ricarica"],
    offer_yes: &["si", "see", "sea", "certo", "va bene", "chair to"],
    verbs_last: false,
    topic_stops: &["di", "del", "della", "a", "al", "alla", "per", "con", "su", "sul", "in", "nel", "da", "dal", "e", "o", "che", "ora", "adesso", "oggi", "domani"],
    rude: &["cazzo", "merda", "stronz", "puttan", "troia", "vaffan", "coglion", "figa", "porno", "sesso", "nud", "uccid", "droga"],
    text: include_str!("text/it.tsv"),
};
