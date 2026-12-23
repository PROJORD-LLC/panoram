//! French (France's pronunciation, as Kokoro's French voice learned it).

use super::Language;

pub static LANG: Language = Language {
    code: "fr",
    whisper: "fr",
    english_name: "French",
    own_name: "français",
    names: &["french", "français", "francais", "francés", "frances", "francese", "francês", "फ्रेंच", "फ़्रेंच", "フランス語", "法语", "法文"],
    locales: &["fr"],
    spaced: true,
    voices: &["ff_siwis"],
    hint: " Ouvre Chrome. Clique sur la barre de recherche, tape YouTube et appuie sur Entrée. Descends un peu. Arrête. Passe à Spotify. Encore un peu. Ferme cet onglet.",
    filler: &["hé", "eh", "pano", "panoram", "s'il", "te", "plaît", "vous", "plait", "maintenant", "bon", "alors", "allez", "tu", "peux"],
    phrases: &[
        ("arrête", "stop"), ("stop", "stop"), ("arrête ça", "stop"), ("attends", "stop"), ("annule", "stop"), ("laisse tomber", "stop"),
        ("non non", "stop"), ("stoppe", "stop"), ("ça suffit", "stop"), ("pause", "stop"),
        ("éteins-toi", "turn off"), ("éteins toi", "turn off"), ("arrête d'écouter", "turn off"), ("désactive-toi", "turn off"), ("éteins le programme", "turn off"),
        ("va dormir", "go to sleep"), ("dors", "go to sleep"), ("endors-toi", "go to sleep"), ("au dodo", "go to sleep"), ("mets-toi en veille", "go to sleep"),
        ("tais-toi", "turn off voice"), ("silence", "turn off voice"), ("arrête de parler", "turn off voice"), ("ne parle plus", "turn off voice"), ("coupe la voix", "turn off voice"),
        ("parle-moi", "turn on voice"), ("parle à voix haute", "turn on voice"), ("remets la voix", "turn on voice"), ("active la voix", "turn on voice"),
        ("efface ça", "clear"), ("efface le message", "clear"), ("cache le message", "clear"), ("enlève ça", "clear"), ("efface", "clear"),
        ("tu me gênes", "you're in the way"), ("tu gênes", "you're in the way"), ("pousse-toi", "you're in the way"), ("dégage", "you're in the way"),
        ("oui", "yes"), ("oui vas-y", "yes"), ("vas-y", "go ahead"), ("allez-y", "go ahead"), ("bien sûr", "yes"), ("fais-le", "yes"),
        ("d'accord", "yes"), ("ouais", "yes"), ("je confirme", "yes"), ("oui fais-le", "yes"), ("c'est bon", "yes"),
        ("non", "no"), ("non merci", "no"),
    ],
    no_words: &["non", "attends", "annule", "jamais", "mais", "pas"],
    switch_words: &["parle", "parle-moi", "parler", "change", "langue", "réponds", "utilise", "passe"],
    moves: &[
        ("déplace-toi", "move"), ("déplace toi", "move"), ("bouge", "move"), ("va", "move"), ("mets-toi", "move"), ("retourne", "back"), ("reviens", "back"),
        ("à", ""), ("a", ""), ("en", ""), ("la", ""), ("le", ""), ("de", ""), ("du", ""), ("vers", ""), ("côté", ""), ("coin", ""), ("l'écran", ""), ("écran", ""),
        ("gauche", "left"), ("droite", "right"), ("haut", "top"), ("bas", "bottom"), ("milieu", "middle"), ("centre", "middle"),
        ("un peu", "a little"), ("un petit peu", "a little"), ("ta place", "back"),
    ],
    verbs: &["ouvre", "ferme", "clique", "appuie", "tape", "écris", "cherche", "descends", "monte", "mets", "lance", "joue", "copie", "colle", "enregistre", "envoie", "va", "réduis", "agrandis", "sélectionne", "recharge", "annule"],
    offer_yes: &["oui", "we", "wee", "weed", "ouais", "way", "d accord", "dakar", "bien sur"],
    verbs_last: false,
    topic_stops: &["de", "du", "des", "d'", "à", "au", "aux", "pour", "avec", "sur", "en", "dans", "chez", "et", "ou", "que", "maintenant", "aujourd'hui", "demain", "stp", "svp"],
    rude: &["putain", "merde", "connard", "connasse", "salope", "pute", "enculé", "bite", "couille", "nique", "porno", "sexe", "tuer", "drogue"],
    text: include_str!("text/fr.tsv"),
};
