//! Units for conversions: length, mass, volume, temperature, speed and data sizes, by the names
//! people use in each of Pano's languages, and each unit's name in each language for the answer.
//! Currencies aren't here: their rates change, so they're the AI's.
//!
//! Cups, spoons, pints, quarts, fluid ounces and gallons are the US ones; "imperial" ones are
//! named so. Data sizes are decimal (a kilobyte is 1,000 bytes), as the SI prefixes are.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dim {
    Length,
    Mass,
    Volume,
    Temperature,
    Speed,
    Data,
}

#[derive(Debug)]
pub struct Unit {
    pub id: &'static str,
    pub dim: Dim,
    /// How many of the dimension's base unit one is (metre, kilogram, litre, metre per second,
    /// byte). Temperatures use [`to_kelvin`] and [`from_kelvin`] instead.
    pub factor: f64,
    /// Names people use for it, lower case, in any language.
    pub aliases: &'static [&'static str],
    /// Its name with a number, per language code: (one, more). `{n}` is the number.
    pub names: &'static [(&'static str, &'static str, &'static str)],
}

macro_rules! u {
    ($id:expr, $dim:ident, $f:expr, [$($a:expr),* $(,)?], [$(($l:expr, $one:expr, $many:expr)),* $(,)?]) => {
        Unit { id: $id, dim: Dim::$dim, factor: $f, aliases: &[$($a),*], names: &[$(($l, $one, $many)),*] }
    };
}

