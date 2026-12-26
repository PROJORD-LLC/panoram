// Builds SVT-AV1's encoder from its source as a static library, and src/shim.c over it.
//
// The source is SVT-AV1's release tag, fetched with git and checked against its commit (a hash of
// the whole tree), with Panoram's changes in patches/ applied in name order, then built with CMake
// in Release. Both are kept in the target folder (svt-av1-<commit>-<patches' hash>-<target>), so
// other profiles and later builds reuse them, and a changed patch builds afresh. On x86 its
// hand-written vector code needs NASM: on Windows a pinned copy is fetched and checked by hash;
// on macOS and Linux it comes from the system (brew install nasm, apt install nasm).
// SVT_AV1_SRC=<folder> builds from a local copy instead (a fork being tuned), unchecked and as it is
// (no patches applied).
use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = "https://gitlab.com/AOMediaCodec/SVT-AV1.git";
const TAG: &str = "v4.3.0";
const COMMIT: &str = "e3d63405f9ba8219913a7276c2c47d10e5d022fe";
const NASM_URL: &str = "https://www.nasm.us/pub/nasm/releasebuilds/3.01/win64/nasm-3.01-win64.zip";
const NASM_SHA256: &str = "e0ba5157007abc7b1a65118a96657a961ddf55f7e3f632ee035366dfce039ca4";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/shim.c");
    println!("cargo:rerun-if-changed=patches");
    println!("cargo:rerun-if-env-changed=SVT_AV1_SRC");
    let target = std::env::var("TARGET").unwrap();
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // OUT_DIR is <target>[/<triple>]/<profile>/build/<crate>-<hash>/out: the cache sits beside
    // the profiles, so every profile shares one build.
    let cache = out.ancestors().nth(4).unwrap().to_path_buf();

    let (src, lib_dir) = match std::env::var_os("SVT_AV1_SRC") {
        Some(local) => {
            let src = PathBuf::from(local);
            let build = out.join("svt-av1-build");
            (src.clone(), build_svt(&src, &build, &target, &cache))
        }
        None => {
            let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
            let patches = patches(&manifest.join("patches"));
            let name = format!("svt-av1-{}-{}-{target}", &COMMIT[..12], patches_hash(&patches));
            let root = cache.join(&name);
            let done = root.join("built");
            if !done.exists() {
                // Built in a folder of its own and renamed when whole, so two builds at once
                // (other worktrees) never use a half-built one.
                let part = cache.join(format!("{name}.part-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&part);
                std::fs::create_dir_all(&part).unwrap();
                fetch(&part.join("src"));
                for p in &patches {
                    run(Command::new("git").arg("-C").arg(part.join("src")).args(["apply", "--whitespace=nowarn"]).arg(p), &format!("applying {}", p.display()));
                }
                build_svt(&part.join("src"), &part.join("build"), &target, &cache);
                std::fs::write(part.join("built"), COMMIT).unwrap();
                if std::fs::rename(&part, &root).is_err() {
                    // Another build finished first: its copy is used.
                    let _ = std::fs::remove_dir_all(&part);
                }
            }
            (root.join("src"), lib_folder(&root.join("src")))
        }
    };

    cc::Build::new().file("src/shim.c").include(src.join("Source/API")).warnings(false).compile("panoav1");
    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    println!("cargo:rustc-link-lib=static=SvtAv1Enc");
    if !target.contains("windows") && !target.contains("apple") {
        println!("cargo:rustc-link-lib=m");
        println!("cargo:rustc-link-lib=pthread");
    }
}

fn run(cmd: &mut Command, what: &str) {
    let status = cmd.status().unwrap_or_else(|e| panic!("{what}: could not run {:?}: {e}", cmd.get_program()));
    assert!(status.success(), "{what} failed ({status})");
}

/// Panoram's changes to SVT-AV1 (patches/*.patch), in name order.
fn patches(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "patch")).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// The first 8 hex digits of a hash over the patches' names and bytes (line endings as LF, so a
/// checkout that writes CRLF names the same build).
fn patches_hash(patches: &[PathBuf]) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for p in patches {
        h.update(p.file_name().unwrap().to_string_lossy().as_bytes());
        h.update([0]);
        let bytes: Vec<u8> = std::fs::read(p).unwrap().into_iter().filter(|&b| b != b'\r').collect();
        h.update(&bytes);
        h.update([0]);
    }
    format!("{:x}", h.finalize())[..8].to_string()
}

/// SVT-AV1's tagged source, checked against the pinned commit. Checked out with LF line endings
/// whatever git's settings, so the patches apply everywhere.
fn fetch(src: &Path) {
    run(
        Command::new("git")
            .args(["-c", "advice.detachedHead=false", "-c", "core.autocrlf=false", "-c", "core.eol=lf"])
            .args(["clone", "--quiet", "--depth", "1", "--branch", TAG, REPO])
            .arg(src),
        "fetching SVT-AV1",
    );
    let head = Command::new("git").arg("-C").arg(src).args(["rev-parse", "HEAD"]).output().expect("reading SVT-AV1's commit");
    let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
    assert_eq!(head, COMMIT, "SVT-AV1 {TAG} isn't the pinned commit");
}

