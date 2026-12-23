//! Places and time zones by name, in each of Pano's languages, to the IANA time zone database
//! (chrono-tz, compiled in). A place counts only when it has one time zone: a country or region
//! that spans several (the US, Brazil, Australia) isn't one, and goes to the AI.

use chrono_tz::Tz;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Where a time is asked for: a zone from the database, or a fixed offset from UTC ("UTC+3").
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Zone {
    Tz(Tz),
    /// Minutes east of UTC.
    Fixed(i32),
}

/// Cities, countries with one time zone and zone names, in Pano's languages, each to its zone.
/// The database's own city names ("Kathmandu", "Montevideo") are found too, without these.
const PLACES: &[(&str, &[&str])] = &[
    ("Asia/Tokyo", &["tokyo", "tokio", "tóquio", "東京", "东京", "टोक्यो", "japan", "japón", "japon", "giappone", "japão", "日本", "जापान", "jst", "japan time"]),
    ("Asia/Shanghai", &["beijing", "pekín", "pékin", "pechino", "pequim", "北京", "बीजिंग", "shanghai", "shanghái", "上海", "शंघाई", "china", "chine", "cina", "中国", "中國", "चीन", "guangzhou", "广州", "shenzhen", "深圳"]),
    ("Asia/Hong_Kong", &["hong kong", "香港", "हांगकांग"]),
    ("Asia/Taipei", &["taipei", "台北", "taiwan", "台湾", "台灣"]),
    ("Asia/Seoul", &["seoul", "seúl", "séoul", "seul", "ソウル", "首尔", "सियोल", "south korea", "korea", "corea del sur", "corée du sud", "corea del sud", "coreia do sul", "韓国", "韩国", "दक्षिण कोरिया"]),
    ("Asia/Kolkata", &["india", "inde", "índia", "インド", "印度", "भारत", "delhi", "new delhi", "nueva delhi", "dillí", "नई दिल्ली", "दिल्ली", "mumbai", "bombay", "मुंबई", "bangalore", "bengaluru", "बेंगलुरु", "kolkata", "calcutta", "कोलकाता", "chennai", "चेन्नई", "hyderabad", "हैदराबाद", "デリー", "ムンバイ", "新德里", "孟买"]),
    ("Asia/Karachi", &["pakistan", "pakistán", "paquistão", "パキスタン", "巴基斯坦", "पाकिस्तान", "karachi", "lahore", "islamabad", "कराची"]),
    ("Asia/Dhaka", &["bangladesh", "dhaka", "dacca", "ढाका", "बांग्लादेश"]),
    ("Asia/Kathmandu", &["nepal", "नेपाल", "काठमांडू"]),
    ("Asia/Dubai", &["dubai", "dubái", "doubaï", "dubaï", "ドバイ", "迪拜", "दुबई", "abu dhabi", "united arab emirates", "uae", "emiratos árabes unidos", "émirats arabes unis"]),
    ("Asia/Riyadh", &["saudi arabia", "riyadh", "riad", "arabia saudita", "arabie saoudite", "arábia saudita", "सऊदी अरब", "रियाद"]),
    ("Asia/Jerusalem", &["israel", "jerusalem", "jerusalén", "jérusalem", "gerusalemme", "jerusalém", "tel aviv", "イスラエル", "以色列", "इज़राइल"]),
    ("Asia/Bangkok", &["bangkok", "bangkok", "バンコク", "曼谷", "बैंकॉक", "thailand", "tailandia", "thaïlande", "tailandia", "tailândia", "タイ", "泰国", "थाईलैंड"]),
    ("Asia/Ho_Chi_Minh", &["vietnam", "viet nam", "ho chi minh city", "saigon", "hanoi", "hanói", "ベトナム", "越南", "वियतनाम"]),
    ("Asia/Singapore", &["singapore", "singapur", "singapour", "singapura", "シンガポール", "新加坡", "सिंगापुर"]),
    ("Asia/Jakarta", &["jakarta", "yakarta", "giacarta", "jacarta", "ジャカルタ", "雅加达", "जकार्ता"]),
    ("Asia/Manila", &["manila", "manille", "philippines", "filipinas", "filippine", "フィリピン", "菲律宾", "マニラ", "马尼拉", "फिलीपींस", "मनीला"]),
    ("Europe/London", &["london", "londres", "londra", "ロンドン", "伦敦", "倫敦", "लंदन", "united kingdom", "uk", "the uk", "england", "britain", "great britain", "reino unido", "inglaterra", "royaume-uni", "royaume uni", "angleterre", "regno unito", "inghilterra", "イギリス", "英国", "英國", "ब्रिटेन", "इंग्लैंड", "bst", "british time", "manchester", "edinburgh", "edimburgo", "édimbourg"]),
    ("Europe/Dublin", &["dublin", "dublín", "dublino", "ireland", "irlanda", "irlande", "アイルランド", "爱尔兰", "आयरलैंड"]),
    ("Europe/Lisbon", &["lisbon", "lisboa", "lisbonne", "lisbona", "portugal", "portogallo", "ポルトガル", "葡萄牙", "पुर्तगाल", "porto"]),
    ("Europe/Madrid", &["madrid", "マドリード", "马德里", "मैड्रिड", "spain", "españa", "espagne", "spagna", "espanha", "スペイン", "西班牙", "स्पेन", "barcelona", "barcelone", "バルセロナ", "巴塞罗那", "sevilla", "seville"]),
    ("Europe/Paris", &["paris", "parís", "parigi", "パリ", "巴黎", "पेरिस", "france", "francia", "frança", "フランス", "法国", "法國", "फ़्रांस", "फ्रांस", "lyon", "marseille", "marsella", "cet", "central european time", "hora central europea"]),
    ("Europe/Berlin", &["berlin", "berlín", "berlino", "berlim", "ベルリン", "柏林", "बर्लिन", "germany", "alemania", "allemagne", "germania", "alemanha", "ドイツ", "德国", "德國", "जर्मनी", "munich", "múnich", "munique", "monaco di baviera", "frankfurt", "hamburg"]),
    ("Europe/Rome", &["rome", "roma", "ローマ", "罗马", "रोम", "italy", "italia", "italie", "itália", "イタリア", "意大利", "इटली", "milan", "milán", "milano", "milão", "nápoles", "napoli", "venice", "venecia", "venise", "venezia", "florence", "florencia", "firenze"]),
    ("Europe/Amsterdam", &["amsterdam", "ámsterdam", "amsterdã", "アムステルダム", "阿姆斯特丹", "एम्स्टर्डम", "netherlands", "holland", "the netherlands", "países bajos", "pays-bas", "paesi bassi", "holanda", "オランダ", "荷兰"]),
    ("Europe/Brussels", &["brussels", "bruselas", "bruxelles", "bruxelas", "belgium", "bélgica", "belgique", "belgio", "ベルギー", "比利时"]),
    ("Europe/Zurich", &["zurich", "zúrich", "zurigo", "geneva", "ginebra", "genève", "ginevra", "genebra", "switzerland", "suiza", "suisse", "svizzera", "suíça", "スイス", "瑞士", "स्विट्ज़रलैंड"]),
    ("Europe/Vienna", &["vienna", "viena", "vienne", "austria", "autriche", "áustria", "ウィーン", "维也纳", "オーストリア", "奥地利"]),
    ("Europe/Warsaw", &["warsaw", "varsovia", "varsovie", "varsavia", "varsóvia", "poland", "polonia", "pologne", "polônia", "ポーランド", "波兰"]),
    ("Europe/Prague", &["prague", "praga", "czech republic", "czechia", "chequia", "république tchèque", "プラハ", "布拉格"]),
    ("Europe/Stockholm", &["stockholm", "estocolmo", "stoccolma", "sweden", "suecia", "suède", "svezia", "suécia", "スウェーデン", "瑞典"]),
    ("Europe/Oslo", &["oslo", "norway", "noruega", "norvège", "norvegia", "ノルウェー", "挪威"]),
    ("Europe/Copenhagen", &["copenhagen", "copenhague", "copenaghen", "copenhaga", "denmark", "dinamarca", "danemark", "danimarca", "デンマーク", "丹麦"]),
    ("Europe/Helsinki", &["helsinki", "finland", "finlandia", "finlande", "finlândia", "フィンランド", "芬兰"]),
    ("Europe/Athens", &["athens", "atenas", "athènes", "atene", "greece", "grecia", "grèce", "grécia", "ギリシャ", "希腊", "アテネ", "雅典", "ग्रीस", "एथेंस"]),
    ("Europe/Istanbul", &["istanbul", "estambul", "istamboul", "istambul", "turkey", "türkiye", "turquía", "turquie", "turchia", "turquia", "トルコ", "土耳其", "イスタンブール", "伊斯坦布尔", "तुर्की", "इस्तांबुल", "ankara"]),
    ("Europe/Moscow", &["moscow", "moscú", "moscou", "mosca", "モスクワ", "莫斯科", "मास्को", "मॉस्को", "saint petersburg", "st petersburg", "san petersburgo"]),
    ("Europe/Kyiv", &["kyiv", "kiev", "kiew", "kíev", "ukraine", "ucrania", "ucraina", "ucrânia", "ウクライナ", "乌克兰", "キーウ", "基辅"]),
    ("Africa/Cairo", &["cairo", "el cairo", "le caire", "il cairo", "egypt", "egipto", "égypte", "egitto", "egito", "エジプト", "埃及", "カイロ", "开罗", "मिस्र", "काहिरा"]),
    ("Africa/Lagos", &["lagos", "nigeria", "nigéria", "ナイジェリア", "尼日利亚", "नाइजीरिया"]),
    ("Africa/Nairobi", &["nairobi", "kenya", "kenia", "quênia", "ケニア", "肯尼亚", "केन्या"]),
    ("Africa/Johannesburg", &["johannesburg", "johannesburgo", "cape town", "ciudad del cabo", "le cap", "città del capo", "cidade do cabo", "south africa", "sudáfrica", "afrique du sud", "sudafrica", "áfrica do sul", "南アフリカ", "南非", "दक्षिण अफ्रीका"]),
    ("Africa/Casablanca", &["casablanca", "morocco", "marruecos", "maroc", "marocco", "marrocos", "モロッコ", "摩洛哥"]),
    ("America/New_York", &["new york", "new york city", "nyc", "nueva york", "nova york", "nova iorque", "ニューヨーク", "纽约", "紐約", "न्यूयॉर्क", "eastern time", "eastern", "et", "est", "edt", "hora del este", "boston", "washington dc", "washington d c", "miami", "atlanta", "philadelphia", "filadelfia", "toronto", "montreal", "montréal", "ottawa"]),
    ("America/Chicago", &["chicago", "シカゴ", "芝加哥", "शिकागो", "central time", "central", "ct", "cst", "cdt", "hora central", "dallas", "houston", "austin", "new orleans", "nueva orleans", "minneapolis", "winnipeg", "mexico city", "ciudad de méxico", "ciudad de mexico", "cdmx", "mexico df", "méxico df", "cidade do méxico", "メキシコシティ", "墨西哥城"]),
    ("America/Denver", &["denver", "mountain time", "mountain", "mt", "mst", "mdt", "salt lake city", "calgary", "edmonton", "boulder", "albuquerque"]),
    ("America/Phoenix", &["phoenix", "arizona"]),
    ("America/Los_Angeles", &["los angeles", "los ángeles", "la", "l a", "ロサンゼルス", "洛杉矶", "洛杉磯", "लॉस एंजेलिस", "pacific time", "pacific", "pt", "pst", "pdt", "hora del pacífico", "san francisco", "san francisco", "サンフランシスコ", "旧金山", "seattle", "シアトル", "西雅图", "vancouver", "las vegas", "san diego", "portland oregon", "silicon valley", "california", "californie", "califórnia", "カリフォルニア", "加州"]),
    ("America/Anchorage", &["anchorage", "alaska"]),
    ("Pacific/Honolulu", &["honolulu", "hawaii", "hawái", "hawaï", "havaí", "ハワイ", "夏威夷", "हवाई"]),
    ("America/Halifax", &["halifax", "nova scotia", "atlantic time"]),
    ("America/St_Johns", &["newfoundland", "st john's", "saint john's"]),
    ("America/Sao_Paulo", &["são paulo", "sao paulo", "san pablo", "サンパウロ", "圣保罗", "साओ पाउलो", "rio de janeiro", "rio", "río de janeiro", "リオデジャネイロ", "里约热内卢", "brasília", "brasilia", "belo horizonte"]),
    ("America/Argentina/Buenos_Aires", &["buenos aires", "ブエノスアイレス", "布宜诺斯艾利斯", "argentina", "argentine", "アルゼンチン", "阿根廷", "अर्जेंटीना"]),
    ("America/Santiago", &["santiago de chile", "chile", "chili", "cile", "チリ", "智利"]),
    ("America/Bogota", &["bogotá", "bogota", "colombia", "colombie", "colômbia", "コロンビア", "哥伦比亚", "medellín", "medellin"]),
    ("America/Lima", &["lima", "peru", "perú", "pérou", "perù", "ペルー", "秘鲁"]),
    ("America/Caracas", &["caracas", "venezuela", "venezuela"]),
    ("America/Havana", &["havana", "la habana", "la havane", "l'avana", "cuba"]),
    ("America/Puerto_Rico", &["puerto rico", "san juan puerto rico"]),
    ("America/Panama", &["panama", "panamá", "panama city"]),
    ("America/Guatemala", &["guatemala"]),
    ("America/Costa_Rica", &["costa rica", "san josé de costa rica"]),
    ("Australia/Sydney", &["sydney", "sídney", "シドニー", "悉尼", "सिडनी", "melbourne", "melbourne", "メルボルン", "墨尔本", "canberra", "aest"]),
    ("Australia/Brisbane", &["brisbane"]),
    ("Australia/Perth", &["perth"]),
    ("Australia/Adelaide", &["adelaide"]),
    ("Pacific/Auckland", &["auckland", "wellington", "new zealand", "nueva zelanda", "nouvelle-zélande", "nuova zelanda", "nova zelândia", "ニュージーランド", "新西兰", "न्यूज़ीलैंड"]),
    ("Asia/Kuala_Lumpur", &["kuala lumpur", "malaysia", "malasia", "malaisie", "クアラルンプール", "吉隆坡", "马来西亚"]),
    ("Asia/Tehran", &["tehran", "teherán", "téhéran", "teheran", "teerã", "iran", "irán", "テヘラン", "德黑兰", "ईरान"]),
    ("Asia/Baghdad", &["baghdad", "bagdad", "iraq", "irak", "イラク", "伊拉克"]),
    ("Asia/Kabul", &["kabul", "afghanistan", "afganistán"]),
    ("Asia/Colombo", &["sri lanka", "colombo", "श्रीलंका"]),
    ("Atlantic/Reykjavik", &["reykjavik", "reikiavik", "iceland", "islandia", "islande", "islanda", "islândia", "アイスランド", "冰岛"]),
    ("Etc/UTC", &["utc", "gmt", "coordinated universal time", "greenwich mean time", "greenwich", "zulu", "zulu time", "tiempo universal", "temps universel", "協定世界時", "世界标准时间", "格林尼治"]),
];

