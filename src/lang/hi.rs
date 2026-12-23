//! Hindi, written in Devanagari. People mix in English words, which Whisper writes in Latin
//! letters; those are spoken by the English pronunciation (voices.rs).

use super::Language;

pub static LANG: Language = Language {
    code: "hi",
    whisper: "hi",
    english_name: "Hindi",
    own_name: "हिंदी",
    names: &["hindi", "हिंदी", "हिन्दी", "ヒンディー語", "印地语", "印地文"],
    locales: &["hi"],
    spaced: true,
    voices: &["hf_alpha", "hm_omega"],
    hint: " क्रोम खोलो। सर्च बार पर क्लिक करो, यूट्यूब टाइप करो और एंटर दबाओ। नीचे स्क्रॉल करो। रुको। स्पॉटिफ़ाई पर जाओ। थोड़ा और। यह टैब बंद करो।",
    filler: &["अरे", "पानो", "pano", "प्लीज़", "प्लीज", "कृपया", "अब", "ज़रा", "जरा", "जी", "ना", "तो"],
    phrases: &[
        ("रुको", "stop"), ("रुक जाओ", "stop"), ("रुकिए", "stop"), ("बस", "stop"), ("बस करो", "stop"), ("ठहरो", "stop"), ("कैंसल करो", "stop"),
        ("रहने दो", "stop"), ("नहीं नहीं", "stop"), ("स्टॉप", "stop"), ("stop", "stop"),
        ("बंद हो जाओ", "turn off"), ("खुद को बंद करो", "turn off"), ("सुनना बंद करो", "turn off"),
        ("सो जाओ", "go to sleep"), ("सो जाइए", "go to sleep"),
        ("चुप रहो", "turn off voice"), ("चुप हो जाओ", "turn off voice"), ("चुप", "turn off voice"), ("बोलना बंद करो", "turn off voice"), ("मत बोलो", "turn off voice"),
        ("बोल कर बताओ", "turn on voice"), ("आवाज़ चालू करो", "turn on voice"), ("आवाज चालू करो", "turn on voice"), ("मुझसे बोलो", "turn on voice"),
        ("मैसेज हटाओ", "clear"), ("इसे हटाओ", "clear"), ("यह हटाओ", "clear"), ("साफ़ करो", "clear"), ("साफ करो", "clear"),
        ("तुम बीच में हो", "you're in the way"), ("हटो", "you're in the way"), ("रास्ते से हटो", "you're in the way"),
        ("हाँ", "yes"), ("हां", "yes"), ("हाँ करो", "yes"), ("कर दो", "yes"), ("ठीक है", "yes"), ("बिल्कुल", "yes"), ("जी हाँ", "yes"),
        ("हाँ कर दो", "yes"), ("आगे बढ़ो", "go ahead"), ("ओके", "yes"),
        ("नहीं", "no"), ("नहीं चाहिए", "no"), ("मत करो", "no"),
    ],
    no_words: &["नहीं", "नही", "मत", "रुको", "कैंसल", "लेकिन"],
    switch_words: &["बोलो", "बोलिए", "बात", "भाषा"],
    moves: &[
        ("जाओ", "move"), ("खिसको", "move"), ("हटो", "move"), ("वापस", "back"), ("जाओ।", "move"),
        ("में", ""), ("पर", ""), ("की", ""), ("तरफ़", ""), ("तरफ", ""), ("ओर", ""), ("कोने", ""), ("स्क्रीन", ""),
        ("बाएँ", "left"), ("बाएं", "left"), ("बाईं", "left"), ("दाएँ", "right"), ("दाएं", "right"), ("दाईं", "right"), ("ऊपर", "top"), ("नीचे", "bottom"), ("बीच", "middle"),
        ("थोड़ा", "a little"), ("थोड़ा सा", "a little"), ("अपनी जगह", "back"),
    ],
    verbs: &["खोलो", "बंद", "क्लिक", "दबाओ", "लिखो", "टाइप", "ढूंढो", "सर्च", "स्क्रॉल", "चलाओ", "कॉपी", "पेस्ट", "सेव", "भेजो"],
    offer_yes: &["haan", "han", "hun", "hum", "ha", "haa", "ji haan", "theek hai", "thik hai", "bilkul"],
    verbs_last: true,
    topic_stops: &["में", "को", "से", "पर", "के", "की", "का", "और", "लिए", "बारे", "तक", "वाला", "वाली"],
    rude: &["चूतिया", "भेनचोद", "बहनचोद", "मादरचोद", "गांडू", "रंडी", "हरामी", "कमीना", "लौड़ा", "सेक्स", "पोर्न", "नंगा"],
    text: include_str!("text/hi.tsv"),
};
