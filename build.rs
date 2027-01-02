// Embeds the Panoram icon and version info into the Windows executable and builds the overlay
// Panoram loads into full-screen games (overlay-hook/), which Panoram.exe carries inside it. With
// the reference-runtime feature (developer builds only), also fetches ONNX Runtime with DirectML,
// which Panoram's own engine for learned models is checked against (src/skill.rs).
fn main() {
    println!("cargo:rerun-if-changed=assets/panoram.ico");
    build_facts();
    compress_fonts();
    compress_notices();
    list_descriptions();
    minify_embedded();
    own_models();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/panoram.ico")
            .set("ProductName", "Panoram")
            .set("FileDescription", "Panoram")
            .set("CompanyName", "PROJORD LLC")
            .set("LegalCopyright", &format!("Copyright (c) 2026-{} PROJORD LLC. MIT License.", build_year()));
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the app icon: {e}");
        }
        build_overlay();
        if std::env::var_os("CARGO_FEATURE_REFERENCE_RUNTIME").is_some() {
            fetch_onnxruntime();
        }
    }
}

/// Projord's own trained models that Panoram carries (local-router.bin only in tests: Panoram
/// downloads it as a signed model update, local_router.rs). They're kept in a private repo, not this
/// public one (assets/README.md): each is copied from assets/ into OUT_DIR when it's there, and
/// an empty file stands in when it isn't, which the code reads as "no model" and falls back.
/// Official builds set PANORAM_OFFICIAL=1 (release.yml), which makes a missing one an error.
const OWN_MODELS: [&str; 5] = ["setup.bin", "local-router.bin", "understand.bin", "turn-end.bin", "speaking.bin"];

fn own_models() {
    println!("cargo:rerun-if-env-changed=PANORAM_OFFICIAL");
    let official = std::env::var("PANORAM_OFFICIAL").is_ok_and(|v| v == "1");
    // A folder of this checkout's own: checkouts sharing a target folder share OUT_DIR too, and
    // one without the models must not empty another's (the code reads PANORAM_OWN_MODELS).
    let root = manifest_dir();
    let mut tag = 0u64;
    for b in root.to_string_lossy().bytes() {
        tag = tag.wrapping_mul(1_099_511_628_211) ^ b as u64;
    }
    let out = out_dir().join(format!("own-models-{tag:016x}"));
    std::fs::create_dir_all(&out).expect("making the models folder in OUT_DIR");
    println!("cargo:rustc-env=PANORAM_OWN_MODELS={}", out.display());
    let mut missing = vec![];
    for name in OWN_MODELS {
        let from = root.join("assets").join(name);
        let bytes = std::fs::read(&from).unwrap_or_default();
        if bytes.is_empty() {
            missing.push(name);
        } else {
            println!("cargo:rerun-if-changed=assets/{name}");
        }
        if std::fs::read(out.join(name)).ok().as_deref() != Some(&bytes[..]) {
            std::fs::write(out.join(name), &bytes).expect("writing a model to OUT_DIR");
        }
    }
    if !missing.is_empty() {
        // A missing file can't be watched (cargo would rerun this script on every build): the
        // folder is, so copying one in rebuilds.
        println!("cargo:rerun-if-changed=assets");
        let list = missing.join(", ");
        if official {
            panic!("an official build needs Projord's models in assets/: {list} missing (release.yml copies them from the private repo)");
        }
        println!("cargo:warning=built without Projord's models {list}: the features that use them fall back (assets/README.md)");
    }
}

/// The year of the build (UTC), for the copyright in the Windows file details.
fn build_year() -> i64 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    // Days since 1970-01-01 to a civil year (Howard Hinnant's civil_from_days).
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    yoe + era * 400 + i64::from(mp >= 10)
}