/// Where the build put libSvtAv1Enc.a or SvtAv1Enc.lib: SVT-AV1 writes it under its source, in
/// Bin/Release (Bin/Release/Release with Visual Studio's generator).
fn lib_folder(src: &Path) -> PathBuf {
    let bin = src.join("Bin").join("Release");
    for dir in [bin.join("Release"), bin.clone()] {
        if ["SvtAv1Enc.lib", "libSvtAv1Enc.a"].iter().any(|f| dir.join(f).exists()) {
            return dir;
        }
    }
    panic!("SVT-AV1's library isn't in {}", bin.display());
}

fn build_svt(src: &Path, build: &Path, target: &str, cache: &Path) -> PathBuf {
    std::fs::create_dir_all(build).unwrap();
    let cmake = find_cmake();
    let x86 = target.starts_with("x86_64") || target.starts_with("i686");
    let mut cfg = Command::new(&cmake);
    cfg.arg("-S").arg(src).arg("-B").arg(build);
    cfg.args([
        "-DCMAKE_BUILD_TYPE=Release",
        "-DBUILD_SHARED_LIBS=OFF",
        "-DBUILD_APPS=OFF",
        "-DBUILD_TESTING=OFF",
        // Rust links the objects itself: no link-time-optimised objects it can't read.
        "-DSVT_AV1_LTO=OFF",
        "-DCMAKE_POSITION_INDEPENDENT_CODE=ON",
        "-DEXCLUDE_HASH=ON",
    ]);
    if target.contains("windows") {
        cfg.args(["-A", if target.starts_with("aarch64") { "ARM64" } else { "x64" }]);
    }
    if target.contains("apple") {
        // The Intel build is made on Apple silicon too: CMake is told which one this is.
        let arch = if x86 { "x86_64" } else { "arm64" };
        cfg.arg(format!("-DCMAKE_OSX_ARCHITECTURES={arch}"));
        cfg.arg(format!("-DCMAKE_SYSTEM_PROCESSOR={arch}"));
        if let Ok(v) = std::env::var("MACOSX_DEPLOYMENT_TARGET") {
            cfg.arg(format!("-DCMAKE_OSX_DEPLOYMENT_TARGET={v}"));
        }
    }
    if x86 {
        cfg.arg(format!("-DCMAKE_ASM_NASM_COMPILER={}", find_nasm(target, cache).display()));
    }
    run(&mut cfg, "configuring SVT-AV1");
    let jobs = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).to_string();
    run(Command::new(&cmake).arg("--build").arg(build).args(["--config", "Release", "--parallel", &jobs]), "building SVT-AV1");
    lib_folder(src)
}

/// CMake: on the PATH, or the copy Visual Studio carries.
fn find_cmake() -> PathBuf {
    if let Some(p) = std::env::var_os("CMAKE") {
        return PathBuf::from(p);
    }
    if Command::new("cmake").arg("--version").output().is_ok_and(|o| o.status.success()) {
        return PathBuf::from("cmake");
    }
    #[cfg(windows)]
    for install in visual_studio_installs() {
        let p = install.join(r"Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe");
        if p.exists() {
            return p;
        }
    }
    panic!("building SVT-AV1 needs CMake: install it, or Visual Studio's C++ CMake tools");
}

#[cfg(windows)]
fn visual_studio_installs() -> Vec<PathBuf> {
    let vswhere = PathBuf::from(std::env::var("ProgramFiles(x86)").unwrap_or(r"C:\Program Files (x86)".into()))
        .join(r"Microsoft Visual Studio\Installer\vswhere.exe");
    let Ok(o) = Command::new(vswhere).args(["-all", "-products", "*", "-property", "installationPath"]).output() else { return vec![] };
    String::from_utf8_lossy(&o.stdout).lines().map(|l| PathBuf::from(l.trim())).filter(|p| p.exists()).collect()
}

/// NASM for SVT-AV1's x86 code: NASM=<path>, the PATH, or on Windows a pinned copy fetched once.
fn find_nasm(target: &str, cache: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("NASM") {
        return PathBuf::from(p);
    }
    if Command::new("nasm").arg("-v").output().is_ok_and(|o| o.status.success()) {
        return PathBuf::from("nasm");
    }
    assert!(target.contains("windows"), "building SVT-AV1 for {target} needs NASM: brew install nasm, or apt install nasm");
    use sha2::{Digest, Sha256};
    let dir = cache.join("nasm-3.01");
    let exe = dir.join("nasm-3.01").join("nasm.exe");
    if !exe.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("nasm.zip");
        run(Command::new("curl.exe").args(["-sSfL", "-o"]).arg(&zip).arg(NASM_URL), "downloading NASM");
        let sum = format!("{:x}", Sha256::digest(std::fs::read(&zip).unwrap()));
        assert_eq!(sum, NASM_SHA256, "NASM doesn't match its pinned hash");
        // Windows' tar reads zips.
        run(Command::new("tar.exe").arg("-xf").arg(&zip).arg("-C").arg(&dir), "unpacking NASM");
    }
    exe
}
