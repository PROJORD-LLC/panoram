//! Japanese. Written without spaces, so phrases are matched on the whole utterance, and a command's
//! verb is found at its end ("クロームを開いて").

use super::Language;

pub static LANG: Language = Language {
    code: "ja",
    whisper: "ja",
    english_name: "Japanese",
    own_name: "日本語",
    names: &["japanese", "日本語", "にほんご", "japonés", "japones", "japonais", "giapponese", "japonês", "जापानी", "日语", "日文"],
    locales: &["ja"],
    spaced: false,
    voices: &["jf_alpha", "jm_kumo"],
    hint: "クロームを開いて。検索バーをクリックして、YouTubeと入力してEnterを押して。下にスクロールして。止めて。Spotifyに切り替えて。もう少し。このタブを閉じて。",
    filler: &["ねえ", "ねぇ", "パノ", "pano", "ちょっと", "お願い", "おねがい", "お願いします", "ください", "今", "もう", "あの", "えっと", "さん"],
    phrases: &[
        ("止めて", "stop"), ("とめて", "stop"), ("止まって", "stop"), ("ストップ", "stop"), ("待って", "stop"), ("まって", "stop"), ("やめて", "stop"),
        ("キャンセル", "stop"), ("中止", "stop"), ("もういい", "stop"), ("ちょっと待って", "stop"),
        ("オフにして", "turn off"), ("電源を切って", "turn off"), ("聞くのをやめて", "turn off"), ("終了して", "turn off"),
        ("寝て", "go to sleep"), ("おやすみ", "go to sleep"), ("スリープして", "go to sleep"), ("休んで", "go to sleep"),
        ("静かにして", "turn off voice"), ("黙って", "turn off voice"), ("話さないで", "turn off voice"), ("しゃべらないで", "turn off voice"), ("音声をオフにして", "turn off voice"),
        ("声で話して", "turn on voice"), ("音声をオンにして", "turn on voice"), ("声を出して", "turn on voice"), ("読み上げて", "turn on voice"),
        ("消して", "clear"), ("メッセージを消して", "clear"), ("それを消して", "clear"), ("隠して", "clear"),
        ("邪魔", "you're in the way"), ("邪魔だよ", "you're in the way"), ("どいて", "you're in the way"), ("どけて", "you're in the way"),
        ("はい", "yes"), ("うん", "yes"), ("ええ", "yes"), ("いいよ", "yes"), ("どうぞ", "go ahead"), ("お願いします", "yes"), ("やって", "yes"),
        ("はいお願いします", "yes"), ("大丈夫", "yes"), ("オッケー", "yes"), ("そうして", "yes"),
        ("いいえ", "no"), ("いや", "no"), ("やめておいて", "no"), ("だめ", "no"),
    ],
    no_words: &["いいえ", "いや", "だめ", "ダメ", "やめ", "待って", "ない", "でも"],
    switch_words: &["話して", "はなして", "しゃべって", "言語", "変えて", "切り替えて", "使って", "で答えて"],
    moves: &[
        ("左", "left"), ("右", "right"), ("上", "top"), ("下", "bottom"), ("真ん中", "middle"), ("中央", "middle"), ("ちょっと", "a little"), ("少し", "a little"),
        ("に", ""), ("へ", ""), ("の", ""), ("側", ""), ("隅", ""), ("画面", ""), ("動いて", "move"), ("移動して", "move"), ("行って", "move"), ("寄って", "move"),
        ("元の場所", "back"), ("戻って", "back"),
    ],
    verbs: &["開いて", "閉じて", "クリックして", "押して", "入力して", "検索して", "スクロールして", "再生して", "一時停止して", "コピーして", "貼り付けて", "保存して", "送って", "送信して", "切り替えて", "最小化して", "選んで", "開けて"],
    offer_yes: &["hai", "hi", "high", "eh", "un", "ee", "ok", "yeah"],
    verbs_last: true,
    topic_stops: &["を", "で", "に", "の", "と", "から", "へ", "まで"],
    rude: &["くそ", "クソ", "死ね", "ちんこ", "まんこ", "エロ", "セックス", "ポルノ", "裸", "殺", "ばか", "バカ", "アホ"],
    text: include_str!("text/ja.tsv"),
};
