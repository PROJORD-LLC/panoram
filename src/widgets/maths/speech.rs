//! A formula read aloud by its structure, in one of Pano's languages: what `calculate`'s
//! "read_aloud" gives back when someone asks to hear a formula. Fractions, powers, roots, sums,
//! products, integrals, limits, scripts, brackets, matrices, Greek letters and signs each have
//! their words. The signs sentences also use (× ÷ + − = < >) and the power words come from
//! pronounce/maths.rs, so they're said the same way in both.

use super::tree::{read, N};
use crate::pronounce::maths::{power_words, sign_word};

/// How one language reads each shape. `{a}` and `{b}` are the parts, `{n}` a root's index,
/// `{op}` the operator's name, `{lo}` and `{hi}` its limits.
struct Say {
    frac: &'static str,
    /// A fraction with more than one term above or below.
    frac_long: &'static str,
    /// For languages pronounce/maths.rs has no power words for.
    power: &'static str,
    squared: &'static str,
    cubed: &'static str,
    sqrt: &'static str,
    cube_root: &'static str,
    nth_root: &'static str,
    sub: &'static str,
    prime: &'static str,
    bar: &'static str,
    /// A base of more than one term, before its power ("a plus b, squared").
    group: &'static str,
    from_to: &'static str,
    over: &'static str,
    plain: &'static str,
    limit: &'static str,
    abs: &'static str,
    norm: &'static str,
    floor: &'static str,
    ceil: &'static str,
    matrix: &'static str,
    row_sep: &'static str,
    cell_sep: &'static str,
    /// Sum, product, integral, union, intersection, limit.
    ops: [&'static str; 6],
    /// Relations said in another order than the sign's: `{a}` and `{b}` are its two sides.
    relations: &'static [(char, &'static str)],
    /// Words for the other signs, said where the sign is.
    signs: &'static [(char, &'static str)],
    named: &'static [(&'static str, &'static str)],
    /// α to ω, in order.
    greek: [&'static str; 24],
}

const GREEK: &str = "αβγδεζηθικλμνξπρστυφχψω";

const GREEK_EN: [&str; 24] = [
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa", "lambda", "mu", "nu", "xi", "pi", "rho", "sigma",
    "tau", "upsilon", "phi", "chi", "psi", "omega", "",
];

