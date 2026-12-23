//! Each kind in each language, read and answered; what isn't read whole goes to the AI;
//! follow-ups; clock changes and time zones; precision.

use super::*;
use chrono::TimeZone;
use parse::{parse, Ctx};

fn timers_mine() -> std::sync::MutexGuard<'static, ()> {
    crate::clock::TIMERS_IN_USE.lock().unwrap_or_else(|e| e.into_inner())
}

fn cx(code: &str) -> Ctx<'_> {
    Ctx { code, timer_running: false, last: None }
}

fn read(code: &str, s: &str) -> Option<Ask> {
    parse(s, &cx(code))
}

/// Wednesday, December 23, 2026, 18:34 UTC: 12:34 pm in Chicago.
fn noonish() -> Now {
    Now { utc: Utc.with_ymd_and_hms(2026, 12, 23, 18, 34, 0).unwrap(), here: Some(chrono_tz::America::Chicago) }
}

fn say(code: &str, s: &str) -> String {
    let ask = read(code, s).unwrap_or_else(|| panic!("{code}: \"{s}\" wasn't read"));
    answer(&ask, code, noonish()).unwrap_or_else(|| panic!("{code}: \"{s}\" has no answer")).text
}

/// The kinds each language reads, with a sentence for each and its answer at [`noonish`].
#[test]
fn each_kind_in_each_language() {
    let _timers = timers_mine();
    let cases: &[(&str, &str, &str)] = &[
        // English.
        ("en", "What time is it?", "It's 12:34 pm."),
        ("en", "Hey Pano, what's the time right now?", "It's 12:34 pm."),
        ("en", "What's the date today?", "It's Wednesday, December 23."),
        ("en", "What day is it?", "It's Wednesday."),
        ("en", "What year is it?", "It's 2026."),
        ("en", "What time is it in Tokyo?", "It's 3:34 am on Thursday in Tokyo."),
        ("en", "what's the time in London", "It's 6:34 pm in London."),
        ("en", "How many days until Christmas?", "Christmas is in 2 days."),
        ("en", "how many days until new year's", "New Year's is in 9 days."),
        ("en", "How many days until December 31st?", "December 31 is in 8 days."),
        ("en", "how many days until friday", "Friday is in 2 days."),
        ("en", "how long until 5 pm", "That's in 4 hours and 26 minutes."),
        ("en", "How many days since Halloween?", "Halloween was 53 days ago."),
        ("en", "What's 15 times 7?", "That's 105."),
        ("en", "what is 2 plus 2", "That's 4."),
        ("en", "calculate 1,250 divided by 3", "That's about 416.6667."),
        ("en", "What's 15% of 80?", "That's 12."),
        ("en", "what's the square root of 144", "That's 12."),
        ("en", "what percent of 80 is 20", "That's 25%."),
        ("en", "What's a 20% tip on $45?", "A 20% tip on $45 is $9, so $54 in total."),
        ("en", "tip on 62.50 at 18 percent", "A 18% tip on 62.50 is 11.25, so 73.75 in total."),
        ("en", "Convert 5 miles to kilometers", "5 miles is about 8.05 kilometers."),
        ("en", "how many feet in a mile", "1 mile is 5280 feet."),
        ("en", "100 fahrenheit in celsius", "100 degrees Fahrenheit is about 37.8 degrees Celsius."),
        ("en", "what's 60 mph in km/h", "60 miles per hour is about 96.6 kilometers per hour."),
        ("en", "how many megabytes in a gigabyte", "1 gigabyte is 1000 megabytes."),
        ("en", "how many cups in a gallon", "1 gallon is 16 cups."),
        ("en", "Set a timer for 5 minutes", "Timer set for 5 minutes."),
        ("en", "set a 10 minute timer", "Timer set for 10 minutes."),
        ("en", "timer for an hour and a half", "Timer set for 1 hour and 30 minutes."),
        ("en", "start a timer for half an hour please", "Timer set for 30 minutes."),
        ("en", "remind me in 90 seconds", "Timer set for 1 minute and 30 seconds."),
        // Spanish.
        ("es", "¿Qué hora es?", "Son las 12:34."),
        ("es", "¿Qué día es hoy?", "Hoy es miércoles, 23 de diciembre."),
        ("es", "¿Qué día de la semana es?", "Hoy es miércoles."),
        ("es", "¿Qué hora es en Tokio?", "En Tokio son las 3:34 del jueves."),
        ("es", "¿Cuántos días faltan para Navidad?", "Faltan 2 días para Navidad."),
        ("es", "¿Cuántos días faltan para el 31 de diciembre?", "Faltan 8 días para el 31 de diciembre."),
        ("es", "¿Cuánto es 15 por 7?", "Da 105."),
        ("es", "¿Cuánto es el 15 por ciento de 80?", "Da 12."),
        ("es", "Convierte 5 millas a kilómetros", "5 millas son aproximadamente 8,05 kilómetros."),
        ("es", "Pon un temporizador de 5 minutos", "Temporizador de 5 minutos en marcha."),
        ("es", "temporizador de una hora y media", "Temporizador de 1 hora y 30 minutos en marcha."),
        ("es", "propina del 20% sobre 45 euros", "Una propina del 20 por ciento sobre 45 € son 9 €; en total, 54 €."),
        // French.
        ("fr", "Quelle heure est-il ?", "Il est 12:34."),
        ("fr", "Quelle est la date ?", "Nous sommes le mercredi 23 décembre."),
        ("fr", "Quelle heure est-il à Tokyo ?", "À Tokyo, il est 3:34, jeudi."),
        ("fr", "Combien de jours avant Noël ?", "Noël, c'est dans 2 jours."),
        ("fr", "Combien font 7 fois 8 ?", "Ça fait 56."),
        ("fr", "Convertis 10 kilomètres en miles", "10 kilomètres, ça fait environ 6,21 miles."),
        ("fr", "Mets un minuteur de 10 minutes", "Minuteur de 10 minutes lancé."),
        // Italian.
        ("it", "Che ore sono?", "Sono le 12:34."),
        ("it", "Che giorno è oggi?", "Oggi è mercoledì 23 dicembre."),
        ("it", "Che ore sono a Tokyo?", "A Tokyo sono le 3:34 di giovedì."),
        ("it", "Quanti giorni mancano a Natale?", "Mancano 2 giorni a Natale."),
        ("it", "Quanto fa sei per sette?", "Fa 42."),
        ("it", "Imposta un timer di 3 minuti", "Timer di 3 minuti avviato."),
        ("it", "converti 2 chili in libbre", "2 chilogrammi sono circa 4,41 libbre."),
        // Portuguese.
        ("pt-BR", "Que horas são?", "São 12:34."),
        ("pt-BR", "Que dia é hoje?", "Hoje é quarta-feira, 23 de dezembro."),
        ("pt-BR", "Que horas são em Tóquio?", "Em Tóquio são 3:34 de quinta-feira."),
        ("pt-BR", "Quantos dias faltam para o Natal?", "Faltam 2 dias para Natal."),
        ("pt-BR", "Quanto é 9 vezes 9?", "Dá 81."),
        ("pt-BR", "Coloca um timer de 5 minutos", "Timer de 5 minutos iniciado."),
        ("pt-BR", "converte 30 graus celsius em fahrenheit", "30 graus Celsius são 86 graus Fahrenheit."),
        // Hindi.
        ("hi", "अभी कितने बजे हैं?", "अभी 12:34 बजे हैं।"),
        ("hi", "आज कौन सी तारीख है?", "आज बुधवार, 23 दिसंबर है।"),
        ("hi", "आज कौन सा दिन है?", "आज बुधवार है।"),
        ("hi", "टोक्यो में अभी कितने बजे हैं?", "टोक्यो में अभी गुरुवार, 3:34 बजे हैं।"),
        ("hi", "क्रिसमस में कितने दिन बचे हैं?", "क्रिसमस में 2 दिन बाकी हैं।"),
        ("hi", "5 गुणा 3 कितना होता है?", "जवाब 15 है।"),
        ("hi", "5 मिनट का टाइमर लगाओ", "5 मिनट का टाइमर शुरू।"),
        // Japanese.
        ("ja", "今何時ですか？", "今は12時34分です。"),
        ("ja", "今日は何日ですか？", "今日は12月23日、水曜日です。"),
        ("ja", "今日は何曜日？", "今日は水曜日です。"),
        ("ja", "東京は今何時？", "東京は今、木曜日の3時34分です。"),
        ("ja", "クリスマスまであと何日？", "クリスマスまであと2日です。"),
        ("ja", "15掛ける7はいくつ？", "105です。"),
        ("ja", "5マイルは何キロ？", "5マイルは約8.05キロメートルです。"),
        ("ja", "5分のタイマーをセットして", "5分のタイマーをセットしました。"),
        ("ja", "80の15パーセントは？", "12です。"),
        // Mandarin.
        ("zh", "现在几点了？", "现在是12点34分。"),
        ("zh", "今天几号？", "今天是12月23日，星期三。"),
        ("zh", "今天星期几？", "今天是星期三。"),
        ("zh", "东京现在几点？", "东京现在是星期四3点34分。"),
        ("zh", "离圣诞节还有几天？", "离圣诞节还有2天。"),
        ("zh", "十五乘以七等于多少？", "等于105。"),
        ("zh", "5英里等于多少公里？", "5英里约等于8.05公里。"),
        ("zh", "设一个5分钟的计时器", "已设置5分钟的计时器。"),
    ];
    let mut wrong = Vec::new();
    for (code, s, want) in cases {
        let ask = read(code, s);
        let got = ask.as_ref().and_then(|a| answer(a, code, noonish())).map(|a| a.text);
        if got.as_deref() != Some(*want) {
            wrong.push(format!("{code}: \"{s}\" -> {got:?} (wanted \"{want}\")"));
        }
    }
    assert!(wrong.is_empty(), "\n{}\n", wrong.join("\n"));
}