pub static UNITS: &[Unit] = &[
    // Length (metres).
    u!("mm", Length, 0.001, ["mm", "millimeter", "millimeters", "millimetre", "millimetres", "milímetro", "milímetros", "millimètre", "millimètres", "millimetro", "millimetri", "मिलीमीटर", "ミリメートル", "ミリ", "毫米"],
        [("en", "{n} millimeter", "{n} millimeters"), ("es", "{n} milímetro", "{n} milímetros"), ("fr", "{n} millimètre", "{n} millimètres"), ("it", "{n} millimetro", "{n} millimetri"), ("pt-BR", "{n} milímetro", "{n} milímetros"), ("hi", "{n} मिलीमीटर", "{n} मिलीमीटर"), ("ja", "{n}ミリメートル", "{n}ミリメートル"), ("zh", "{n}毫米", "{n}毫米")]),
    u!("cm", Length, 0.01, ["cm", "centimeter", "centimeters", "centimetre", "centimetres", "centímetro", "centímetros", "centimètre", "centimètres", "centimetro", "centimetri", "सेंटीमीटर", "सेमी", "センチメートル", "センチ", "厘米", "公分"],
        [("en", "{n} centimeter", "{n} centimeters"), ("es", "{n} centímetro", "{n} centímetros"), ("fr", "{n} centimètre", "{n} centimètres"), ("it", "{n} centimetro", "{n} centimetri"), ("pt-BR", "{n} centímetro", "{n} centímetros"), ("hi", "{n} सेंटीमीटर", "{n} सेंटीमीटर"), ("ja", "{n}センチメートル", "{n}センチメートル"), ("zh", "{n}厘米", "{n}厘米")]),
    u!("m", Length, 1.0, ["m", "meter", "meters", "metre", "metres", "metro", "metros", "mètre", "mètres", "metri", "मीटर", "メートル", "米", "公尺"],
        [("en", "{n} meter", "{n} meters"), ("es", "{n} metro", "{n} metros"), ("fr", "{n} mètre", "{n} mètres"), ("it", "{n} metro", "{n} metri"), ("pt-BR", "{n} metro", "{n} metros"), ("hi", "{n} मीटर", "{n} मीटर"), ("ja", "{n}メートル", "{n}メートル"), ("zh", "{n}米", "{n}米")]),
    u!("km", Length, 1000.0, ["km", "kms", "kilometer", "kilometers", "kilometre", "kilometres", "kilómetro", "kilómetros", "kilomètre", "kilomètres", "chilometro", "chilometri", "quilômetro", "quilômetros", "quilometro", "quilometros", "किलोमीटर", "किमी", "キロメートル", "キロ", "公里", "千米"],
        [("en", "{n} kilometer", "{n} kilometers"), ("es", "{n} kilómetro", "{n} kilómetros"), ("fr", "{n} kilomètre", "{n} kilomètres"), ("it", "{n} chilometro", "{n} chilometri"), ("pt-BR", "{n} quilômetro", "{n} quilômetros"), ("hi", "{n} किलोमीटर", "{n} किलोमीटर"), ("ja", "{n}キロメートル", "{n}キロメートル"), ("zh", "{n}公里", "{n}公里")]),
    u!("in", Length, 0.0254, ["inch", "inches", "pulgada", "pulgadas", "pouce", "pouces", "pollice", "pollici", "polegada", "polegadas", "इंच", "インチ", "英寸"],
        [("en", "{n} inch", "{n} inches"), ("es", "{n} pulgada", "{n} pulgadas"), ("fr", "{n} pouce", "{n} pouces"), ("it", "{n} pollice", "{n} pollici"), ("pt-BR", "{n} polegada", "{n} polegadas"), ("hi", "{n} इंच", "{n} इंच"), ("ja", "{n}インチ", "{n}インチ"), ("zh", "{n}英寸", "{n}英寸")]),
    u!("ft", Length, 0.3048, ["ft", "foot", "feet", "pie", "pies", "pied", "pieds", "piede", "piedi", "pé", "pés", "फ़ुट", "फुट", "फीट", "フィート", "英尺"],
        [("en", "{n} foot", "{n} feet"), ("es", "{n} pie", "{n} pies"), ("fr", "{n} pied", "{n} pieds"), ("it", "{n} piede", "{n} piedi"), ("pt-BR", "{n} pé", "{n} pés"), ("hi", "{n} फ़ुट", "{n} फ़ुट"), ("ja", "{n}フィート", "{n}フィート"), ("zh", "{n}英尺", "{n}英尺")]),
    u!("yd", Length, 0.9144, ["yd", "yds", "yard", "yards", "yarda", "yardas", "iarda", "iarde", "jarda", "jardas", "गज", "गज़", "ヤード", "码"],
        [("en", "{n} yard", "{n} yards"), ("es", "{n} yarda", "{n} yardas"), ("fr", "{n} yard", "{n} yards"), ("it", "{n} iarda", "{n} iarde"), ("pt-BR", "{n} jarda", "{n} jardas"), ("hi", "{n} गज", "{n} गज"), ("ja", "{n}ヤード", "{n}ヤード"), ("zh", "{n}码", "{n}码")]),
    u!("mi", Length, 1609.344, ["mi", "mile", "miles", "milla", "millas", "miglio", "miglia", "milha", "milhas", "मील", "マイル", "英里"],
        [("en", "{n} mile", "{n} miles"), ("es", "{n} milla", "{n} millas"), ("fr", "{n} mile", "{n} miles"), ("it", "{n} miglio", "{n} miglia"), ("pt-BR", "{n} milha", "{n} milhas"), ("hi", "{n} मील", "{n} मील"), ("ja", "{n}マイル", "{n}マイル"), ("zh", "{n}英里", "{n}英里")]),
    // Mass (kilograms).
    u!("mg", Mass, 1e-6, ["mg", "milligram", "milligrams", "milligramme", "milligrammes", "miligramo", "miligramos", "milligrammo", "milligrammi", "miligrama", "miligramas", "मिलीग्राम", "ミリグラム", "毫克"],
        [("en", "{n} milligram", "{n} milligrams"), ("es", "{n} miligramo", "{n} miligramos"), ("fr", "{n} milligramme", "{n} milligrammes"), ("it", "{n} milligrammo", "{n} milligrammi"), ("pt-BR", "{n} miligrama", "{n} miligramas"), ("hi", "{n} मिलीग्राम", "{n} मिलीग्राम"), ("ja", "{n}ミリグラム", "{n}ミリグラム"), ("zh", "{n}毫克", "{n}毫克")]),
    u!("g", Mass, 0.001, ["g", "gram", "grams", "gramme", "grammes", "gramo", "gramos", "grammo", "grammi", "grama", "gramas", "ग्राम", "グラム", "克"],
        [("en", "{n} gram", "{n} grams"), ("es", "{n} gramo", "{n} gramos"), ("fr", "{n} gramme", "{n} grammes"), ("it", "{n} grammo", "{n} grammi"), ("pt-BR", "{n} grama", "{n} gramas"), ("hi", "{n} ग्राम", "{n} ग्राम"), ("ja", "{n}グラム", "{n}グラム"), ("zh", "{n}克", "{n}克")]),
    u!("kg", Mass, 1.0, ["kg", "kgs", "kilo", "kilos", "kilogram", "kilograms", "kilogramme", "kilogrammes", "kilogramo", "kilogramos", "chilo", "chili", "chilogrammo", "chilogrammi", "quilo", "quilos", "quilograma", "quilogramas", "किलो", "किलोग्राम", "キロ", "キログラム", "公斤", "千克"],
        [("en", "{n} kilogram", "{n} kilograms"), ("es", "{n} kilogramo", "{n} kilogramos"), ("fr", "{n} kilogramme", "{n} kilogrammes"), ("it", "{n} chilogrammo", "{n} chilogrammi"), ("pt-BR", "{n} quilograma", "{n} quilogramas"), ("hi", "{n} किलोग्राम", "{n} किलोग्राम"), ("ja", "{n}キログラム", "{n}キログラム"), ("zh", "{n}公斤", "{n}公斤")]),
    u!("t", Mass, 1000.0, ["tonne", "tonnes", "metric ton", "metric tons", "tonelada", "toneladas", "tonnellata", "tonnellate", "टन", "トン", "吨"],
        [("en", "{n} metric ton", "{n} metric tons"), ("es", "{n} tonelada", "{n} toneladas"), ("fr", "{n} tonne", "{n} tonnes"), ("it", "{n} tonnellata", "{n} tonnellate"), ("pt-BR", "{n} tonelada", "{n} toneladas"), ("hi", "{n} टन", "{n} टन"), ("ja", "{n}トン", "{n}トン"), ("zh", "{n}吨", "{n}吨")]),
    u!("oz", Mass, 0.028349523125, ["oz", "ounce", "ounces", "onza", "onzas", "once", "onces", "oncia", "onça", "onças", "औंस", "オンス", "盎司"],
        [("en", "{n} ounce", "{n} ounces"), ("es", "{n} onza", "{n} onzas"), ("fr", "{n} once", "{n} onces"), ("it", "{n} oncia", "{n} once"), ("pt-BR", "{n} onça", "{n} onças"), ("hi", "{n} औंस", "{n} औंस"), ("ja", "{n}オンス", "{n}オンス"), ("zh", "{n}盎司", "{n}盎司")]),
    u!("lb", Mass, 0.45359237, ["lb", "lbs", "pound", "pounds", "libra", "libras", "livre", "livres", "libbra", "libbre", "पाउंड", "पौंड", "ポンド", "磅"],
        [("en", "{n} pound", "{n} pounds"), ("es", "{n} libra", "{n} libras"), ("fr", "{n} livre", "{n} livres"), ("it", "{n} libbra", "{n} libbre"), ("pt-BR", "{n} libra", "{n} libras"), ("hi", "{n} पाउंड", "{n} पाउंड"), ("ja", "{n}ポンド", "{n}ポンド"), ("zh", "{n}磅", "{n}磅")]),
    u!("st", Mass, 6.35029318, ["stone", "stones"],
        [("en", "{n} stone", "{n} stone")]),
    // Volume (litres). The kitchen's US units are English only: elsewhere they differ.
    u!("ml", Volume, 0.001, ["ml", "milliliter", "milliliters", "millilitre", "millilitres", "mililitro", "mililitros", "millilitro", "millilitri", "मिलीलीटर", "ミリリットル", "ミリ", "毫升"],
        [("en", "{n} milliliter", "{n} milliliters"), ("es", "{n} mililitro", "{n} mililitros"), ("fr", "{n} millilitre", "{n} millilitres"), ("it", "{n} millilitro", "{n} millilitri"), ("pt-BR", "{n} mililitro", "{n} mililitros"), ("hi", "{n} मिलीलीटर", "{n} मिलीलीटर"), ("ja", "{n}ミリリットル", "{n}ミリリットル"), ("zh", "{n}毫升", "{n}毫升")]),
    u!("l", Volume, 1.0, ["l", "liter", "liters", "litre", "litres", "litro", "litros", "litri", "लीटर", "リットル", "升", "公升"],
        [("en", "{n} liter", "{n} liters"), ("es", "{n} litro", "{n} litros"), ("fr", "{n} litre", "{n} litres"), ("it", "{n} litro", "{n} litri"), ("pt-BR", "{n} litro", "{n} litros"), ("hi", "{n} लीटर", "{n} लीटर"), ("ja", "{n}リットル", "{n}リットル"), ("zh", "{n}升", "{n}升")]),
    u!("tsp", Volume, 0.00492892159375, ["tsp", "teaspoon", "teaspoons"], [("en", "{n} teaspoon", "{n} teaspoons")]),
    u!("tbsp", Volume, 0.01478676478125, ["tbsp", "tablespoon", "tablespoons"], [("en", "{n} tablespoon", "{n} tablespoons")]),
    u!("floz", Volume, 0.0295735295625, ["fl oz", "fluid ounce", "fluid ounces"], [("en", "{n} fluid ounce", "{n} fluid ounces")]),
    u!("cup", Volume, 0.2365882365, ["cup", "cups"], [("en", "{n} cup", "{n} cups")]),
    u!("pt", Volume, 0.473176473, ["pint", "pints"], [("en", "{n} pint", "{n} pints")]),
    u!("qt", Volume, 0.946352946, ["quart", "quarts"], [("en", "{n} quart", "{n} quarts")]),
    u!("gal", Volume, 3.785411784, ["gal", "gallon", "gallons", "us gallon", "us gallons", "galón", "galones", "gallone", "galloni", "galão", "galões", "गैलन", "ガロン", "加仑"],
        [("en", "{n} gallon", "{n} gallons"), ("es", "{n} galón", "{n} galones"), ("fr", "{n} gallon", "{n} gallons"), ("it", "{n} gallone", "{n} galloni"), ("pt-BR", "{n} galão", "{n} galões"), ("hi", "{n} गैलन", "{n} गैलन"), ("ja", "{n}ガロン", "{n}ガロン"), ("zh", "{n}加仑", "{n}加仑")]),
    u!("impgal", Volume, 4.54609, ["imperial gallon", "imperial gallons", "uk gallon", "uk gallons"], [("en", "{n} imperial gallon", "{n} imperial gallons")]),
    u!("imppt", Volume, 0.56826125, ["imperial pint", "imperial pints", "uk pint", "uk pints"], [("en", "{n} imperial pint", "{n} imperial pints")]),
    // Temperature.
    u!("C", Temperature, 0.0, ["c", "°c", "celsius", "centigrade", "degree celsius", "degrees celsius", "degrees centigrade", "grado celsius", "grados celsius", "grados centígrados", "centígrados", "degré celsius", "degrés celsius", "grado centigrado", "gradi celsius", "gradi centigradi", "grau celsius", "graus celsius", "सेल्सियस", "डिग्री सेल्सियस", "摂氏", "セ氏", "摄氏度", "摄氏"],
        [("en", "{n} degree Celsius", "{n} degrees Celsius"), ("es", "{n} grado Celsius", "{n} grados Celsius"), ("fr", "{n} degré Celsius", "{n} degrés Celsius"), ("it", "{n} grado Celsius", "{n} gradi Celsius"), ("pt-BR", "{n} grau Celsius", "{n} graus Celsius"), ("hi", "{n} डिग्री सेल्सियस", "{n} डिग्री सेल्सियस"), ("ja", "摂氏{n}度", "摂氏{n}度"), ("zh", "{n}摄氏度", "{n}摄氏度")]),
    u!("F", Temperature, 0.0, ["f", "°f", "fahrenheit", "degree fahrenheit", "degrees fahrenheit", "grado fahrenheit", "grados fahrenheit", "degré fahrenheit", "degrés fahrenheit", "gradi fahrenheit", "grau fahrenheit", "graus fahrenheit", "फ़ारेनहाइट", "फारेनहाइट", "डिग्री फ़ारेनहाइट", "華氏", "カ氏", "华氏度", "华氏"],
        [("en", "{n} degree Fahrenheit", "{n} degrees Fahrenheit"), ("es", "{n} grado Fahrenheit", "{n} grados Fahrenheit"), ("fr", "{n} degré Fahrenheit", "{n} degrés Fahrenheit"), ("it", "{n} grado Fahrenheit", "{n} gradi Fahrenheit"), ("pt-BR", "{n} grau Fahrenheit", "{n} graus Fahrenheit"), ("hi", "{n} डिग्री फ़ारेनहाइट", "{n} डिग्री फ़ारेनहाइट"), ("ja", "華氏{n}度", "華氏{n}度"), ("zh", "{n}华氏度", "{n}华氏度")]),
    u!("K", Temperature, 0.0, ["kelvin", "kelvins", "ケルビン", "开尔文", "केल्विन"],
        [("en", "{n} kelvin", "{n} kelvins"), ("es", "{n} kelvin", "{n} kelvin"), ("fr", "{n} kelvin", "{n} kelvins"), ("it", "{n} kelvin", "{n} kelvin"), ("pt-BR", "{n} kelvin", "{n} kelvins"), ("hi", "{n} केल्विन", "{n} केल्विन"), ("ja", "{n}ケルビン", "{n}ケルビン"), ("zh", "{n}开尔文", "{n}开尔文")]),
    // Speed (metres per second).
    u!("kmh", Speed, 1000.0 / 3600.0, ["km/h", "kmh", "kph", "kilometers per hour", "kilometres per hour", "kilometer per hour", "kilómetros por hora", "kilómetro por hora", "km por hora", "kilomètres par heure", "kilomètres heure", "kilomètre heure", "km par heure", "chilometri orari", "chilometri all'ora", "chilometri l'ora", "chilometri orari", "km orari", "quilômetros por hora", "quilometros por hora", "किलोमीटर प्रति घंटा", "公里每小时", "千米每小时", "公里/小时", "キロ毎時", "時速キロ"],
        [("en", "{n} kilometer per hour", "{n} kilometers per hour"), ("es", "{n} kilómetro por hora", "{n} kilómetros por hora"), ("fr", "{n} kilomètre par heure", "{n} kilomètres par heure"), ("it", "{n} chilometro orario", "{n} chilometri orari"), ("pt-BR", "{n} quilômetro por hora", "{n} quilômetros por hora"), ("hi", "{n} किलोमीटर प्रति घंटा", "{n} किलोमीटर प्रति घंटा"), ("ja", "時速{n}キロ", "時速{n}キロ"), ("zh", "每小时{n}公里", "每小时{n}公里")]),
    u!("mph", Speed, 0.44704, ["mph", "miles per hour", "mile per hour", "millas por hora", "milla por hora", "miles par heure", "miglia orarie", "miglia all'ora", "milhas por hora", "मील प्रति घंटा", "英里每小时", "英里/小时", "時速マイル"],
        [("en", "{n} mile per hour", "{n} miles per hour"), ("es", "{n} milla por hora", "{n} millas por hora"), ("fr", "{n} mile par heure", "{n} miles par heure"), ("it", "{n} miglio orario", "{n} miglia orarie"), ("pt-BR", "{n} milha por hora", "{n} milhas por hora"), ("hi", "{n} मील प्रति घंटा", "{n} मील प्रति घंटा"), ("ja", "時速{n}マイル", "時速{n}マイル"), ("zh", "每小时{n}英里", "每小时{n}英里")]),
    u!("ms", Speed, 1.0, ["m/s", "meters per second", "metres per second", "meter per second", "metros por segundo", "metro por segundo", "mètres par seconde", "mètre par seconde", "metri al secondo", "metro al secondo", "मीटर प्रति सेकंड", "米每秒", "米/秒", "秒速メートル"],
        [("en", "{n} meter per second", "{n} meters per second"), ("es", "{n} metro por segundo", "{n} metros por segundo"), ("fr", "{n} mètre par seconde", "{n} mètres par seconde"), ("it", "{n} metro al secondo", "{n} metri al secondo"), ("pt-BR", "{n} metro por segundo", "{n} metros por segundo"), ("hi", "{n} मीटर प्रति सेकंड", "{n} मीटर प्रति सेकंड"), ("ja", "秒速{n}メートル", "秒速{n}メートル"), ("zh", "每秒{n}米", "每秒{n}米")]),
    u!("kn", Speed, 1852.0 / 3600.0, ["knot", "knots", "nudo", "nudos", "nœud", "nœuds", "noeud", "noeuds", "nodo", "nodi", "nó", "nós", "नॉट", "ノット", "节"],
        [("en", "{n} knot", "{n} knots"), ("es", "{n} nudo", "{n} nudos"), ("fr", "{n} nœud", "{n} nœuds"), ("it", "{n} nodo", "{n} nodi"), ("pt-BR", "{n} nó", "{n} nós"), ("hi", "{n} नॉट", "{n} नॉट"), ("ja", "{n}ノット", "{n}ノット"), ("zh", "{n}节", "{n}节")]),
    // Data (bytes).
    u!("bit", Data, 0.125, ["bit", "bits", "ビット", "比特", "बिट"],
        [("en", "{n} bit", "{n} bits"), ("es", "{n} bit", "{n} bits"), ("fr", "{n} bit", "{n} bits"), ("it", "{n} bit", "{n} bit"), ("pt-BR", "{n} bit", "{n} bits"), ("hi", "{n} बिट", "{n} बिट"), ("ja", "{n}ビット", "{n}ビット"), ("zh", "{n}比特", "{n}比特")]),
    u!("B", Data, 1.0, ["byte", "bytes", "octet", "octets", "バイト", "字节", "बाइट"],
        [("en", "{n} byte", "{n} bytes"), ("es", "{n} byte", "{n} bytes"), ("fr", "{n} octet", "{n} octets"), ("it", "{n} byte", "{n} byte"), ("pt-BR", "{n} byte", "{n} bytes"), ("hi", "{n} बाइट", "{n} बाइट"), ("ja", "{n}バイト", "{n}バイト"), ("zh", "{n}字节", "{n}字节")]),
    u!("kB", Data, 1e3, ["kb", "kilobyte", "kilobytes", "kilooctet", "kilooctets", "キロバイト", "千字节", "किलोबाइट"],
        [("en", "{n} kilobyte", "{n} kilobytes"), ("es", "{n} kilobyte", "{n} kilobytes"), ("fr", "{n} kilooctet", "{n} kilooctets"), ("it", "{n} kilobyte", "{n} kilobyte"), ("pt-BR", "{n} kilobyte", "{n} kilobytes"), ("hi", "{n} किलोबाइट", "{n} किलोबाइट"), ("ja", "{n}キロバイト", "{n}キロバイト"), ("zh", "{n}KB", "{n}KB")]),
    u!("MB", Data, 1e6, ["mb", "megabyte", "megabytes", "mégaoctet", "mégaoctets", "megaoctet", "megaoctets", "メガバイト", "メガ", "兆字节", "兆", "मेगाबाइट"],
        [("en", "{n} megabyte", "{n} megabytes"), ("es", "{n} megabyte", "{n} megabytes"), ("fr", "{n} mégaoctet", "{n} mégaoctets"), ("it", "{n} megabyte", "{n} megabyte"), ("pt-BR", "{n} megabyte", "{n} megabytes"), ("hi", "{n} मेगाबाइट", "{n} मेगाबाइट"), ("ja", "{n}メガバイト", "{n}メガバイト"), ("zh", "{n}MB", "{n}MB")]),
    u!("GB", Data, 1e9, ["gb", "gig", "gigs", "gigabyte", "gigabytes", "gigaoctet", "gigaoctets", "ギガバイト", "ギガ", "吉字节", "千兆字节", "गीगाबाइट", "गिगाबाइट"],
        [("en", "{n} gigabyte", "{n} gigabytes"), ("es", "{n} gigabyte", "{n} gigabytes"), ("fr", "{n} gigaoctet", "{n} gigaoctets"), ("it", "{n} gigabyte", "{n} gigabyte"), ("pt-BR", "{n} gigabyte", "{n} gigabytes"), ("hi", "{n} गीगाबाइट", "{n} गीगाबाइट"), ("ja", "{n}ギガバイト", "{n}ギガバイト"), ("zh", "{n}GB", "{n}GB")]),
    u!("TB", Data, 1e12, ["tb", "terabyte", "terabytes", "téraoctet", "téraoctets", "teraoctet", "テラバイト", "テラ", "太字节", "टेराबाइट"],
        [("en", "{n} terabyte", "{n} terabytes"), ("es", "{n} terabyte", "{n} terabytes"), ("fr", "{n} téraoctet", "{n} téraoctets"), ("it", "{n} terabyte", "{n} terabyte"), ("pt-BR", "{n} terabyte", "{n} terabytes"), ("hi", "{n} टेराबाइट", "{n} टेराबाइट"), ("ja", "{n}テラバイト", "{n}テラバイト"), ("zh", "{n}TB", "{n}TB")]),
    u!("kbit", Data, 125.0, ["kilobit", "kilobits", "kbit", "キロビット", "千比特"],
        [("en", "{n} kilobit", "{n} kilobits"), ("es", "{n} kilobit", "{n} kilobits"), ("fr", "{n} kilobit", "{n} kilobits"), ("it", "{n} kilobit", "{n} kilobit"), ("pt-BR", "{n} kilobit", "{n} kilobits"), ("hi", "{n} किलोबिट", "{n} किलोबिट"), ("ja", "{n}キロビット", "{n}キロビット"), ("zh", "{n}千比特", "{n}千比特")]),
    u!("Mbit", Data, 125e3, ["megabit", "megabits", "mbit", "メガビット", "兆比特"],
        [("en", "{n} megabit", "{n} megabits"), ("es", "{n} megabit", "{n} megabits"), ("fr", "{n} mégabit", "{n} mégabits"), ("it", "{n} megabit", "{n} megabit"), ("pt-BR", "{n} megabit", "{n} megabits"), ("hi", "{n} मेगाबिट", "{n} मेगाबिट"), ("ja", "{n}メガビット", "{n}メガビット"), ("zh", "{n}兆比特", "{n}兆比特")]),
    u!("Gbit", Data, 125e6, ["gigabit", "gigabits", "gbit", "ギガビット", "千兆比特"],
        [("en", "{n} gigabit", "{n} gigabits"), ("es", "{n} gigabit", "{n} gigabits"), ("fr", "{n} gigabit", "{n} gigabits"), ("it", "{n} gigabit", "{n} gigabit"), ("pt-BR", "{n} gigabit", "{n} gigabits"), ("hi", "{n} गीगाबिट", "{n} गीगाबिट"), ("ja", "{n}ギガビット", "{n}ギガビット"), ("zh", "{n}千兆比特", "{n}千兆比特")]),
];

