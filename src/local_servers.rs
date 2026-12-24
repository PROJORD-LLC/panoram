//! The local test copy: Panoram pointed at Projord's servers running on this computer
//! (scripts/local-test.ps1, docs/LOCAL-TEST.md), so sign-in, agreeing and the AI relay can be
//! tried before anything goes live.
//!
//! Only built with `--features local-servers`, and only into a build with debug assertions (the
//! `local-test` profile): a release build with the feature doesn't compile. The addresses are fixed
//! when the copy is built, never read while it runs, and must be on this computer (`127.0.0.1`
//! or `localhost`), so no copy can be pointed at someone else's server. The copy keeps its data
//! in its own folder and its sign-ins under its own name in the credential store, and doesn't
//! start with the computer, update itself or send usage data.

#[cfg(not(debug_assertions))]
compile_error!("local-servers is for the local test copy only: build it with --profile local-test");

/// accounts.projord.com's local copy (sign-in, agreements, usage, the AI relay).
pub const ACCOUNTS_URL: &str = on_this_computer(match option_env!("PANORAM_ACCOUNTS_URL") {
    Some(u) => u,
    None => "http://127.0.0.1:8811",
});
/// The agreement service's local copy (cloud/agreement).
pub const AGREEMENT_URL: &str = on_this_computer(match option_env!("PANORAM_AGREEMENT_URL") {
    Some(u) => u,
    None => "http://127.0.0.1:8812",
});
/// The Training Program's local copy (cloud/tester).
pub const TESTER_URL: &str = on_this_computer(match option_env!("PANORAM_TESTER_URL") {
    Some(u) => u,
    None => "http://127.0.0.1:8813",
});
/// The local agreement service's public key (the script makes the pair; agreement.rs RECEIPT_KEY).
pub const RECEIPT_KEY: &str = env!("PANORAM_LOCAL_RECEIPT_KEY", "build the test copy with scripts/local-test.ps1");
/// Where usage data would go: nowhere (a closed port on this computer).
pub const NOWHERE: &str = "http://127.0.0.1:9";
/// The name the copy's data folder and credential store entries go under.
pub const APP_NAME: &str = "Panoram-local";
/// The data folder, when the script gives one (for a computer whose main disk is short of room).
pub const APP_DIR: Option<&str> = option_env!("PANORAM_LOCAL_APP_DIR");