/// The open model's tool descriptions (descriptions/<tool>.json) and fact sentences about other
/// subjects (descriptions/subjects/<subject>.json) and lines the AI reads
/// (descriptions/messages/<message>.json), included for src/descriptions.rs.
fn list_descriptions() {
    println!("cargo:rerun-if-changed=descriptions");
    let dir = manifest_dir().join("descriptions");
    let mut s = String::new();
    for (name, dir) in [("FILES", dir.clone()), ("SUBJECT_FILES", dir.join("subjects")), ("MESSAGE_FILES", dir.join("messages"))] {
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect())
            .unwrap_or_default();
        files.sort();
        s.push_str(&format!("pub static {name}: &[(&str, &str)] = &[\n"));
        for p in &files {
            let tool = p.file_stem().unwrap_or_default().to_string_lossy();
            // Built in without the spaces between values (the same JSON).
            let text = std::fs::read_to_string(p).expect("reading a description");
            let small = out_dir().join(format!("{}-{tool}.json", name.to_lowercase()));
            std::fs::write(&small, minify_json(&text)).expect("writing a description");
            s.push_str(&format!("    ({tool:?}, include_str!({:?})),\n", small.to_string_lossy()));
        }
        s.push_str("];\n");
    }
    s.push_str(&code_now());
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("descriptions.rs"), s).expect("writing the descriptions list");
}

// The same code fingerprint src/descriptions.rs uses.
#[path = "src/descriptions/code.rs"]
mod code;

/// `CODE_NOW`: the fingerprint of the code behind every sentence the open model wrote (tools,
/// subjects, messages, looks, sounds), as that code is in this build, by its sources
/// (`code::sources_key`). Panoram uses a sentence only while the fingerprint it was written for is
/// this one (src/descriptions.rs `fresh`).
fn code_now() -> String {
    let root = manifest_dir();
    let read_json = |p: &std::path::Path| -> Option<serde_json::Value> { serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok() };
    let sources_of = |v: &serde_json::Value| -> Vec<(String, String)> {
        v["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["file"].as_str()?.to_string(), s["start"].as_str()?.to_string())))
            .collect()
    };
    let mut lists: Vec<Vec<(String, String)>> = Vec::new();
    let dir = root.join("descriptions");
    for d in [dir.clone(), dir.join("subjects"), dir.join("messages")] {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().extension().is_some_and(|x| x == "json") {
                lists.extend(read_json(&e.path()).map(|v| sources_of(&v)));
            }
        }
    }
    for f in ["assets/looks/facts.json", "assets/sounds/facts.json"] {
        if let Some(serde_json::Value::Object(m)) = read_json(&root.join(f)) {
            lists.extend(m.values().map(sources_of));
        }
    }
    let mut seen = std::collections::BTreeMap::new();
    let mut files = std::collections::BTreeSet::new();
    for l in lists.into_iter().filter(|l| !l.is_empty()) {
        files.extend(l.iter().map(|(f, _)| f.clone()));
        let sha = code::code_sha256(&l, |f| std::fs::read_to_string(root.join(f)).ok());
        if let Some(sha) = sha {
            seen.insert(code::sources_key(&l), sha);
        }
    }
    // Only files that exist: cargo reruns this script on every build for a missing one.
    for f in files.into_iter().filter(|f| root.join(f).is_file()) {
        println!("cargo:rerun-if-changed={f}");
    }
    let mut s = String::from("pub static CODE_NOW: &[(&str, &str)] = &[\n");
    for (key, sha) in seen {
        s.push_str(&format!("    ({key:?}, {sha:?}),\n"));
    }
    s.push_str("];\n");
    s
}

/// The crate being built, read when the script runs: a build script compiled for one checkout is
/// reused by others sharing the target folder, so `env!` would point at the first one.
fn manifest_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
}

fn out_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap())
}

/// Text built into Panoram, without what only people read: the JSON files without the spaces
/// between values, the shaders without comments and indentation. The program reads the same
/// values and the graphics card gets the same code; the files in the repo stay as they are.
fn minify_embedded() {
    let root = manifest_dir();
    for (from, to) in [
        ("assets/projord-look.json", "projord-look.json"),
        ("assets/looks/facts.json", "looks-facts.json"),
        ("assets/sounds/facts.json", "sounds-facts.json"),
        ("src/neural/speech.wgsl", "speech.wgsl"),
        ("src/neural/shaders.wgsl", "shaders.wgsl"),
    ] {
        println!("cargo:rerun-if-changed={from}");
        let text = std::fs::read_to_string(root.join(from)).unwrap_or_else(|e| panic!("reading {from}: {e}"));
        let small = if from.ends_with(".json") { minify_json(&text) } else { minify_wgsl(&text) };
        std::fs::write(out_dir().join(to), small).unwrap_or_else(|e| panic!("writing {to}: {e}"));
    }
}

