//! Speech to reply on this computer, without the AI service (plan part I's measurement): the
//! speech model hears a spoken request, the router's local checks run on it, and Pano says the
//! first sentence of a reply. Also the memory the process used. Needs the models folder.
//!
//! cargo test --profile quick reply_speed -- --ignored --nocapture

use std::time::Instant;

const EN: (&str, &[&str], &[&str]) = (
    "en",
    &["Open Chrome.", "What's the weather in Paris today?", "Stop.", "Turn the volume up."],
    &["Okay, opening Chrome.", "It's sunny and twenty degrees in Paris.", "Okay.", "I've turned it up."],
);
const ES: (&str, &[&str], &[&str]) = (
    "es",
    &["Abre Chrome.", "¿Qué tiempo hace hoy en París?", "Para.", "Sube el volumen."],
    &["Vale, abro Chrome.", "Hace sol y veinte grados en París.", "Vale.", "Lo he subido."],
);

fn peak_mb() -> String {
    let pid = std::process::id();
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &format!("$p=Get-Process -Id {pid}; '{{0:N0}} MB now, {{1:N0}} MB at most' -f ($p.WorkingSet64/1MB), ($p.PeakWorkingSet64/1MB)")])
        .output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn run((code, asks, replies): (&str, &[&str], &[&str]), voice: &str, stt: &mut crate::whisper::Stt, model: &crate::voices::Model) {
    model.warm(voice);
    // The requests as spoken audio, made before timing (Pano's voice stands in for a person).
    let clips: Vec<Vec<f32>> = asks
        .iter()
        .map(|a| crate::ears::resample_to_16k(&model.say(voice, a, 1.0).unwrap().samples, crate::neural::kokoro::RATE as usize))
        .collect();
    let _ = stt.transcribe(&clips[0]);
    let (mut hear, mut local, mut sound) = (vec![], vec![], vec![]);
    for round in 0..3 {
        for (i, clip) in clips.iter().enumerate() {
            let t = Instant::now();
            let heard = stt.transcribe(clip).unwrap();
            let t1 = Instant::now();
            let _ = (crate::router::is_stop_phrase(&heard), crate::router::obvious_command(&heard), crate::router::bar_command(&heard, false));
            let t2 = Instant::now();
            let _ = model.say(voice, replies[i], 1.0).unwrap();
            let t3 = Instant::now();
            hear.push((t1 - t).as_secs_f32() * 1000.0);
            local.push((t2 - t1).as_secs_f32() * 1000.0);
            sound.push((t3 - t2).as_secs_f32() * 1000.0);
            if round == 0 {
                println!("  {code}: heard {heard:?}");
            }
        }
    }
    let avg = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
    println!(
        "{code}: hearing {:.0} ms, local checks {:.3} ms, reply's first sentence {:.0} ms, total {:.0} ms; {}",
        avg(&hear),
        avg(&local),
        avg(&sound),
        avg(&hear) + avg(&local) + avg(&sound),
        peak_mb()
    );
}

#[test]
#[ignore]
fn reply_speed() {
    let t = Instant::now();
    let model = crate::voices::Model::load(&crate::voices::dir()).unwrap();
    // PANORAM_LANGS=es measures Spanish alone, in its own process, so the memory is its own.
    if std::env::var("PANORAM_LANGS").is_ok_and(|l| l.contains("es")) {
        return reply_speed_es(model, t);
    }
    let mut stt = crate::whisper::Stt::load(&crate::whisper::hearing_dir()).unwrap();
    let _ = stt.set_language(crate::lang::LANGUAGES[0]);
    println!("loaded in {} ms; {}", t.elapsed().as_millis(), peak_mb());
    run(EN, "af_heart", &mut stt, &model);
}

fn reply_speed_es(model: crate::voices::Model, t: Instant) {
    let es = crate::lang::by_code("es").unwrap();
    crate::lang::set("es");
    model.add_language("es").unwrap();
    let mut stt = crate::whisper::Stt::load(&crate::whisper::hearing_dir()).unwrap();
    stt.set_language(es).unwrap();
    println!("loaded in {} ms; {}", t.elapsed().as_millis(), peak_mb());
    run(ES, "ef_dora", &mut stt, &model);
    crate::lang::set("en");
}
