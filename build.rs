// Embeds the Panoram icon and version info into the Windows executable and builds the overlay
// Panoram loads into full-screen games (overlay-hook/), which Panoram.exe carries inside it. With
// the reference-runtime feature (developer builds only), also fetches ONNX Runtime with DirectML,
// which Panoram's own engine for learned models is checked against (src/skill.rs).
fn main() {
    println!("cargo:rerun-if-changed=assets/panoram.ico");
    compress_fonts();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/panoram.ico")
            .set("ProductName", "Panoram")
            .set("FileDescription", "Panoram")
            .set("CompanyName", "PROJORD LLC")
            .set("LegalCopyright", "Copyright (c) 2026 PROJORD LLC. MIT License.");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the app icon: {e}");
        }
        build_overlay();
        if std::env::var_os("CARGO_FEATURE_REFERENCE_RUNTIME").is_some() {
            fetch_onnxruntime();
        }
    }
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

/// The fonts Panoram embeds, compressed into OUT_DIR (theme.rs unpacks each once): about half
/// the size in the program, for a millisecond or so at start.
fn compress_fonts() {
    use std::io::Write;
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    for name in ["Inter-Regular.ttf", "Inter-SemiBold.ttf"] {
        let src = format!("assets/fonts/{name}");
        println!("cargo:rerun-if-changed={src}");
        let data = std::fs::read(&src).expect("reading a font");
        let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::best());
        z.write_all(&data).expect("compressing a font");
        std::fs::write(out.join(format!("{name}.z")), z.finish().expect("compressing a font")).expect("writing a font");
    }
}