/// JSON without whitespace outside strings: the same values.
fn minify_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let (mut in_string, mut escaped) = (false, false);
    for c in s.chars() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// WGSL without `//` comments, indentation and empty lines (WGSL has no strings, so `//` always
/// starts a comment): the same shader.
fn minify_wgsl(s: &str) -> String {
    assert!(!s.contains("/*"), "minify_wgsl handles only // comments");
    s.lines()
        .map(|l| l.split("//").next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// ONNX Runtime with DirectML, from Microsoft's NuGet packages, pinned and checked by hash. The
/// DLLs are kept in target/onnxruntime-<version> so later builds don't download them again, and
/// copied to OUT_DIR for src/skill.rs to include (reference-runtime builds only).
const ORT_VERSION: &str = "1.24.4";
const ORT_SHA256: &str = "57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681";
const DML_VERSION: &str = "1.15.4";
const DML_SHA256: &str = "4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9";

fn fetch_onnxruntime() {
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let cache = manifest.join("target").join(format!("onnxruntime-{ORT_VERSION}-directml-{DML_VERSION}"));
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let files = [
        ("microsoft.ml.onnxruntime.directml", ORT_VERSION, ORT_SHA256, "runtimes/win-x64/native/onnxruntime.dll"),
        ("microsoft.ml.onnxruntime.directml", ORT_VERSION, ORT_SHA256, "runtimes/win-x64/native/onnxruntime_providers_shared.dll"),
        ("microsoft.ai.directml", DML_VERSION, DML_SHA256, "bin/x64-win/DirectML.dll"),
    ];
    std::fs::create_dir_all(&cache).expect("making the ONNX Runtime cache folder");
    for (package, version, sha, entry) in files {
        let name = entry.rsplit('/').next().unwrap();
        let dll = cache.join(name);
        if !dll.exists() {
            let pkg = cache.join(format!("{package}.{version}.nupkg"));
            let ok = |p: &PathBuf| std::fs::read(p).map(|b| format!("{:x}", Sha256::digest(&b)) == sha).unwrap_or(false);
            if !ok(&pkg) {
                let url = format!("https://api.nuget.org/v3-flatcontainer/{package}/{version}/{package}.{version}.nupkg");
                let status = std::process::Command::new("curl.exe").args(["-sSfL", "-o"]).arg(&pkg).arg(&url).status();
                assert!(matches!(status, Ok(s) if s.success()), "downloading {url} failed: {status:?}");
                assert!(ok(&pkg), "{package} {version} doesn't match its pinned hash");
            }
            // A .nupkg is a zip; Windows' tar reads zips.
            let status = std::process::Command::new("tar.exe").arg("-xf").arg(&pkg).arg("-C").arg(&cache).arg(entry).status();
            assert!(matches!(status, Ok(s) if s.success()), "unpacking {entry} failed: {status:?}");
            std::fs::rename(cache.join(entry), &dll).expect("moving the DLL into the cache");
        }
        std::fs::copy(&dll, out.join(name)).expect("copying the DLL to OUT_DIR");
    }
}

/// Builds overlay-hook as a DLL (always optimized, in its own target folder so it doesn't wait on
/// this build) and copies it to OUT_DIR/panoram_overlay.dll for src/ingame.rs to include.
fn build_overlay() {
    use std::path::PathBuf;
    println!("cargo:rerun-if-changed=overlay-hook/src");
    println!("cargo:rerun-if-changed=overlay-hook/Cargo.toml");
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let dest = out.join("panoram_overlay.dll");
    let target = std::env::var("TARGET").unwrap();
    let target_dir = out.join("overlay-hook-target");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = std::process::Command::new(cargo)
        .args(["build", "--release", "--locked", "-p", "overlay-hook", "--lib", "--target", &target, "--target-dir"])
        .arg(&target_dir)
        // This build's own settings are for Panoram, not for the overlay.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET")
        .status();
    let built = target_dir.join(&target).join("release").join("overlay_hook.dll");
    match status {
        Ok(s) if s.success() && built.exists() => {
            std::fs::copy(&built, &dest).expect("copying the overlay DLL");
        }
        other => panic!("building overlay-hook failed: {other:?}"),
    }
}

/// What src/about.rs tells people about this copy, set here so it can't be wrong: the git commit
/// and its date, the day it was built (SOURCE_DATE_EPOCH when set, for repeatable builds), and the
/// versions of the main libraries from Cargo.lock. "unknown" when built outside a git checkout.
fn build_facts() {
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git").args(args).output().ok()?;
        let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && !s.is_empty()).then_some(s)
    };
    let commit = git(&["rev-parse", "--short=7", "HEAD"]);
    let commit_date = git(&["log", "-1", "--format=%cs"]);
    println!("cargo:rustc-env=PANORAM_COMMIT={}", commit.as_deref().unwrap_or("unknown"));
    println!("cargo:rustc-env=PANORAM_COMMIT_DATE={}", commit_date.as_deref().unwrap_or("unknown"));
    // Rebuild these when the commit changes: HEAD (a branch switch) and the branch's ref (a new
    // commit), or packed-refs when the ref is packed. Only files that exist, or cargo would run
    // this script on every build.
    if commit.is_some() {
        let mut watch = vec![git(&["rev-parse", "--git-path", "HEAD"])];
        if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
            watch.push(git(&["rev-parse", "--git-path", &r]));
        }
        watch.push(git(&["rev-parse", "--git-path", "packed-refs"]));
        for p in watch.into_iter().flatten() {
            if std::path::Path::new(&p).exists() {
                println!("cargo:rerun-if-changed={p}");
            }
        }
    }

    let secs = std::env::var("SOURCE_DATE_EPOCH")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or_else(|| {
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
        });
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    println!("cargo:rustc-env=PANORAM_BUILD_DATE={}", civil_date(secs / 86_400));

    // "eframe 0.38.0, wgpu 30.0.2": the window and drawing libraries, from Cargo.lock.
    println!("cargo:rerun-if-changed=Cargo.lock");
    let lock = std::fs::read_to_string("Cargo.lock").unwrap_or_default().replace("\r\n", "\n");
    let libs: Vec<String> = ["eframe", "wgpu"]
        .iter()
        .filter_map(|name| {
            let at = lock.find(&format!("\nname = \"{name}\"\nversion = \""))?;
            let rest = &lock[at..];
            let v = rest.split("version = \"").nth(1)?.split('"').next()?;
            Some(format!("{name} {v}"))
        })
        .collect();
    println!("cargo:rustc-env=PANORAM_LIBS={}", libs.join(", "));
}

