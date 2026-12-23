//! Spanish. Kokoro's Spanish voices learned Spain's pronunciation (misaki through espeak-ng's
//! "es"); Whisper hears every accent.

use super::Language;

pub static LANG: Language = Language {
    code: "es",
    whisper: "es",
    english_name: "Spanish",
    own_name: "español",
    names: &["spanish", "español", "espanol", "castellano", "espagnol", "spagnolo", "espanhol", "स्पेनिश", "स्पैनिश", "スペイン語", "西班牙语", "西班牙文"],
    locales: &["es"],
    spaced: true,
    voices: &["ef_dora", "em_alex"],
    hint: " Abre Chrome. Haz clic en la barra de búsqueda, escribe YouTube y pulsa Intro. Baja un poco. Para. Cambia a Spotify. Un poco más. Cierra esta pestaña.",
    filler: &["oye", "pano", "panoram", "por", "favor", "ya", "ahora", "vale", "venga", "bueno", "puedes", "podrías", "eh", "a", "ver"],
    phrases: &[
        ("para", "stop"), ("detente", "stop"), ("alto", "stop"), ("basta", "stop"), ("espera", "stop"), ("cancela", "stop"),
        ("cancélalo", "stop"), ("déjalo", "stop"), ("para ya", "stop"), ("no no", "stop"), ("olvídalo", "stop"), ("quieto", "stop"),
        ("apágate", "turn off"), ("apagar", "turn off"), ("apaga el programa", "turn off"), ("deja de escuchar", "turn off"), ("desactívate", "turn off"),
        ("duérmete", "go to sleep"), ("vete a dormir", "go to sleep"), ("a dormir", "go to sleep"), ("duerme", "go to sleep"),
        ("cállate", "turn off voice"), ("silencio", "turn off voice"), ("deja de hablar", "turn off voice"), ("no hables", "turn off voice"), ("sin voz", "turn off voice"),
        ("háblame", "turn on voice"), ("habla en voz alta", "turn on voice"), ("activa la voz", "turn on voice"), ("con voz", "turn on voice"),
        ("borra eso", "clear"), ("borra el mensaje", "clear"), ("quita eso", "clear"), ("quita el mensaje", "clear"), ("oculta el mensaje", "clear"), ("limpia", "clear"),
        ("estorbas", "you're in the way"), ("me estorbas", "you're in the way"), ("quítate de en medio", "you're in the way"), ("apártate", "you're in the way"),
        ("sí", "yes"), ("si", "yes"), ("sí adelante", "yes"), ("adelante", "go ahead"), ("claro", "yes"), ("vale sí", "yes"), ("hazlo", "yes"),
        ("de acuerdo", "yes"), ("por supuesto", "yes"), ("confirmo", "yes"), ("sí hazlo", "yes"), ("dale", "yes"),
        ("no", "no"), ("no gracias", "no"),
    ],
    no_words: &["no", "nunca", "espera", "cancela", "tampoco", "pero"],
    switch_words: &["habla", "háblame", "hablar", "cambia", "idioma", "lengua", "responde", "contesta", "usa"],
    moves: &[
        ("muévete", "move"), ("mueve", "move"), ("muevete", "move"), ("ve", "move"), ("ponte", "move"), ("vuelve", "back"),
        ("a", ""), ("al", ""), ("la", ""), ("el", ""), ("de", ""), ("del", ""), ("hacia", ""), ("lado", ""), ("esquina", ""), ("pantalla", ""), ("te", ""),
        ("izquierda", "left"), ("derecha", "right"), ("arriba", "top"), ("abajo", "bottom"), ("centro", "middle"), ("medio", "middle"),
        ("un poco", "a little"), ("poquito", "a little"), ("un poquito", "a little"), ("tu sitio", "back"), ("su sitio", "back"),
    ],
    verbs: &["abre", "cierra", "haz", "pulsa", "escribe", "busca", "baja", "sube", "pon", "reproduce", "pausa", "copia", "pega", "guarda", "envía", "manda", "ve", "minimiza", "maximiza", "selecciona", "recarga", "silencia", "deshaz"],
    offer_yes: &["si", "see", "sea", "si si", "see see", "claro", "vale", "dale"],
    verbs_last: false,
    topic_stops: &["de", "del", "en", "a", "al", "para", "con", "por", "sobre", "y", "e", "o", "que", "ahora", "hoy", "mañana", "luego", "porfa"],
    rude: &["puta", "puto", "mierda", "joder", "coño", "cabrón", "pendej", "verga", "polla", "follar", "culo", "maric", "gilipoll", "porno", "sexo", "desnud", "matar", "droga"],
    text: include_str!("text/es.tsv"),
};