/// Anything not read whole goes to the AI: more than one request, a part the parser doesn't
/// know, live facts, and things only near one of these.
#[test]
fn partial_and_other_requests_go_to_the_ai() {
    let _timers = timers_mine();
    let not: &[(&str, &str)] = &[
        ("en", "what time is it and open Chrome"),
        ("en", "open Chrome"),
        ("en", "what time does the store close"),
        ("en", "what time is my flight"),
        ("en", "what time is it in the US"),
        ("en", "what time is it in Brazil"),
        ("en", "convert 100 dollars to euros"),
        ("en", "how many days until my birthday"),
        ("en", "how many days until easter"),
        ("en", "what's the weather in Tokyo"),
        ("en", "set a timer"),
        ("en", "set a timer for 5 minutes and open Spotify"),
        ("en", "what's 5 plus 3 in the spreadsheet"),
        ("en", "what's 42"),
        ("en", "5 divided by 0"),
        ("en", "convert 5 miles to kilograms"),
        ("en", "how much time is left"),
        ("en", "how long is left on this video"),
        ("en", "and in Tokyo"),
        ("en", "is the battery in my mouse low"),
        ("en", "what's 5 tons in pounds"),
        ("es", "qué hora es y abre Chrome"),
        ("fr", "quelle heure est-il à la maison"),
        ("ja", "東京の天気は？"),
        ("zh", "明天天气怎么样"),
        ("hi", "मौसम कैसा है"),
        ("it", "cuánto es 5 por 3"),
    ];
    for (code, s) in not {
        assert!(read(code, s).is_none(), "{code}: \"{s}\" was read as {:?}", read(code, s));
    }
    // "How much time is left" is about a timer only while one runs.
    let running = Ctx { code: "en", timer_running: true, last: None };
    assert!(matches!(parse("how much time is left", &running), Some(Ask::TimerLeft)));
    assert!(matches!(read("en", "how much time is left on the timer"), Some(Ask::TimerLeft)));
    assert!(matches!(read("en", "cancel the timer"), Some(Ask::TimerCancel)));
    assert!(matches!(read("es", "cancela el temporizador"), Some(Ask::TimerCancel)));
    assert!(matches!(read("ja", "タイマーをキャンセルして"), Some(Ask::TimerCancel)));
    assert!(matches!(read("zh", "取消计时器"), Some(Ask::TimerCancel)));
    assert!(matches!(read("en", "how much battery do I have left"), Some(Ask::Battery)));
    assert!(matches!(read("en", "is my laptop charging"), Some(Ask::Charging)));
    assert!(matches!(read("fr", "il me reste combien de batterie"), Some(Ask::Battery)));
    assert!(matches!(read("ja", "バッテリーの残量は？"), Some(Ask::Battery)));
    assert!(matches!(read("zh", "电池还剩多少"), Some(Ask::Battery)));
    assert!(matches!(read("hi", "बैटरी कितनी बची है"), Some(Ask::Battery)));
    assert!(matches!(read("pt-BR", "quanta bateria eu tenho"), Some(Ask::Battery)));
    assert!(matches!(read("it", "quanta batteria mi resta"), Some(Ask::Battery)));
    assert!(matches!(read("es", "cuánta batería me queda"), Some(Ask::Battery)));
}