fn say_for(lang: &str) -> Say {
    match lang {
        "es" => Say {
            frac: "{a} entre {b}",
            frac_long: "la fracción {a}, entre {b},",
            power: "{a} elevado a {b}",
            squared: "{a} al cuadrado",
            cubed: "{a} al cubo",
            sqrt: "la raíz cuadrada de {a}",
            cube_root: "la raíz cúbica de {a}",
            nth_root: "la raíz de índice {n} de {a}",
            sub: "{a} sub {b}",
            prime: "{a} prima",
            bar: "{a} barra",
            group: "{a},",
            from_to: "{op} desde {lo} hasta {hi} de {a}",
            over: "{op} sobre {lo} de {a}",
            plain: "{op} de {a}",
            limit: "el límite cuando {lo} de {a}",
            abs: "el valor absoluto de {a}",
            norm: "la norma de {a}",
            floor: "la parte entera de {a}",
            ceil: "el techo de {a}",
            matrix: "la matriz con filas {rows}",
            row_sep: "; luego ",
            cell_sep: ", ",
            ops: ["la suma", "el producto", "la integral", "la unión", "la intersección", "el límite"],
            relations: &[],
            signs: &[
                ('→', "tiende a"), ('∈', "pertenece a"), ('∉', "no pertenece a"), ('⊂', "es subconjunto de"), ('⊆', "es subconjunto o igual a"),
                ('⊃', "contiene a"), ('∪', "unión"), ('∩', "intersección"), ('⇒', "implica"), ('⇔', "si y solo si"), ('∧', "y"), ('∨', "o"),
                ('¬', "no"), ('≈', "es aproximadamente"), ('≡', "es equivalente a"), ('∘', "compuesta con"), ('∖', "menos"), ('∀', "para todo"),
                ('∃', "existe"), ('∞', "infinito"), ('∂', "parcial"), ('∇', "nabla"), ('∅', "el conjunto vacío"), ('…', "etcétera"),
                ('⋯', "etcétera"), ('!', "factorial"), ('%', "por ciento"), ('|', "tal que"), ('ℝ', "los números reales"),
                ('ℕ', "los números naturales"), ('ℤ', "los enteros"), ('ℚ', "los racionales"), ('ℂ', "los complejos"), ('∓', "menos o más"),
                ('∝', "es proporcional a"), ('↦', "se asigna a"), ('°', "grados"), ('∠', "ángulo"), ('△', "triángulo"),
                ('⊥', "es perpendicular a"),
            ],
            named: &[
                ("sin", "seno"), ("cos", "coseno"), ("tan", "tangente"), ("sec", "secante"), ("csc", "cosecante"), ("cot", "cotangente"),
                ("ln", "logaritmo natural"), ("log", "logaritmo"), ("det", "determinante"), ("arcsin", "arcoseno"), ("arccos", "arcocoseno"),
                ("arctan", "arcotangente"),
            ],
            greek: [
                "alfa", "beta", "gamma", "delta", "épsilon", "dseta", "eta", "zeta", "iota", "kappa", "lambda", "mi", "ni", "xi", "pi", "ro",
                "sigma", "tau", "ípsilon", "fi", "ji", "psi", "omega", "",
            ],
        },
        "fr" => Say {
            frac: "{a} sur {b}",
            frac_long: "la fraction {a}, sur {b},",
            power: "{a} puissance {b}",
            squared: "{a} au carré",
            cubed: "{a} au cube",
            sqrt: "la racine carrée de {a}",
            cube_root: "la racine cubique de {a}",
            nth_root: "la racine {n}-ième de {a}",
            sub: "{a} indice {b}",
            prime: "{a} prime",
            bar: "{a} barre",
            group: "{a},",
            from_to: "{op} de {lo} à {hi} de {a}",
            over: "{op} sur {lo} de {a}",
            plain: "{op} de {a}",
            limit: "la limite quand {lo} de {a}",
            abs: "la valeur absolue de {a}",
            norm: "la norme de {a}",
            floor: "la partie entière de {a}",
            ceil: "la partie entière supérieure de {a}",
            matrix: "la matrice de lignes {rows}",
            row_sep: "; puis ",
            cell_sep: ", ",
            ops: ["la somme", "le produit", "l'intégrale", "l'union", "l'intersection", "la limite"],
            relations: &[],
            signs: &[
                ('→', "tend vers"), ('∈', "appartient à"), ('∉', "n'appartient pas à"), ('⊂', "est inclus dans"), ('⊆', "est inclus ou égal à"),
                ('⊃', "contient"), ('∪', "union"), ('∩', "inter"), ('⇒', "implique"), ('⇔', "si et seulement si"), ('∧', "et"), ('∨', "ou"),
                ('¬', "non"), ('≈', "est environ égal à"), ('≡', "est équivalent à"), ('∘', "rond"), ('∖', "privé de"), ('∀', "pour tout"),
                ('∃', "il existe"), ('∞', "l'infini"), ('∂', "d rond"), ('∇', "nabla"), ('∅', "l'ensemble vide"), ('…', "et cetera"),
                ('⋯', "et cetera"), ('!', "factorielle"), ('%', "pour cent"), ('|', "tel que"), ('ℝ', "l'ensemble des réels"),
                ('ℕ', "l'ensemble des entiers naturels"), ('ℤ', "l'ensemble des entiers relatifs"), ('ℚ', "l'ensemble des rationnels"),
                ('ℂ', "l'ensemble des complexes"), ('∓', "moins ou plus"), ('∝', "est proportionnel à"), ('↦', "a pour image"),
                ('°', "degrés"), ('∠', "angle"), ('△', "triangle"), ('⊥', "est perpendiculaire à"),
            ],
            named: &[
                ("sin", "sinus"), ("cos", "cosinus"), ("tan", "tangente"), ("sec", "sécante"), ("csc", "cosécante"), ("cot", "cotangente"),
                ("ln", "logarithme népérien"), ("log", "logarithme"), ("det", "déterminant"), ("arcsin", "arc sinus"), ("arccos", "arc cosinus"),
                ("arctan", "arc tangente"),
            ],
            greek: [
                "alpha", "bêta", "gamma", "delta", "epsilon", "dzêta", "êta", "thêta", "iota", "kappa", "lambda", "mu", "nu", "xi", "pi", "rhô",
                "sigma", "tau", "upsilon", "phi", "khi", "psi", "oméga", "",
            ],
        },
        "it" => Say {
            frac: "{a} fratto {b}",
            frac_long: "la frazione {a}, fratto {b},",
            power: "{a} elevato alla {b}",
            squared: "{a} al quadrato",
            cubed: "{a} al cubo",
            sqrt: "la radice quadrata di {a}",
            cube_root: "la radice cubica di {a}",
            nth_root: "la radice {n}-esima di {a}",
            sub: "{a} pedice {b}",
            prime: "{a} primo",
            bar: "{a} segnato",
            group: "{a},",
            from_to: "{op} da {lo} a {hi} di {a}",
            over: "{op} su {lo} di {a}",
            plain: "{op} di {a}",
            limit: "il limite per {lo} di {a}",
            abs: "il valore assoluto di {a}",
            norm: "la norma di {a}",
            floor: "la parte intera di {a}",
            ceil: "la parte intera superiore di {a}",
            matrix: "la matrice con righe {rows}",
            row_sep: "; poi ",
            cell_sep: ", ",
            ops: ["la somma", "il prodotto", "l'integrale", "l'unione", "l'intersezione", "il limite"],
            relations: &[],
            signs: &[
                ('→', "tende a"), ('∈', "appartiene a"), ('∉', "non appartiene a"), ('⊂', "è contenuto in"), ('⊆', "è contenuto o uguale a"),
                ('⊃', "contiene"), ('∪', "unione"), ('∩', "intersezione"), ('⇒', "implica"), ('⇔', "se e solo se"), ('∧', "e"), ('∨', "o"),
                ('¬', "non"), ('≈', "è circa uguale a"), ('≡', "è equivalente a"), ('∘', "composto"), ('∖', "meno"), ('∀', "per ogni"),
                ('∃', "esiste"), ('∞', "infinito"), ('∂', "derivata parziale"), ('∇', "nabla"), ('∅', "l'insieme vuoto"), ('…', "eccetera"),
                ('⋯', "eccetera"), ('!', "fattoriale"), ('%', "per cento"), ('|', "tale che"), ('ℝ', "i numeri reali"),
                ('ℕ', "i numeri naturali"), ('ℤ', "i numeri interi"), ('ℚ', "i numeri razionali"), ('ℂ', "i numeri complessi"),
                ('∓', "meno o più"), ('∝', "è proporzionale a"), ('↦', "va in"), ('°', "gradi"), ('∠', "angolo"), ('△', "triangolo"),
                ('⊥', "è perpendicolare a"),
            ],
            named: &[
                ("sin", "seno"), ("cos", "coseno"), ("tan", "tangente"), ("sec", "secante"), ("csc", "cosecante"), ("cot", "cotangente"),
                ("ln", "logaritmo naturale"), ("log", "logaritmo"), ("det", "determinante"), ("arcsin", "arcoseno"), ("arccos", "arcocoseno"),
                ("arctan", "arcotangente"),
            ],
            greek: [
                "alfa", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "cappa", "lambda", "mu", "nu", "csi", "pi", "rho",
                "sigma", "tau", "ipsilon", "fi", "chi", "psi", "omega", "",
            ],
        },
        "pt-BR" => Say {
            frac: "{a} sobre {b}",
            frac_long: "a fração {a}, sobre {b},",
            power: "{a} elevado a {b}",
            squared: "{a} ao quadrado",
            cubed: "{a} ao cubo",
            sqrt: "a raiz quadrada de {a}",
            cube_root: "a raiz cúbica de {a}",
            nth_root: "a raiz de índice {n} de {a}",
            sub: "{a} índice {b}",
            prime: "{a} linha",
            bar: "{a} barra",
            group: "{a},",
            from_to: "{op} de {lo} até {hi} de {a}",
            over: "{op} sobre {lo} de {a}",
            plain: "{op} de {a}",
            limit: "o limite quando {lo} de {a}",
            abs: "o valor absoluto de {a}",
            norm: "a norma de {a}",
            floor: "o piso de {a}",
            ceil: "o teto de {a}",
            matrix: "a matriz com linhas {rows}",
            row_sep: "; depois ",
            cell_sep: ", ",
            ops: ["a soma", "o produto", "a integral", "a união", "a interseção", "o limite"],
            relations: &[],
            signs: &[
                ('→', "tende a"), ('∈', "pertence a"), ('∉', "não pertence a"), ('⊂', "está contido em"), ('⊆', "está contido ou é igual a"),
                ('⊃', "contém"), ('∪', "união"), ('∩', "interseção"), ('⇒', "implica"), ('⇔', "se e somente se"), ('∧', "e"), ('∨', "ou"),
                ('¬', "não"), ('≈', "é aproximadamente"), ('≡', "é equivalente a"), ('∘', "composta com"), ('∖', "menos"), ('∀', "para todo"),
                ('∃', "existe"), ('∞', "infinito"), ('∂', "derivada parcial"), ('∇', "nabla"), ('∅', "o conjunto vazio"),
                ('…', "e assim por diante"), ('⋯', "e assim por diante"), ('!', "fatorial"), ('%', "por cento"), ('|', "tal que"),
                ('ℝ', "os números reais"), ('ℕ', "os números naturais"), ('ℤ', "os números inteiros"), ('ℚ', "os números racionais"),
                ('ℂ', "os números complexos"), ('∓', "menos ou mais"), ('∝', "é proporcional a"), ('↦', "leva em"), ('°', "graus"),
                ('∠', "ângulo"), ('△', "triângulo"), ('⊥', "é perpendicular a"),
            ],
            named: &[
                ("sin", "seno"), ("cos", "cosseno"), ("tan", "tangente"), ("sec", "secante"), ("csc", "cossecante"), ("cot", "cotangente"),
                ("ln", "logaritmo natural"), ("log", "logaritmo"), ("det", "determinante"), ("arcsin", "arco-seno"), ("arccos", "arco-cosseno"),
                ("arctan", "arco-tangente"),
            ],
            greek: [
                "alfa", "beta", "gama", "delta", "épsilon", "zeta", "eta", "teta", "iota", "capa", "lambda", "mi", "ni", "csi", "pi", "rô",
                "sigma", "tau", "ípsilon", "fi", "qui", "psi", "ômega", "",
            ],
        },
        "hi" => Say {
            frac: "{a} बटा {b}",
            frac_long: "भिन्न {a}, बटा {b},",
            power: "{a} की घात {b}",
            squared: "{a} का वर्ग",
            cubed: "{a} का घन",
            sqrt: "{a} का वर्गमूल",
            cube_root: "{a} का घनमूल",
            nth_root: "{a} का {n}वाँ मूल",
            sub: "{a} सब {b}",
            prime: "{a} प्राइम",
            bar: "{a} बार",
            group: "{a},",
            from_to: "{lo} से {hi} तक {a} का {op}",
            over: "{lo} पर {a} का {op}",
            plain: "{a} का {op}",
            limit: "{lo} होने पर {a} की सीमा",
            abs: "{a} का निरपेक्ष मान",
            norm: "{a} का नॉर्म",
            floor: "{a} का फ़्लोर",
            ceil: "{a} का सीलिंग",
            matrix: "आव्यूह, पंक्तियाँ {rows}",
            row_sep: "; फिर ",
            cell_sep: ", ",
            ops: ["योग", "गुणनफल", "समाकल", "संघ", "सर्वनिष्ठ", "सीमा"],
            relations: &[
                ('<', "{a}, {b} से कम है"), ('>', "{a}, {b} से अधिक है"), ('≤', "{a}, {b} से कम या बराबर है"),
                ('≥', "{a}, {b} से अधिक या बराबर है"), ('≠', "{a}, {b} के बराबर नहीं है"), ('∈', "{a}, {b} का सदस्य है"),
                ('∉', "{a}, {b} का सदस्य नहीं है"), ('⊂', "{a}, {b} का उपसमुच्चय है"), ('⊆', "{a}, {b} का उपसमुच्चय या बराबर है"),
                ('→', "{a}, {b} की ओर"), ('≈', "{a} लगभग {b}"), ('⇒', "यदि {a} तो {b}"), ('⇔', "{a} यदि और केवल यदि {b}"),
            ],
            signs: &[
                ('∪', "संघ"), ('∩', "सर्वनिष्ठ"), ('∧', "और"), ('∨', "या"), ('¬', "नहीं"), ('∀', "सभी"), ('∃', "कोई ऐसा"), ('∞', "अनंत"),
                ('∂', "आंशिक"), ('∇', "नाबला"), ('∅', "रिक्त समुच्चय"), ('…', "इत्यादि"), ('⋯', "इत्यादि"), ('!', "क्रमगुणित"),
                ('%', "प्रतिशत"), ('|', "ऐसा कि"), ('ℝ', "वास्तविक संख्याएँ"), ('ℕ', "प्राकृत संख्याएँ"), ('ℤ', "पूर्णांक"),
                ('ℚ', "परिमेय संख्याएँ"), ('ℂ', "सम्मिश्र संख्याएँ"), ('±', "धन या ऋण"), ('∓', "ऋण या धन"), ('°', "डिग्री"),
                ('∘', "संयुक्त"), ('∖', "घटा"), ('∠', "कोण"), ('△', "त्रिभुज"),
            ],
            named: &[("sin", "साइन"), ("cos", "कोसाइन"), ("tan", "टैन"), ("ln", "प्राकृतिक लघुगणक"), ("log", "लॉग"), ("det", "सारणिक")],
            greek: [
                "अल्फ़ा", "बीटा", "गामा", "डेल्टा", "एप्सिलॉन", "ज़ेटा", "ईटा", "थीटा", "आयोटा", "कप्पा", "लैम्डा", "म्यू", "न्यू", "ज़ाई", "पाई",
                "रो", "सिग्मा", "टाउ", "अप्सिलॉन", "फ़ाई", "काई", "साई", "ओमेगा", "",
            ],
        },
        "ja" => Say {
            frac: "{b}分の{a}",
            frac_long: "{b}、分の、{a}",
            power: "{a}の{b}乗",
            squared: "{a}の二乗",
            cubed: "{a}の三乗",
            sqrt: "ルート{a}",
            cube_root: "{a}の三乗根",
            nth_root: "{a}の{n}乗根",
            sub: "{a}サブ{b}",
            prime: "{a}プライム",
            bar: "{a}バー",
            group: "{a}、",
            from_to: "{lo}から{hi}までの、{a}の{op}",
            over: "{lo}についての、{a}の{op}",
            plain: "{a}の{op}",
            limit: "{lo}のときの、{a}の極限",
            abs: "{a}の絶対値",
            norm: "{a}のノルム",
            floor: "{a}の床関数",
            ceil: "{a}の天井関数",
            matrix: "行列、{rows}",
            row_sep: "、次の行、",
            cell_sep: "、",
            ops: ["和", "積", "積分", "和集合", "共通部分", "極限"],
            relations: &[
                ('<', "{a}小なり{b}"), ('>', "{a}大なり{b}"), ('≤', "{a}小なりイコール{b}"), ('≥', "{a}大なりイコール{b}"),
                ('≠', "{a}ノットイコール{b}"), ('∈', "{a}は{b}に属する"), ('∉', "{a}は{b}に属さない"), ('⊂', "{a}は{b}の部分集合"),
                ('⊆', "{a}は{b}の部分集合"), ('→', "{a}を{b}に近づける"), ('≈', "{a}ニアリーイコール{b}"), ('⇒', "{a}ならば{b}"),
                ('⇔', "{a}と{b}は同値"),
            ],
            signs: &[
                ('∪', "カップ"), ('∩', "キャップ"), ('∧', "かつ"), ('∨', "または"), ('¬', "ノット"), ('∀', "任意の"), ('∃', "ある"),
                ('∞', "無限大"), ('∂', "ラウンドディー"), ('∇', "ナブラ"), ('∅', "空集合"), ('…', "など"), ('⋯', "など"), ('!', "の階乗"),
                ('%', "パーセント"), ('|', "ただし"), ('ℝ', "実数全体"), ('ℕ', "自然数全体"), ('ℤ', "整数全体"), ('ℚ', "有理数全体"),
                ('ℂ', "複素数全体"), ('±', "プラスマイナス"), ('∓', "マイナスプラス"), ('°', "度"), ('∘', "合成"), ('∖', "差"),
                ('∠', "角"), ('△', "三角形"),
            ],
            named: &[("sin", "サイン"), ("cos", "コサイン"), ("tan", "タンジェント"), ("ln", "自然対数"), ("log", "ログ"), ("det", "行列式")],
            greek: [
                "アルファ", "ベータ", "ガンマ", "デルタ", "イプシロン", "ゼータ", "イータ", "シータ", "イオタ", "カッパ", "ラムダ", "ミュー",
                "ニュー", "クサイ", "パイ", "ロー", "シグマ", "タウ", "ウプシロン", "ファイ", "カイ", "プサイ", "オメガ", "",
            ],
        },
        "zh" => Say {
            frac: "{b}分之{a}",
            frac_long: "{b}，分之，{a}",
            power: "{a}的{b}次方",
            squared: "{a}的平方",
            cubed: "{a}的立方",
            sqrt: "根号{a}",
            cube_root: "{a}的立方根",
            nth_root: "{a}的{n}次方根",
            sub: "{a}下标{b}",
            prime: "{a}撇",
            bar: "{a}拔",
            group: "{a}，",
            from_to: "从{lo}到{hi}，{a}的{op}",
            over: "对{lo}，{a}的{op}",
            plain: "{a}的{op}",
            limit: "当{lo}时，{a}的极限",
            abs: "{a}的绝对值",
            norm: "{a}的范数",
            floor: "{a}的向下取整",
            ceil: "{a}的向上取整",
            matrix: "矩阵，{rows}",
            row_sep: "；下一行，",
            cell_sep: "，",
            ops: ["和", "积", "积分", "并集", "交集", "极限"],
            relations: &[
                ('<', "{a}小于{b}"), ('>', "{a}大于{b}"), ('≤', "{a}小于等于{b}"), ('≥', "{a}大于等于{b}"), ('≠', "{a}不等于{b}"),
                ('∈', "{a}属于{b}"), ('∉', "{a}不属于{b}"), ('⊂', "{a}是{b}的子集"), ('⊆', "{a}包含于{b}"), ('→', "{a}趋于{b}"),
                ('≈', "{a}约等于{b}"), ('⇒', "{a}推出{b}"), ('⇔', "{a}当且仅当{b}"),
            ],
            signs: &[
                ('∪', "并"), ('∩', "交"), ('∧', "且"), ('∨', "或"), ('¬', "非"), ('∀', "对任意"), ('∃', "存在"), ('∞', "无穷大"),
                ('∂', "偏"), ('∇', "那布拉"), ('∅', "空集"), ('…', "等等"), ('⋯', "等等"), ('!', "的阶乘"), ('%', "百分比"),
                ('|', "使得"), ('ℝ', "实数集"), ('ℕ', "自然数集"), ('ℤ', "整数集"), ('ℚ', "有理数集"), ('ℂ', "复数集"), ('±', "正负"),
                ('∓', "负正"), ('°', "度"), ('∘', "复合"), ('∖', "差"), ('∠', "角"), ('△', "三角形"),
            ],
            named: &[("sin", "正弦"), ("cos", "余弦"), ("tan", "正切"), ("ln", "自然对数"), ("log", "对数"), ("det", "行列式")],
            greek: [
                "阿尔法", "贝塔", "伽马", "德尔塔", "艾普西隆", "泽塔", "伊塔", "西塔", "约塔", "卡帕", "兰布达", "缪", "纽", "克西", "派", "柔",
                "西格玛", "陶", "宇普西隆", "斐", "希", "普西", "欧米伽", "",
            ],
        },
        _ => Say {
            frac: "{a} over {b}",
            frac_long: "the fraction {a}, over {b},",
            power: "{a} to the power of {b}",
            squared: "{a} squared",
            cubed: "{a} cubed",
            sqrt: "the square root of {a}",
            cube_root: "the cube root of {a}",
            nth_root: "the {n}th root of {a}",
            sub: "{a} sub {b}",
            prime: "{a} prime",
            bar: "{a} bar",
            group: "{a},",
            from_to: "{op} from {lo} to {hi} of {a}",
            over: "{op} over {lo} of {a}",
            plain: "{op} of {a}",
            limit: "the limit as {lo} of {a}",
            abs: "the absolute value of {a}",
            norm: "the norm of {a}",
            floor: "the floor of {a}",
            ceil: "the ceiling of {a}",
            matrix: "the matrix with rows {rows}",
            row_sep: "; then ",
            cell_sep: ", ",
            ops: ["the sum", "the product", "the integral", "the union", "the intersection", "the limit"],
            relations: &[],
            signs: &[
                ('→', "tends to"), ('∈', "is in"), ('∉', "is not in"), ('⊂', "is a subset of"), ('⊆', "is a subset of or equal to"),
                ('⊃', "contains"), ('∪', "union"), ('∩', "intersection"), ('⇒', "implies"), ('⇔', "if and only if"), ('∧', "and"), ('∨', "or"),
                ('¬', "not"), ('≈', "is approximately"), ('≡', "is equivalent to"), ('∘', "composed with"), ('∖', "minus"), ('∀', "for all"),
                ('∃', "there exists"), ('∞', "infinity"), ('∂', "partial"), ('∇', "del"), ('∅', "the empty set"), ('…', "and so on"),
                ('⋯', "and so on"), ('!', "factorial"), ('%', "percent"), ('|', "such that"), ('ℝ', "the real numbers"),
                ('ℕ', "the natural numbers"), ('ℤ', "the integers"), ('ℚ', "the rational numbers"), ('ℂ', "the complex numbers"),
                ('∓', "minus or plus"), ('∝', "is proportional to"), ('↦', "maps to"), ('°', "degrees"), ('∠', "angle"), ('△', "triangle"),
                ('⊥', "is perpendicular to"),
            ],
            named: &[
                ("sin", "sine"), ("cos", "cosine"), ("tan", "tangent"), ("sec", "secant"), ("csc", "cosecant"), ("cot", "cotangent"),
                ("ln", "natural log"), ("log", "log"), ("det", "determinant"), ("arcsin", "arc sine"), ("arccos", "arc cosine"),
                ("arctan", "arc tangent"),
            ],
            greek: GREEK_EN,
        },
    }
}