/// The table above, and the database's own city names, by lower-case name.
fn index() -> &'static HashMap<String, Tz> {
    static I: OnceLock<HashMap<String, Tz>> = OnceLock::new();
    I.get_or_init(|| {
        let mut m = HashMap::new();
        // The database's last part ("America/Argentina/Buenos_Aires" is "buenos aires").
        for tz in chrono_tz::TZ_VARIANTS.iter() {
            let name = tz.name();
            if !name.contains('/') || name.starts_with("Etc/") || name.starts_with("SystemV/") || name.starts_with("US/") {
                continue;
            }
            let leaf = name.rsplit('/').next().unwrap_or("").replace('_', " ").to_lowercase();
            m.entry(leaf).or_insert(*tz);
        }
        for (zone, names) in PLACES {
            let Ok(tz) = zone.parse::<Tz>() else { continue };
            for n in *names {
                m.insert(n.to_string(), tz);
            }
        }
        m
    })
}

/// A place or time zone by name ("tokyo", "Nueva York", "東京", "UTC+5:30", "pacific time").
/// Leading "the", the city's "city", and a trailing "time" or "right now" are the caller's.
pub fn find(name: &str) -> Option<Zone> {
    let n = clean(name);
    if n.is_empty() {
        return None;
    }
    if let Some(z) = fixed(&n) {
        return Some(z);
    }
    let idx = index();
    if let Some(tz) = idx.get(&n) {
        return Some(Zone::Tz(*tz));
    }
    // "la india", "le japon", "l'inde", "o japão": a place said with its article.
    for a in ["el ", "la ", "los ", "las ", "le ", "les ", "l'", "il ", "lo ", "gli ", "i ", "o ", "a ", "os ", "as "] {
        if let Some(tz) = n.strip_prefix(a).and_then(|r| idx.get(r)) {
            return Some(Zone::Tz(*tz));
        }
    }
    // "tokyo japan", "paris france": the city and its country, the same zone.
    let words: Vec<&str> = n.split(' ').collect();
    for cut in 1..words.len() {
        let (a, b) = (words[..cut].join(" "), words[cut..].join(" "));
        if let (Some(x), Some(y)) = (idx.get(&a), idx.get(&b)) {
            if x == y {
                return Some(Zone::Tz(*x));
            }
        }
    }
    // An IANA name said or typed as it is ("America/Chicago").
    name.trim().parse::<Tz>().ok().map(Zone::Tz)
}