/// A follow-up is read with the answer just given, and only then.
#[test]
fn follow_ups() {
    let _timers = timers_mine();
    let time = Ask::Time;
    let after_time = Ctx { code: "en", timer_running: false, last: Some(&time) };
    let a = parse("and in Tokyo?", &after_time).unwrap();
    assert_eq!(answer(&a, "en", noonish()).unwrap().text, "It's 3:34 am on Thursday in Tokyo.");
    let a = parse("what about Paris", &after_time).unwrap();
    assert_eq!(answer(&a, "en", noonish()).unwrap().text, "It's 7:34 pm in Paris.");
    // Not a place: the AI, with the conversation.
    assert!(parse("and in my calendar?", &after_time).is_none());
    let conv = read("en", "5 miles in km").unwrap();
    let after = Ctx { code: "en", timer_running: false, last: Some(&conv) };
    assert_eq!(answer(&parse("and in feet?", &after).unwrap(), "en", noonish()).unwrap().text, "5 miles is 26,400 feet.");
    assert_eq!(answer(&parse("and 10 miles?", &after).unwrap(), "en", noonish()).unwrap().text, "10 miles is about 16.1 kilometers.");
    let until = read("en", "how many days until christmas").unwrap();
    let after = Ctx { code: "en", timer_running: false, last: Some(&until) };
    assert_eq!(answer(&parse("and new year's?", &after).unwrap(), "en", noonish()).unwrap().text, "New Year's is in 9 days.");
    let es = Ask::Time;
    let after = Ctx { code: "es", timer_running: false, last: Some(&es) };
    assert_eq!(answer(&parse("¿y en Madrid?", &after).unwrap(), "es", noonish()).unwrap().text, "En Madrid son las 19:34.");
    let after = Ctx { code: "ja", timer_running: false, last: Some(&es) };
    assert_eq!(answer(&parse("じゃあロンドンは？", &after).unwrap(), "ja", noonish()).unwrap().text, "ロンドンは今18時34分です。");
    let after = Ctx { code: "zh", timer_running: false, last: Some(&es) };
    assert_eq!(answer(&parse("那伦敦呢？", &after).unwrap(), "zh", noonish()).unwrap().text, "伦敦现在是18点34分。");
    // With nothing just answered, a follow-up isn't one.
    assert!(read("en", "and in Tokyo?").is_none());
}