/// Signs that join two sides: the formula is read as "left, the relation, right".
const RELATIONS: &str = "=≠<>≤≥≈≡∈∉⊂⊆⊃→⇒⇔∝⊥↦∼";

/// `latex` read aloud in `lang` (a code from lang/, such as "en" or "pt-BR").
pub fn say(latex: &str, lang: &str) -> String {
    let r = Reader { s: say_for(lang), lang: lang.to_string() };
    let out = r.node(&read(latex));
    tidy(&out, lang)
}

/// Words a language joins when they meet ("a la" is "alla" in Italian).
fn contractions(lang: &str) -> &'static [(&'static str, &'static str)] {
    match lang {
        "es" => &[(" a el ", " al "), (" de el ", " del ")],
        "fr" => &[(" de le ", " du "), (" à le ", " au "), (" de les ", " des "), (" à les ", " aux ")],
        "it" => &[
            (" a la ", " alla "), (" a il ", " al "), (" a l'", " all'"), (" di la ", " della "), (" di il ", " del "), (" di l'", " dell'"),
            (" da la ", " dalla "), (" da il ", " dal "), (" su la ", " sulla "), (" su il ", " sul "),
        ],
        "pt-BR" => &[(" a a ", " à "), (" a o ", " ao "), (" de a ", " da "), (" de o ", " do ")],
        _ => &[],
    }
}

