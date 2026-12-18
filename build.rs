// Embeds the Panoram icon and version info into the Windows executable, and builds the overlay
// Panoram loads into full-screen games (overlay-hook/), which Panoram.exe carries inside it.
fn main() {
    println!("cargo:rerun-if-changed=assets/panoram.ico");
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