/// The answer the engine gives to a follow-up depends on the last line Pano said being the
/// exact answer: after anything else, it's the AI's.
#[test]
fn follow_ups_need_the_answer_to_be_last() {
    let _timers = timers_mine();
    crate::lang::set("en");
    let (_, a) = try_answer("what time is it", None, None).unwrap();
    assert!(try_answer("and in Tokyo?", None, Some(&a.text)).is_some());
    assert!(try_answer("and in Tokyo?", None, Some("Opened Spotify.")).is_none());
    // The router's rewriting is read when the words said weren't: pieces joined, a follow-up
    // spelled out.
    assert!(try_answer("in Tokyo", Some("What time is it in Tokyo?"), Some("Opened Spotify.")).is_some());
}

/// Clock changes: the time in a place follows its own daylight saving, and "how long until"
/// counts real time across a change.
#[test]
fn daylight_saving_and_time_zones() {
    // March 8, 2026, 6:30 UTC: 1:30 am EST in New York, just before the clocks go forward;
    // an hour later it's 3:30 am EDT.
    let before = Now { utc: Utc.with_ymd_and_hms(2026, 3, 8, 6, 30, 0).unwrap(), here: Some(chrono_tz::America::New_York) };
    let after = Now { utc: Utc.with_ymd_and_hms(2026, 3, 8, 7, 30, 0).unwrap(), ..before };
    assert_eq!(answer(&Ask::Time, "en", before).unwrap().text, "It's 1:30 am.");
    assert_eq!(answer(&Ask::Time, "en", after).unwrap().text, "It's 3:30 am.");
    // From 1:30 am to 4 am that night is an hour and a half, not two and a half.
    let until4 = read("en", "how long until 4 am").unwrap();
    assert_eq!(answer(&until4, "en", before).unwrap().text, "That's in 1 hour and 30 minutes.");
    // London is still on GMT then: 6:30 am. Sydney is on daylight time (UTC+11): 5:30 pm, the same Sunday.
    let london = read("en", "what time is it in London").unwrap();
    assert_eq!(answer(&london, "en", before).unwrap().text, "It's 6:30 am in London.");
    let sydney = read("en", "time in sydney").unwrap();
    assert_eq!(answer(&sydney, "en", before).unwrap().text, "It's 5:30 pm in Sydney.");
    // Half-hour and quarter-hour zones, and a fixed offset.
    assert_eq!(answer(&read("en", "what time is it in India").unwrap(), "en", noonish()).unwrap().text, "It's 12:04 am on Thursday in India.");
    assert_eq!(answer(&read("en", "what time is it in Kathmandu").unwrap(), "en", noonish()).unwrap().text, "It's 12:19 am on Thursday in Kathmandu.");
    assert_eq!(answer(&read("en", "what time is it in UTC+3").unwrap(), "en", noonish()).unwrap().text, "It's 9:34 pm in UTC+3.");
    // Across the date line, a day behind.
    let early = Now { utc: Utc.with_ymd_and_hms(2026, 12, 23, 2, 0, 0).unwrap(), here: Some(chrono_tz::Asia::Tokyo) };
    assert_eq!(answer(&read("en", "what time is it in Honolulu").unwrap(), "en", early).unwrap().text, "It's 4 pm on Tuesday in Honolulu.");
    // Days until a day count calendar days here, whatever the hour.
    let late = Now { utc: Utc.with_ymd_and_hms(2026, 12, 24, 5, 59, 0).unwrap(), here: Some(chrono_tz::America::Chicago) };
    assert_eq!(answer(&read("en", "how many days until christmas").unwrap(), "en", late).unwrap().text, "Christmas is in 2 days.");
}