/// One space between words, none before a comma, words joined as the language joins them, and
/// nothing trailing.
fn tidy(s: &str, lang: &str) -> String {
    let mut out = format!(" {} ", s.split_whitespace().collect::<Vec<_>>().join(" ").replace(" ,", ",").replace(",,", ",").replace(" ;", ";"));
    for (from, to) in contractions(lang) {
        while out.contains(from) {
            out = out.replace(from, to);
        }
    }
    out.trim().trim_end_matches([',', ' ', '、', '，']).to_string()
}

fn fill(t: &str, parts: &[(&str, &str)]) -> String {
    let mut s = t.to_string();
    for (k, v) in parts {
        s = s.replace(k, v);
    }
    s
}

struct Reader {
    s: Say,
    lang: String,
}

impl Reader {
    fn sign(&self, c: char) -> String {
        sign_word(&self.lang, c)
            .or_else(|| self.s.signs.iter().find(|(x, _)| *x == c).map(|(_, w)| *w))
            .map(str::to_string)
            .unwrap_or_else(|| self.letter(c))
    }

    fn letter(&self, c: char) -> String {
        let lower = match c {
            'ϑ' => 'θ',
            'ϖ' => 'π',
            'ϕ' => 'φ',
            'ϵ' => 'ε',
            _ => c.to_lowercase().next().unwrap_or(c),
        };
        match GREEK.chars().position(|g| g == lower) {
            Some(i) => self.s.greek[i].to_string(),
            None => match self.s.signs.iter().find(|(x, _)| *x == c) {
                Some((_, w)) => w.to_string(),
                None => c.to_string(),
            },
        }
    }

