//! THIRD-PARTY-NOTICES.txt: the copyright notice and licence of every model, dictionary, font and
//! crate in Panoram made by others, which their licences ask to travel with every copy. It's
//! made by `scripts/third-party-notices.mjs` from `cargo metadata` and `notices/components.json`,
//! built into the program (compressed by build.rs), and written to Panoram's data folder at start
//! whenever that copy differs, so every installed copy has it on disk, updates included:
//! %LOCALAPPDATA%\Panoram on Windows (Panoram.exe is one file, with nothing installed beside it),
//! ~/Library/Application Support/Panoram on macOS (the app also carries it in
//! Contents/Resources), and ~/.local/share/Panoram on Linux (install.sh puts it there too).

use std::path::PathBuf;

/// The file's name, in the data folder (items.rs keeps it).
pub const FILE: &str = "THIRD-PARTY-NOTICES.txt";

/// The notices, as built into this copy.
pub fn text() -> String {
    use std::io::Read;
    let mut s = String::new();
    flate2::read::ZlibDecoder::new(&include_bytes!(concat!(env!("OUT_DIR"), "/third-party-notices.txt.z"))[..])
        .read_to_string(&mut s)
        .expect("the notices built into Panoram");
    s
}

fn path() -> PathBuf {
    crate::config::app_dir().join(FILE)
}

/// Writes the notices to the data folder when the copy there is missing or differs.
pub fn keep() {
    let text = text();
    let path = path();
    if std::fs::read(&path).is_ok_and(|on_disk| on_disk == text.as_bytes()) {
        return;
    }
    let tmp = path.with_extension("txt.new");
    let written = std::fs::create_dir_all(crate::config::app_dir()).and_then(|_| std::fs::write(&tmp, &text)).and_then(|_| std::fs::rename(&tmp, &path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        crate::logs::append("note", &format!("couldn't write {FILE}: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::collections::{BTreeSet, HashMap};
    use std::path::Path;

    const ROOT: &str = env!("CARGO_MANIFEST_DIR");

    #[test]
    fn built_in_text_is_the_file() {
        let file = std::fs::read_to_string(Path::new(ROOT).join(FILE)).unwrap().replace("\r\n", "\n");
        assert_eq!(text(), file, "build.rs compresses the file as it is");
        assert!(text().starts_with("THIRD-PARTY NOTICES"));
    }

    #[test]
    fn written_to_the_data_folder_once() {
        keep();
        assert_eq!(std::fs::read_to_string(path()).unwrap(), text());
        std::fs::write(path(), "old").unwrap();
        keep();
        assert_eq!(std::fs::read_to_string(path()).unwrap(), text(), "a stale copy is replaced");
        assert!(crate::items::PANORAM_OWNS.contains(&FILE), "items.rs keeps it");
    }

    /// The target `cargo metadata` resolves for: this computer's.
    fn host_target() -> &'static str {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "aarch64") => "aarch64-pc-windows-msvc",
            ("windows", _) => "x86_64-pc-windows-msvc",
            ("macos", "aarch64") => "aarch64-apple-darwin",
            ("macos", _) => "x86_64-apple-darwin",
            (_, "aarch64") => "aarch64-unknown-linux-gnu",
            _ => "x86_64-unknown-linux-gnu",
        }
    }

    /// Every crate built into Panoram here (normal dependencies of the workspace's members), as
    /// "name version", the way the notices list them.
    fn shipped_crates() -> BTreeSet<String> {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let run = |offline: bool| {
            let mut c = std::process::Command::new(&cargo);
            c.args(["metadata", "--format-version", "1", "--locked", "--filter-platform", host_target()]).current_dir(ROOT);
            if offline {
                c.arg("--offline");
            }
            c.output().ok().filter(|o| o.status.success())
        };
        let out = run(true).or_else(|| run(false)).expect("cargo metadata");
        let m: Value = serde_json::from_slice(&out.stdout).unwrap();
        let name: HashMap<&str, String> = m["packages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].as_str().unwrap(), format!("{} {}", p["name"].as_str().unwrap(), p["version"].as_str().unwrap())))
            .collect();
        let deps: HashMap<&str, Vec<&str>> = m["resolve"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                let normal = n["deps"].as_array().unwrap().iter().filter(|d| d["dep_kinds"].as_array().unwrap().iter().any(|k| k["kind"].is_null()));
                (n["id"].as_str().unwrap(), normal.map(|d| d["pkg"].as_str().unwrap()).collect())
            })
            .collect();
        let members: Vec<&str> = m["workspace_members"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        let mut seen = BTreeSet::new();
        let mut stack = members.clone();
        while let Some(id) = stack.pop() {
            if seen.insert(id) {
                stack.extend(deps[id].iter().copied());
            }
        }
        seen.into_iter().filter(|id| !members.contains(id)).map(|id| name[id].clone()).collect()
    }

    /// Fails when a crate is added or updated without the notices being made again.
    #[test]
    fn every_crate_has_an_entry() {
        let text = text();
        let listed: BTreeSet<&str> = text.lines().filter(|l| !l.starts_with(' ')).collect();
        let missing: Vec<String> = shipped_crates().into_iter().filter(|c| !listed.contains(c.as_str())).collect();
        assert!(missing.is_empty(), "THIRD-PARTY-NOTICES.txt has no entry for {missing:?}: run `node scripts/third-party-notices.mjs`");
    }

    /// Every model, sound and font file in assets/ and every model download address in the code is
    /// in notices/components.json: credited there, or listed as Projord's own.
    #[test]
    fn every_model_has_an_entry() {
        let data: Value = serde_json::from_str(include_str!("../notices/components.json")).unwrap();
        let ships: Vec<String> = ["components", "projord"]
            .iter()
            .flat_map(|k| data[k].as_array().unwrap().iter())
            .flat_map(|c| c["ships"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()))
            .collect();
        let covered = |what: &str| ships.iter().any(|s| what == s || what.strip_prefix(s.as_str()).is_some_and(|rest| rest.starts_with(['/', '-'])));
        let mut missing = vec![];

        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        walk(&Path::new(ROOT).join("assets"), &mut files);
        walk(&Path::new(ROOT).join("src"), &mut files);
        for f in &files {
            let rel = f.strip_prefix(ROOT).unwrap().to_string_lossy().replace('\\', "/");
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
            if rel.starts_with("assets/") && ["bin", "ttf", "otf", "onnx", "gguf", "safetensors", "flac", "wav"].contains(&ext) && !covered(&rel) {
                missing.push(rel.clone());
            }
            if ext != "rs" {
                continue;
            }
            for line in std::fs::read_to_string(f).unwrap().lines() {
                let t = line.trim();
                let address = if t.contains("const ") && t.contains(": &str = \"https://") {
                    t.split('"').nth(1)
                } else {
                    t.split("source: \"").nth(1).and_then(|r| r.split('"').next())
                };
                let Some(url) = address else { continue };
                if (url.starts_with("https://builds.projord.com/models") || url.starts_with("https://huggingface.co/")) && !covered(url) {
                    missing.push(format!("{url} ({rel})"));
                }
            }
        }
        assert!(missing.is_empty(), "add these to notices/components.json, then run `node scripts/third-party-notices.mjs`: {missing:?}");
    }
}