fn clean(name: &str) -> String {
    let n = name.trim().to_lowercase().replace(['.', ',', '’'], " ").replace("'s", "");
    let words: Vec<&str> = n.split_whitespace().collect();
    let mut words: Vec<&str> = words.into_iter().filter(|w| !w.is_empty()).collect();
    // "the uk": the database's names are without it.
    if words.first() == Some(&"the") && words.len() > 1 && !["netherlands", "uk"].contains(&words[1]) {
        words.remove(0);
    }
    words.join(" ")
}

/// "utc+3", "gmt -5", "utc plus 5:30", "utc menos 3": a fixed offset.
fn fixed(n: &str) -> Option<Zone> {
    let n = n.replace(' ', "");
    let rest = n.strip_prefix("utc").or_else(|| n.strip_prefix("gmt"))?;
    if rest.is_empty() {
        return None;
    }
    let (sign, num) = if let Some(r) = rest.strip_prefix('+').or_else(|| rest.strip_prefix("plus")).or_else(|| rest.strip_prefix("más")).or_else(|| rest.strip_prefix("mas")).or_else(|| rest.strip_prefix("plus")) {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('-').or_else(|| rest.strip_prefix('\u{2212}')).or_else(|| rest.strip_prefix("minus")).or_else(|| rest.strip_prefix("menos")).or_else(|| rest.strip_prefix("moins")).or_else(|| rest.strip_prefix("meno")) {
        (-1, r)
    } else {
        return None;
    };
    let (h, m) = match num.split_once(':') {
        Some((h, m)) => (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?),
        None => (num.parse::<i32>().ok()?, 0),
    };
    if h > 14 || !(0..60).contains(&m) || (h == 14 && m > 0) {
        return None;
    }
    Some(Zone::Fixed(sign * (h * 60 + m)))
}

/// This computer's time zone's IANA name ("America/Chicago"), when the system says.
pub fn here_name() -> Option<String> {
    iana_time_zone::get_timezone().ok().filter(|n| !n.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_by_name_in_every_language() {
        let tokyo = Some(Zone::Tz(chrono_tz::Asia::Tokyo));
        for n in ["Tokyo", "tokio", "東京", "东京", "टोक्यो", "Japan"] {
            assert_eq!(find(n), tokyo, "{n}");
        }
        assert_eq!(find("Nueva York"), Some(Zone::Tz(chrono_tz::America::New_York)));
        assert_eq!(find("the UK"), Some(Zone::Tz(chrono_tz::Europe::London)));
        assert_eq!(find("Kathmandu"), Some(Zone::Tz(chrono_tz::Asia::Kathmandu)));
        assert_eq!(find("Buenos Aires"), Some(Zone::Tz(chrono_tz::America::Argentina::Buenos_Aires)));
        assert_eq!(find("paris france"), Some(Zone::Tz(chrono_tz::Europe::Paris)));
        assert_eq!(find("UTC+5:30"), Some(Zone::Fixed(330)));
        assert_eq!(find("gmt minus 3"), Some(Zone::Fixed(-180)));
        // Places with more than one zone aren't one place.
        for n in ["the US", "america", "brazil", "australia", "canada", "russia", "mexico", "the moon", "my house"] {
            assert_eq!(find(n), None, "{n}");
        }
        assert_eq!(find("UTC+15"), None);
    }
}