    fn text(&self, t: &str) -> String {
        if let Some((_, w)) = self.s.named.iter().find(|(n, _)| *n == t) {
            return w.to_string();
        }
        if matches!(t, "(" | ")" | "[" | "]" | "{" | "}" | "′") {
            return String::new();
        }
        if t == "/" {
            return self.sign('÷');
        }
        if t.chars().all(|c| c.is_ascii_digit() || c == '.') || t.chars().count() > 1 && t.chars().all(char::is_alphabetic) {
            return t.to_string();
        }
        t.chars().map(|c| if c == ',' { ",".to_string() } else { self.sign(c) }).collect::<Vec<_>>().join(" ")
    }

    fn node(&self, n: &N) -> String {
        match n {
            N::Row(v) => self.row(v),
            N::Text(t) => self.text(t),
            N::Sign(c) => self.sign(*c),
            N::Frac(a, b) => {
                let t = if many_terms(a) || many_terms(b) { self.s.frac_long } else { self.s.frac };
                fill(t, &[("{a}", &self.node(a)), ("{b}", &self.node(b))])
            }
            N::Scripts(base, sub, sup) => self.scripts(base, sub.as_deref(), sup.as_deref(), &[]),
            N::Root(index, body) => {
                let a = self.node(body);
                match index.as_deref().map(|i| self.node(i)) {
                    None => match power_words(&self.lang)[1] {
                        Some(root) => format!("{root} {a}"),
                        None => fill(self.s.sqrt, &[("{a}", &a)]),
                    },
                    Some(n) if n == "3" => fill(self.s.cube_root, &[("{a}", &a)]),
                    Some(n) => fill(self.s.nth_root, &[("{n}", &n), ("{a}", &a)]),
                }
            }
            N::Big(op) => self.op_name(op),
            N::Fence(open, inner, _) => {
                let a = self.node(inner);
                let t = match open {
                    '|' => self.s.abs,
                    '‖' => self.s.norm,
                    '⌊' => self.s.floor,
                    '⌈' => self.s.ceil,
                    // A bracket round a sum or an integral ends with a pause, so what follows
                    // is heard as outside it.
                    _ if has_operator(inner) => self.s.group,
                    _ => return a,
                };
                fill(t, &[("{a}", &a)])
            }
            N::Matrix(rows, ..) => {
                let rows: Vec<String> = rows.iter().map(|r| r.iter().map(|c| self.node(c)).collect::<Vec<_>>().join(self.s.cell_sep)).collect();
                fill(self.s.matrix, &[("{rows}", &rows.join(self.s.row_sep))])
            }
            N::Space(_) => String::new(),
            N::Over(a) => fill(self.s.bar, &[("{a}", &self.node(a))]),
        }
    }