/// Days since 1970-01-01 to "YYYY-MM-DD" (Howard Hinnant's civil_from_days).
fn civil_date(days: u64) -> String {
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The font Panoram embeds, compressed into OUT_DIR (fonts.rs unpacks it once): about half
/// the size in the program, for a millisecond or so at start.
/// THIRD-PARTY-NOTICES.txt, compressed, for notices.rs (made by scripts/third-party-notices.mjs).
/// Line ends are made \n, whatever the checkout's.
fn compress_notices() {
    use std::io::Write;
    println!("cargo:rerun-if-changed=THIRD-PARTY-NOTICES.txt");
    let text = std::fs::read_to_string(manifest_dir().join("THIRD-PARTY-NOTICES.txt")).expect("reading THIRD-PARTY-NOTICES.txt").replace("\r\n", "\n");
    let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::best());
    z.write_all(text.as_bytes()).expect("compressing the notices");
    std::fs::write(out_dir().join("third-party-notices.txt.z"), z.finish().expect("compressing the notices")).expect("writing the notices");
}

fn compress_fonts() {
    use std::io::Write;
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    for name in ["Inter-SemiBold.ttf", "NotoSansMath-maths.ttf"] {
        let src = format!("assets/fonts/{name}");
        println!("cargo:rerun-if-changed={src}");
        let data = std::fs::read(&src).expect("reading a font");
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::best());
        z.write_all(&data).expect("compressing a font");
        std::fs::write(out.join(format!("{name}.z")), z.finish().expect("compressing a font")).expect("writing a font");
    }
}