/// Conversions keep three significant figures and say "about" when rounded; sums say it only
/// when the decimals were cut.
#[test]
fn precision() {
    assert_eq!(say("en", "1 inch in cm"), "1 inch is 2.54 centimeters.");
    assert_eq!(say("en", "1 km in meters"), "1 kilometer is 1000 meters.");
    assert_eq!(say("en", "-40 celsius in fahrenheit"), "-40 degrees Celsius is -40 degrees Fahrenheit.");
    assert_eq!(say("en", "0 kelvin in celsius"), "0 kelvins is about -273 degrees Celsius.");
    assert_eq!(say("en", "100 megabits in megabytes"), "100 megabits is 12.5 megabytes.");
    assert_eq!(say("en", "what's 0.1 plus 0.2"), "That's 0.3.");
    assert_eq!(say("en", "what's 10 divided by 3"), "That's about 3.3333.");
    assert_eq!(say("en", "what's 2 to the power of 40"), "That's 1,099,511,627,776.");
}

/// The time line the AI gets with each request names the zone and its offset.
#[test]
fn the_ai_gets_the_time_and_zone() {
    let line = now_for_ai();
    assert!(line.contains("(UTC+") || line.contains("(UTC-"), "{line}");
    assert!(line.contains(&chrono::Local::now().format("%Y").to_string()));
}

/// Reading an utterance costs little: every language's patterns over a long sentence that isn't
/// one of these, measured in a release-like build only (`--ignored`).
#[test]
#[ignore]
fn parse_cost() {
    let sentences = ["open Spotify and play my liked songs from the beginning", "what time is it in Tokyo", "convert 5 miles to kilometers", "write an email to my landlord asking when the heater will be fixed"];
    for code in ["en", "es", "ja"] {
        let _ = read(code, "warm up");
        let start = Instant::now();
        let n = 2000;
        for i in 0..n {
            let _ = read(code, sentences[i % sentences.len()]);
        }
        println!("{code}: {:.1} µs a sentence", start.elapsed().as_secs_f64() * 1e6 / n as f64);
    }
}