    fn negative(&self) -> String {
        match self.lang.as_str() {
            "ja" => "マイナス".into(),
            "zh" => "负".into(),
            "hi" => "ऋण".into(),
            _ => self.sign('−'),
        }
    }

    fn op_name(&self, op: &str) -> String {
        let i = match op {
            "∑" => 0,
            "∏" => 1,
            "∫" | "∬" | "∭" | "∮" => 2,
            "⋃" => 3,
            "⋂" => 4,
            "lim" => 5,
            _ => return op.to_string(),
        };
        self.s.ops[i].to_string()
    }

    /// A base with its scripts; for an operator (∑ ∫ lim), `body` is what it applies to.
    fn scripts(&self, base: &N, sub: Option<&N>, sup: Option<&N>, body: &[N]) -> String {
        if let N::Big(op) = base {
            let a = self.row(body);
            let name = self.op_name(op);
            return match (sub, sup) {
                (Some(lo), _) if op == "lim" => fill(self.s.limit, &[("{lo}", &self.node(lo)), ("{a}", &a)]),
                (Some(lo), Some(hi)) => fill(self.s.from_to, &[("{op}", &name), ("{lo}", &self.node(lo)), ("{hi}", &self.node(hi)), ("{a}", &a)]),
                (Some(lo), None) => fill(self.s.over, &[("{op}", &name), ("{lo}", &self.node(lo)), ("{a}", &a)]),
                _ => fill(self.s.plain, &[("{op}", &name), ("{a}", &a)]),
            };
        }
        let mut a = self.node(base);
        if many_terms(base) {
            a = fill(self.s.group, &[("{a}", &a)]);
        }
        if let Some(sub) = sub {
            a = fill(self.s.sub, &[("{a}", &a), ("{b}", &self.node(sub))]);
        }
        let Some(sup) = sup else { return a };
        let [power, _, squared, cubed] = power_words(&self.lang);
        let b = self.node(sup);
        if is_primes(sup) {
            return (0..count_primes(sup)).fold(a, |out, _| fill(self.s.prime, &[("{a}", &out)]));
        }
        match b.as_str() {
            "2" => squared.map(|w| format!("{a} {w}")).unwrap_or_else(|| fill(self.s.squared, &[("{a}", &a)])),
            "3" => cubed.map(|w| format!("{a} {w}")).unwrap_or_else(|| fill(self.s.cubed, &[("{a}", &a)])),
            _ => power.map(|w| format!("{a} {w} {b}")).unwrap_or_else(|| fill(self.s.power, &[("{a}", &a), ("{b}", &b)])),
        }
    }

