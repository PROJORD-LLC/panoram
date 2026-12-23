//! The languages end to end on this computer (plan part I): Pano says a few lines in each
//! language in its voice, and the speech model hears them back. Measures how well each is heard
//! (character error rate against what was said), the time to hear a sentence, and the time to
//! make the whole sentence. Needs the files in the models folder.
//!
//! cargo test --profile quick languages_round_trip -- --ignored --nocapture

use std::time::Instant;

pub(crate) const LINES: &[(&str, &[&str])] = &[
    ("en", &["I opened Chrome for you.", "It's sunny and twenty degrees in Paris today.", "Your meeting starts at three thirty.", "I couldn't find that file in your Downloads.", "Should I send the email now?"]),
    ("es", &["He abierto Chrome.", "Hoy hace sol y veinte grados en Madrid.", "Tu reunión empieza a las tres y media.", "No encontré ese archivo en tus descargas.", "¿Envío el correo ahora?"]),
    ("fr", &["J'ai ouvert Chrome.", "Il fait beau et vingt degrés à Paris aujourd'hui.", "Ta réunion commence à quinze heures trente.", "Je n'ai pas trouvé ce fichier dans tes téléchargements.", "J'envoie le mail maintenant ?"]),
    ("it", &["Ho aperto Chrome.", "Oggi a Roma c'è il sole e ci sono venti gradi.", "La tua riunione inizia alle tre e mezza.", "Non ho trovato quel file nei tuoi download.", "Invio l'email adesso?"]),
    ("pt-BR", &["Abri o Chrome.", "Hoje está ensolarado e faz vinte graus em São Paulo.", "Sua reunião começa às três e meia.", "Não encontrei esse arquivo nos seus downloads.", "Envio o e-mail agora?"]),
    ("hi", &["मैंने क्रोम खोल दिया।", "आज दिल्ली में धूप है और तापमान बीस डिग्री है।", "आपकी मीटिंग साढ़े तीन बजे शुरू होगी।", "मुझे आपके डाउनलोड में वह फ़ाइल नहीं मिली।", "क्या मैं अभी ईमेल भेज दूँ?"]),
    ("ja", &["クロームを開きました。", "今日の東京は晴れで、気温は二十度です。", "会議は三時半に始まります。", "ダウンロードにそのファイルが見つかりませんでした。", "今メールを送りますか？"]),
    ("zh", &["我已经打开了浏览器。", "今天北京天气晴朗，气温二十度。", "你的会议三点半开始。", "我在下载文件夹里没有找到那个文件。", "现在发送邮件吗？"]),
];

/// Letters and digits only, lower case, so punctuation and spacing don't count.
fn letters(s: &str) -> Vec<char> {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric() || super::is_mark_pub(*c)).collect()
}

fn distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

#[test]
#[ignore]
fn languages_round_trip() {
    let only = std::env::var("PANORAM_LANGS").unwrap_or_default();
    let model = crate::voices::Model::load(&crate::voices::dir()).expect("voice model");
    println!("| Language | Heard (character errors) | Hearing a sentence | Saying it | Example heard |");
    println!("|---|---|---|---|---|");
    for (code, lines) in LINES {
        if !only.is_empty() && !only.split(',').any(|c| c == *code) {
            continue;
        }
        let lang = super::by_code(code).unwrap();
        let mut stt = crate::whisper::Stt::load(&crate::whisper::hearing_dir()).expect("speech model");
        stt.set_language(lang).expect("language");
        let voice = lang.voices[0];
        model.warm(voice);
        let (mut errs, mut total, mut hear_ms, mut make_ms) = (0usize, 0usize, vec![], vec![]);
        let mut example = String::new();
        for (i, line) in lines.iter().enumerate() {
            let t = Instant::now();
            let spoken = model.say(voice, line, 1.0).expect("say");
            make_ms.push(t.elapsed().as_secs_f32() * 1000.0);
            let pcm = crate::ears::resample_to_16k(&spoken.samples, crate::neural::kokoro::RATE as usize);
            let t = Instant::now();
            let heard = stt.transcribe(&pcm).expect("transcribe");
            // The first one includes warming up.
            if i > 0 {
                hear_ms.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            let (a, b) = (letters(line), letters(&heard));
            errs += distance(&a, &b);
            total += a.len();
            if i == 1 {
                example = heard.clone();
            }
            if std::env::var_os("PANORAM_LANGS_VERBOSE").is_some() {
                println!("  {code}: said {line} | heard {heard} | {}", model.phonemes(voice, line).unwrap_or_default());
            }
        }
        let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
        println!(
            "| {} | {:.1}% | {:.0} ms | {:.0} ms | {} |",
            lang.english_name,
            100.0 * errs as f32 / total.max(1) as f32,
            avg(&hear_ms),
            avg(&make_ms),
            example
        );
    }
}

/// Downloads every language's files from builds.projord.com into a fresh folder and checks them:
/// `cargo test --profile quick languages_download -- --ignored --nocapture`.
#[test]
#[ignore]
fn languages_download() {
    let to = std::env::temp_dir().join("panoram-languages-download");
    let _ = std::fs::remove_dir_all(&to);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let quiet = |_: &crate::fetch::Progress| {};
    for (code, list) in crate::voices::PACKS {
        let dir = to.join(code);
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<crate::fetch::File> = list.iter().map(|(f, sha)| crate::fetch::File::new(f, dir.join(f), sha)).collect();
        let source = format!("{}/{code}", crate::voices::REPO); // gate: fetch::get checks each source
        let t = std::time::Instant::now();
        crate::fetch::get(code, &[source.as_str()], &files, &stop, &quiet).unwrap();
        println!("{code}: {} files in {} ms", files.len(), t.elapsed().as_millis());
    }
    let dir = to.join(crate::whisper::DIR);
    std::fs::create_dir_all(&dir).unwrap();
    let t = std::time::Instant::now();
    crate::fetch::get("whisper-base", &crate::whisper::SOURCES, &crate::whisper::files(&dir), &stop, &quiet).unwrap(); // gate: fetch::get checks each source
    println!("whisper-base: {} ms", t.elapsed().as_millis());
    let _ = std::fs::remove_dir_all(&to);
}
