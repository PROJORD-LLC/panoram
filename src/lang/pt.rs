//! Brazilian Portuguese.

use super::Language;

pub static LANG: Language = Language {
    code: "pt-BR",
    whisper: "pt",
    english_name: "Brazilian Portuguese",
    own_name: "português do Brasil",
    names: &["portuguese", "brazilian portuguese", "português", "portugues", "português do brasil", "portugués", "portugais", "portoghese", "पुर्तगाली", "ポルトガル語", "葡萄牙语", "葡萄牙文"],
    locales: &["pt-BR"],
    spaced: true,
    voices: &["pf_dora", "pm_alex"],
    hint: " Abre o Chrome. Clica na barra de pesquisa, digita YouTube e aperta Enter. Desce um pouco. Para. Muda pro Spotify. Mais um pouco. Fecha essa aba.",
    filler: &["ei", "ô", "pano", "panoram", "por", "favor", "agora", "aí", "então", "pode", "você", "vai", "tá"],
    phrases: &[
        ("para", "stop"), ("pare", "stop"), ("chega", "stop"), ("espera", "stop"), ("cancela", "stop"), ("deixa pra lá", "stop"),
        ("não não", "stop"), ("para tudo", "stop"), ("peraí", "stop"),
        ("desliga", "turn off"), ("se desliga", "turn off"), ("para de ouvir", "turn off"), ("desativa", "turn off"),
        ("vai dormir", "go to sleep"), ("dorme", "go to sleep"), ("dormir", "go to sleep"),
        ("fica quieto", "turn off voice"), ("fica quieta", "turn off voice"), ("cala a boca", "turn off voice"), ("silêncio", "turn off voice"), ("para de falar", "turn off voice"), ("não fala", "turn off voice"),
        ("fala comigo", "turn on voice"), ("fala em voz alta", "turn on voice"), ("liga a voz", "turn on voice"), ("ativa a voz", "turn on voice"),
        ("apaga isso", "clear"), ("apaga a mensagem", "clear"), ("tira a mensagem", "clear"), ("esconde a mensagem", "clear"), ("limpa", "clear"),
        ("você tá no caminho", "you're in the way"), ("tá no caminho", "you're in the way"), ("sai da frente", "you're in the way"), ("chega pra lá", "you're in the way"),
        ("sim", "yes"), ("sim pode", "yes"), ("pode", "go ahead"), ("vai", "go ahead"), ("claro", "yes"), ("faz", "yes"),
        ("tá bom", "yes"), ("beleza", "yes"), ("confirmo", "yes"), ("pode fazer", "yes"), ("com certeza", "yes"),
        ("não", "no"), ("não obrigado", "no"), ("não obrigada", "no"),
    ],
    no_words: &["não", "nao", "espera", "cancela", "nunca", "mas"],
    switch_words: &["fala", "falar", "fale", "muda", "idioma", "língua", "responde", "usa"],
    moves: &[
        ("move", "move"), ("mexe", "move"), ("vai", "move"), ("vá", "move"), ("se", ""), ("volta", "back"),
        ("pra", ""), ("para", ""), ("a", ""), ("o", ""), ("na", ""), ("no", ""), ("da", ""), ("do", ""), ("lado", ""), ("canto", ""), ("tela", ""),
        ("esquerda", "left"), ("direita", "right"), ("cima", "top"), ("baixo", "bottom"), ("meio", "middle"), ("centro", "middle"),
        ("um pouco", "a little"), ("um pouquinho", "a little"), ("seu lugar", "back"),
    ],
    verbs: &["abre", "abra", "fecha", "feche", "clica", "clique", "aperta", "digita", "escreve", "procura", "pesquisa", "desce", "sobe", "coloca", "toca", "copia", "cola", "salva", "envia", "manda", "minimiza", "seleciona", "recarrega"],
    offer_yes: &["sim", "seem", "sing", "seen", "si", "claro", "pode", "beleza"],
    verbs_last: false,
    topic_stops: &["de", "do", "da", "dos", "das", "em", "no", "na", "a", "ao", "para", "pra", "com", "por", "sobre", "e", "ou", "que", "agora", "hoje", "amanhã"],
    rude: &["porra", "merda", "caralho", "puta", "foder", "foda", "buceta", "cuzão", "viado", "piroca", "porno", "sexo", "pelad", "matar", "droga"],
    text: include_str!("text/pt-BR.tsv"),
};