/// The units a name may mean (more than one only when a short name is shared: "キロ" is a
/// kilometre or a kilogram), said with or without "degrees" before a temperature scale.
pub fn named(name: &str) -> Vec<&'static Unit> {
    let n = name.trim().to_lowercase();
    let n = n.trim_start_matches("degrees ").trim_start_matches("degree ").trim();
    if n.is_empty() {
        return Vec::new();
    }
    UNITS.iter().filter(|u| u.aliases.contains(&n)).collect()
}

/// The pair of units `from` and `to` mean, when exactly one pair shares a dimension and they
/// differ.
pub fn pair(from: &str, to: &str) -> Option<(&'static Unit, &'static Unit)> {
    let (a, b) = (named(from), named(to));
    let mut found = None;
    for x in &a {
        for y in &b {
            if x.dim == y.dim && x.id != y.id {
                if found.is_some() {
                    return None;
                }
                found = Some((*x, *y));
            }
        }
    }
    found
}

/// `v` in `from`, in `to` (same dimension).
pub fn convert(v: f64, from: &Unit, to: &Unit) -> f64 {
    if from.dim == Dim::Temperature {
        return from_kelvin(to_kelvin(v, from.id), to.id);
    }
    v * from.factor / to.factor
}

fn to_kelvin(v: f64, id: &str) -> f64 {
    match id {
        "C" => v + 273.15,
        "F" => (v - 32.0) * 5.0 / 9.0 + 273.15,
        _ => v,
    }
}