/// A timer's end says what it was for, in the language it was set in.
#[test]
fn a_timer_end_says_its_label() {
    let ten = std::time::Duration::from_secs(600);
    assert_eq!(say::timer_done("en", ten, None), "Your timer for 10 minutes is done.");
    assert_eq!(say::timer_done("en", ten, Some(" call mom ")), "Your timer for 10 minutes is done. Call mom.");
    assert_eq!(say::timer_done("en", ten, Some("Call mom!")), "Your timer for 10 minutes is done. Call mom!");
    assert_eq!(say::timer_done("ja", ten, Some("母に電話")), "10分のタイマーが終わりました。母に電話。");
    assert_eq!(say::timer_done("hi", ten, Some("माँ को फ़ोन")), "10 मिनट का टाइमर पूरा हुआ। माँ को फ़ोन।");
}

/// Alarms said in each language: set through Clock (the same alarms as its tool), said back in
/// words; what isn't read whole goes to the AI; "wake me in 5 minutes" stays a timer.
#[test]
fn alarms_in_each_language() {
    let _timers = timers_mine();
    crate::clock::alarm::cancel_all();
    let cases: &[(&str, &str, &str)] = &[
        ("en", "Set an alarm for 7 am tomorrow", "Alarm set for 7 am tomorrow."),
        ("en", "wake me up at 6:30", "Alarm set for 6:30 pm today."),
        ("en", "alarm on March 3 at 9 am", "Alarm set for 9 am on Wednesday, March 3."),
        ("en", "wake me up every weekday at 7", "Alarm set for 7 am every weekday."),
        ("en", "set an alarm for 7 am to take my pills", "Alarm set for 7 am tomorrow \u{201c}take my pills\u{201d}."),
        ("es", "Pon una alarma mañana a las 7", "Alarma puesta mañana a las 7."),
        ("fr", "Réveille-moi demain à 7h", "Alarme réglée demain à 7 heures."),
        ("it", "Svegliami domani alle 7", "Sveglia impostata domani alle 7."),
        ("pt-BR", "Me acorda amanhã às 7", "Alarme definido para amanhã às 7 horas."),
        ("hi", "कल सुबह 7 बजे का अलार्म लगाओ", "अलार्म कल 7 बजे के लिए लगा दिया।"),
        ("ja", "明日の朝7時にアラームをセットして", "明日の7時にアラームをセットしました。"),
        ("zh", "明天早上7点叫醒我", "已设置明天7点整的闹钟。"),
        ("en", "alarm on December 3 2026 at 9 am", "December 3 at 9 am has already passed."),
    ];
    let mut bad = vec![];
    for (code, s, want) in cases {
        match read(code, s).and_then(|a| answer(&a, code, noonish())) {
            Some(a) if a.text == *want => {}
            Some(a) => bad.push(format!("{code} \"{s}\": \"{}\", want \"{want}\"", a.text)),
            None => bad.push(format!("{code} \"{s}\": not read")),
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert_eq!(crate::clock::alarm::all().len(), cases.len() - 1);
    assert!(matches!(read("en", "what alarms do i have"), Some(Ask::AlarmList)));
    assert!(say("en", "What alarms do I have?").starts_with(&format!("You have {} alarms. The next is ", cases.len() - 1)));
    assert_eq!(say("en", "delete all my alarms"), format!("All {} alarms deleted.", cases.len() - 1));
    assert_eq!(say("en", "What alarms do I have?"), "You have no alarms.");
    // Not read whole, or a timer.
    assert!(read("en", "set an alarm for when the cake is done").is_none());
    assert!(matches!(read("en", "wake me in 5 minutes"), Some(Ask::TimerSet(_))));
    assert!(matches!(read("pt-BR", "coloca um alarme de 5 minutos"), Some(Ask::TimerSet(_))));
    crate::clock::alarm::cancel_all();
}