    fn row(&self, items: &[N]) -> String {
        // The first relation splits the row into its two sides.
        if let Some(r) = items.iter().position(|n| matches!(n, N::Sign(c) if RELATIONS.contains(*c))) {
            let N::Sign(c) = items[r] else { unreachable!() };
            let (a, b) = (self.row(&items[..r]), self.row(&items[r + 1..]));
            return match self.s.relations.iter().find(|(x, _)| *x == c) {
                Some((_, t)) => fill(t, &[("{a}", &a), ("{b}", &b)]),
                None => format!("{a} {} {b}", self.sign(c)),
            };
        }
        // A comma ends what an operator before it applies to.
        if let Some(k) = items.iter().position(|n| matches!(n, N::Text(t) if t == ",")) {
            return format!("{}, {}", self.row(&items[..k]), self.row(&items[k + 1..]));
        }
        let mut out = vec![];
        let mut i = 0;
        while i < items.len() {
            match &items[i] {
                N::Scripts(base, sub, sup) if matches!(**base, N::Big(_)) => {
                    out.push(self.scripts(base, sub.as_deref(), sup.as_deref(), &items[i + 1..]));
                    break;
                }
                N::Big(op) => {
                    out.push(fill(self.s.plain, &[("{op}", &self.op_name(op)), ("{a}", &self.row(&items[i + 1..]))]));
                    break;
                }
                // f′: the mark goes on what it follows.
                N::Text(t) if t == "′" => {
                    let last = out.pop().unwrap_or_default();
                    out.push(fill(self.s.prime, &[("{a}", &last)]));
                }
                // Brackets typed as plain ( ): what's inside is one part, with any power on the ")".
                N::Text(t) if t == "(" || t == "[" => {
                    if let Some(j) = closing(items, i) {
                        let fence = N::Fence('(', Box::new(N::Row(items[i + 1..j].to_vec())), ')');
                        out.push(match &items[j] {
                            N::Scripts(_, sub, sup) => self.scripts(&fence, sub.as_deref(), sup.as_deref(), &[]),
                            _ => self.node(&fence),
                        });
                        i = j + 1;
                        continue;
                    }
                }
                // |x| typed as plain bars: an absolute value (a norm for ‖x‖).
                N::Text(t) if t == "|" || t == "‖" => {
                    let bar = t.as_str();
                    let end = items[i + 1..].iter().position(|n| base_text(n) == Some(bar)).map(|k| i + 1 + k);
                    if let Some(j) = end {
                        let fence = N::Fence(bar.chars().next().unwrap(), Box::new(N::Row(items[i + 1..j].to_vec())), bar.chars().next().unwrap());
                        out.push(match &items[j] {
                            N::Scripts(_, sub, sup) => self.scripts(&fence, sub.as_deref(), sup.as_deref(), &[]),
                            _ => self.node(&fence),
                        });
                        i = j + 1;
                        continue;
                    }
                    out.push(self.node(&items[i]));
                }
                // −x at the start, or after another sign, is a negative, not a subtraction.
                N::Sign('−') if i == 0 || matches!(items[i - 1], N::Sign(_)) => out.push(self.negative()),
                n => out.push(self.node(n)),
            }
            i += 1;
        }
        out.join(" ")
    }
}