fn from_kelvin(k: f64, id: &str) -> f64 {
    match id {
        "C" => k - 273.15,
        "F" => (k - 273.15) * 9.0 / 5.0 + 32.0,
        _ => k,
    }
}

/// The unit's name with a number in it, in this language: None when the unit has no name in it
/// (the US kitchen units outside English).
pub fn with_number(u: &Unit, code: &str, n: &str, one: bool) -> Option<String> {
    let (_, a, b) = u.names.iter().find(|(l, _, _)| *l == code)?;
    Some(if one { a } else { b }.replace("{n}", n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_unit_is_named_in_every_language_but_the_kitchens() {
        let english_only = ["st", "tsp", "tbsp", "floz", "cup", "pt", "qt", "impgal", "imppt"];
        for u in UNITS {
            let want = if english_only.contains(&u.id) { 1 } else { crate::lang::LANGUAGES.len() };
            assert_eq!(u.names.len(), want, "{}", u.id);
            for l in crate::lang::LANGUAGES.iter().take(want) {
                assert!(u.names.iter().any(|(c, _, _)| *c == l.code), "{} has no {} name", u.id, l.code);
            }
        }
    }

    #[test]
    fn conversions_are_exact() {
        let (mi, km) = pair("miles", "km").unwrap();
        assert!((convert(1.0, mi, km) - 1.609344).abs() < 1e-12);
        let (f, c) = pair("fahrenheit", "celsius").unwrap();
        assert!((convert(212.0, f, c) - 100.0).abs() < 1e-9);
        assert!((convert(-40.0, f, c) + 40.0).abs() < 1e-9);
        let (c, k) = pair("degrees celsius", "kelvin").unwrap();
        assert!((convert(0.0, c, k) - 273.15).abs() < 1e-9);
        let (gal, l) = pair("gallons", "liters").unwrap();
        assert!((convert(1.0, gal, l) - 3.785411784).abs() < 1e-12);
        let (mb, gb) = pair("megabytes", "gigabytes").unwrap();
        assert!((convert(1000.0, mb, gb) - 1.0).abs() < 1e-12);
        let (mbit, mbyte) = pair("megabits", "megabytes").unwrap();
        assert!((convert(100.0, mbit, mbyte) - 12.5).abs() < 1e-12);
        // "キロ" is kilometres beside miles and kilograms beside pounds.
        assert_eq!(pair("マイル", "キロ").unwrap().1.id, "km");
        assert_eq!(pair("ポンド", "キロ").unwrap().1.id, "kg");
        // Different dimensions, or the same unit, aren't a conversion.
        assert!(pair("miles", "kilograms").is_none());
        assert!(pair("miles", "miles").is_none());
        // "ton" alone could be a short, long or metric ton.
        assert!(named("ton").is_empty());
    }
}