const fn starts_with(s: &str, prefix: &str) -> bool {
    let (s, p) = (s.as_bytes(), prefix.as_bytes());
    if s.len() < p.len() {
        return false;
    }
    let mut i = 0;
    while i < p.len() {
        if s[i] != p[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The address, if it's on this computer; otherwise the copy doesn't build.
const fn on_this_computer(url: &'static str) -> &'static str {
    assert!(
        starts_with(url, "http://127.0.0.1:") || starts_with(url, "http://localhost:"),
        "local-servers addresses must be on this computer (http://127.0.0.1:<port>)"
    );
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_computer() {
        assert!(starts_with("http://127.0.0.1:8811", "http://127.0.0.1:"));
        assert!(!starts_with("https://accounts.projord.com", "http://127.0.0.1:"));
        assert!(!starts_with("http://127.0.0.1.evil.example", "http://127.0.0.1:"));
        for u in [ACCOUNTS_URL, AGREEMENT_URL, TESTER_URL] {
            assert!(u.starts_with("http://127.0.0.1:") || u.starts_with("http://localhost:"), "{u}");
        }
    }

    /// Panoram's own code against the local servers, as a person would use them: sign in by device
    /// code (approved here as the page would, with the test account), agree if asked, the account,
    /// usage, one AI relay call, then agreeing by voice and joining and leaving the Training
    /// Program. Start the servers first (scripts/local-test.ps1 -Servers), then:
    /// `cargo test --profile local-test --features local-servers local_round_trip -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn local_round_trip() {
        use crate::{account, agreement, projord, tester};
        let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
        let email = std::env::var("PANORAM_LOCAL_EMAIL").unwrap_or("local-test@example.com".into());
        let password = std::env::var("PANORAM_LOCAL_PASSWORD").unwrap_or("Panoram-Local-Test-2026".into());

        // 1. Device sign-in: Panoram starts it; the page's approval is made with the test account.
        let d = account::device_start().expect("device start");
        assert!(d.verify_url.starts_with(&format!("{ACCOUNTS_URL}/device?code=")), "{}", d.verify_url);
        println!("device code {} at {}", d.user_code, d.verify_url);
        let mut res = agent
            .post(format!("{ACCOUNTS_URL}/api/sign-in"))
            .send_json(serde_json::json!({ "email": email, "password": password, "product": "accounts" }))
            .unwrap();
        let site: serde_json::Value = res.body_mut().read_json().unwrap();
        let site_token = site["access_token"].as_str().expect("the test account signs in").to_string();
        let res = agent
            .post(format!("{ACCOUNTS_URL}/api/device/approve"))
            .header("authorization", format!("Bearer {site_token}"))
            .send_json(serde_json::json!({ "user_code": d.user_code }))
            .unwrap();
        assert_eq!(res.status().as_u16(), 200, "approve");
        let user = loop {
            match account::device_poll(&d).expect("device poll") {
                account::DevicePoll::Done(u) => break u,
                account::DevicePoll::AgreementNeeded(a) => {
                    println!("agreeing to {:?}", a.documents.iter().map(|x| (&x.id, &x.version)).collect::<Vec<_>>());
                    assert!(matches!(account::accept_agreement(&a, Some(&d)).expect("accept"), account::Accepted::Yes));
                }
                account::DevicePoll::Pending | account::DevicePoll::SlowDown => std::thread::sleep(d.interval),
                other => panic!("device sign-in: {other:?}"),
            }
        };
        println!("signed in as {}", user.email);
        assert_eq!(account::me().expect("me").expect("signed in").email, email);

        // 2. Usage.
        let u = projord::fetch_usage().expect("usage");
        println!("usage: {}", projord::usage_line(&u));

        // 3. One relay call: answers with the relay's key, or fails plainly without one.
        let (url, headers) = projord::relay(crate::config::Provider::Gemini, "gemini-3.8-flash").expect("relay");
        assert!(projord::is_relay(&url), "{url}");
        let mut req = agent.post(&url);
        for (k, v) in &headers {
            req = req.header(k, v);
        }
        let mut res = req.send_json(serde_json::json!({ "contents": [{ "role": "user", "parts": [{ "text": "Say hi in two words." }] }] })).unwrap();
        let status = res.status().as_u16();
        let body = res.body_mut().read_to_string().unwrap_or_default();
        println!("relay: {status} {}", &body[..body.len().min(300)]);
        assert!(status == 200 || (status >= 400 && body.contains("\"error\"")), "relay failed unclearly: {status} {body}");

        // 4. Agreeing to Panoram's terms by voice, then the Training Program's.
        let pcm = vec![0.0f32; 16_000];
        let id = uuid::Uuid::new_v4().to_string();
        let agreement::Outcome::Confirmed(terms) = agreement::submit(&agreement::Record::new(&id, "I agree.", &pcm)) else {
            panic!("terms not confirmed")
        };
        assert!(terms.valid_for(&id));
        let agreement::Outcome::Confirmed(training) = agreement::submit(&crate::training_voice::record(&id, "I agree.", &pcm, crate::training_voice::Notice::Offer)) else {
            panic!("training terms not confirmed")
        };
        assert!(training.valid_for_training(&id));

        // 5. Joining with the receipt (a changed one is refused), then leaving.
        let join = |receipt: &serde_json::Value| {
            let mut res = agent
                .post(format!("{TESTER_URL}/v1/join"))
                .send_json(serde_json::json!({
                    "adult": true, "region_ok": true, "terms": tester::TERMS_VERSION,
                    "app_version": "local-test", "agreement": receipt,
                }))
                .unwrap();
            (res.status().as_u16(), res.body_mut().read_json::<serde_json::Value>().unwrap_or_default())
        };
        let mut changed = serde_json::to_value(&training).unwrap();
        changed["confirmed_at_ms"] = serde_json::json!(training.confirmed_at_ms + 1);
        assert_eq!(join(&changed).0, 403, "a changed receipt is refused");
        let (status, body) = join(&serde_json::to_value(&training).unwrap());
        assert_eq!(status, 200, "join: {body}");
        println!("joined as tester {}", body["tester"]);
        let token = body["token"].as_str().unwrap();
        let res = agent.delete(format!("{TESTER_URL}/v1/me")).header("Authorization", format!("Bearer {token}")).call().unwrap();
        assert!(res.status().is_success(), "leave: {}", res.status());

        account::sign_out();
    }
}