/// Where the bracket opened at `items[open]` closes, its power included.
fn closing(items: &[N], open: usize) -> Option<usize> {
    let mut depth = 0;
    for (j, n) in items.iter().enumerate().skip(open) {
        match base_text(n).unwrap_or("") {
            "(" | "[" => depth += 1,
            ")" | "]" => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
    }
    None
}

fn has_operator(n: &N) -> bool {
    match n {
        N::Big(_) => true,
        N::Row(v) => v.iter().any(has_operator),
        N::Scripts(b, ..) => has_operator(b),
        _ => false,
    }
}

/// The text of `n`, or of the base its scripts are on.
fn base_text(n: &N) -> Option<&str> {
    match n {
        N::Text(t) => Some(t),
        N::Scripts(b, ..) => base_text(b),
        _ => None,
    }
}

/// Whether `n` has more than one term: a sign between two parts at its top level.
fn many_terms(n: &N) -> bool {
    match n {
        N::Row(v) => v.iter().enumerate().any(|(i, x)| i > 0 && matches!(x, N::Sign(_))) || (v.len() == 1 && many_terms(&v[0])),
        N::Fence('(' | '[', inner, _) => many_terms(inner),
        _ => false,
    }
}

fn count_primes(n: &N) -> usize {
    match n {
        N::Text(t) => t.matches('′').count(),
        N::Row(v) => v.iter().map(count_primes).sum(),
        _ => 0,
    }
}

fn is_primes(n: &N) -> bool {
    count_primes(n) > 0
        && match n {
            N::Text(t) => t.chars().all(|c| c == '′'),
            N::Row(v) => v.iter().all(is_primes),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::say;

    #[test]
    fn formulas_are_read_by_their_shape() {
        let cases = [
            (r"\frac{1}{2}", "1 over 2"),
            (r"x^2 + y^3", "x squared plus y cubed"),
            (r"e^{i\pi} = -1", "e to the power of i pi equals minus 1"),
            (r"\sqrt{b^2 - 4ac}", "the square root of b squared minus 4 a c"),
            (r"\sqrt[3]{8} = 2", "the cube root of 8 equals 2"),
            (r"\sum_{k=1}^{\infty} \frac{1}{k^2} = \frac{\pi^2}{6}", "the sum from k equals 1 to infinity of 1 over k squared equals pi squared over 6"),
            (r"\int_0^1 x \, dx", "the integral from 0 to 1 of x d x"),
            (r"\lim_{x \to 0} \frac{\sin x}{x} = 1", "the limit as x tends to 0 of sine x over x equals 1"),
            (r"x_1 + x_2", "x sub 1 plus x sub 2"),
            (r"f'(x)", "f prime x"),
            (r"\frac{a+b}{c}", "the fraction a plus b, over c"),
            (r"(a+b)^2", "a plus b, squared"),
            (r"|x| \le 1", "the absolute value of x is less than or equal to 1"),
            (r"\forall x \in \mathbb{R}", "for all x is in the real numbers"),
            (r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}", "the matrix with rows 1, 2; then 3, 4"),
        ];
        for (latex, want) in cases {
            assert_eq!(say(latex, "en"), want, "{latex}");
        }
    }

    #[test]
    fn each_language_reads_in_its_own_words_and_order() {
        assert_eq!(say(r"\frac{1}{2}", "es"), "1 entre 2");
        assert_eq!(say(r"x^2", "fr"), "x au carré");
        assert_eq!(say(r"\sqrt{2}", "it"), "la radice quadrata di 2");
        assert_eq!(say(r"\int_0^1 x \, dx", "pt-BR"), "a integral de 0 até 1 de x d x");
        // Japanese and Mandarin say the bottom of a fraction first.
        assert_eq!(say(r"\frac{3}{4}", "ja"), "4分の3");
        assert_eq!(say(r"\frac{3}{4}", "zh"), "4分之3");
        assert_eq!(say(r"a < b", "zh"), "a小于b");
        assert_eq!(say(r"a < b", "hi"), "a, b से कम है");
        assert_eq!(say(r"\frac{3}{4}", "hi"), "3 बटा 4");
        // Every language reads every shape without leaving a placeholder.
        let all = r"\lim_{n \to \infty} \sum_{k=1}^{n} \frac{(k+1)^2}{\sqrt[4]{k}} + \prod_{j} x_j' + |\alpha| \ne \begin{bmatrix} 1 \end{bmatrix}";
        for lang in ["en", "es", "fr", "it", "pt-BR", "hi", "ja", "zh"] {
            let s = say(all, lang);
            assert!(!s.contains('{') && !s.contains('}') && !s.is_empty(), "{lang}: {s}");
            assert!(!s.contains('α') && !s.contains('∑') && !s.contains('√'), "{lang} says every sign: {s}");
        }
    }
}
