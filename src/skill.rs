//! Learned skills: models trained in the cloud (training/) on Training Program recordings of a
//! program, which play it by themselves. Panoram downloads the one for the program in front when
//! there is one, and when the AI hands the game over (the autoplay tool) the model plays on this
//! computer, many times a second, with no AI calls, until the user says stop.
//!
//! A skill is a manifest (key names, frame and square size, pace, mouse movement sizes) followed by
//! an ONNX graph of one step (the trainer's model.export): a ResNet-18 turns the newest frame, and
//! a sharp square of the window around the pointer (or its middle), into features, and a small
//! network decides from those and the earlier frames' features, which Panoram keeps.
//!
//! Panoram's own engine runs it (neural/): on the graphics card through wgpu (about 2 ms a step),
//! or on the processor when there's no graphics card it can use (about 35 ms). A developer build
//! with the `reference-runtime` feature also carries ONNX Runtime, to check the engine against it
//! (`Panoram --skill-compare <model>`).
//!
//! A skill drives the game's keys and mouse, so Panoram runs only one signed by Projord's offline
//! skill key: the tester service sends the signature beside the model (x-panoram-skill-signature,
//! made by projord-ai/training/sign_skill.mjs on the owner's computer), it's kept next to the model
//! (model.sig), and it's checked every time a skill is used. The trainer's upload credentials
//! can't make one.
//!
//! Serials, as for the other models (updates.rs): sign_skill.mjs writes a `serial` into the
//! file's own manifest, one higher with every file it signs for that program, and the signature
//! covers it with the rest of the file. Panoram keeps the highest serial it has taken for each
//! skill (skills/<program>/serials.json) and refuses a file with a lower one, so an older signed
//! skill can't be served again. A signed file can also name serials as `revoked`: from then on
//! Panoram refuses them, kept in the same record. A signed file marked `withdrawn` carries no model
//! at all: it revokes, and the skill here is removed. Files signed before serials count as 0 until
//! the next one is signed.
//!
//! While it plays, a skill holds still whenever its window reads as a checkout, payment, mail or
//! chat window (screen_guard's `player_blocked`, as for the fast player), each new click goes
//! through `door::fast_press_ok` and each new key through `door::fast_key_press_ok` (the same,
//! and never into a password field).

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The kind of network this Panoram runs (the trainer's model.ARCH).
const ARCH: u32 = 3;
/// Check for a newer model at most this often.
const CHECK_EVERY: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, Deserialize)]
pub struct Manifest {
    pub arch: u32,
    pub program: String,
    pub version: u32,
    pub keys: Vec<String>,
    pub buttons: Vec<String>,
    pub move_edges: Vec<f32>,
    /// The movement each bin stands for (one more than the edges); the middle of its edges if absent.
    #[serde(default)]
    pub move_values: Vec<f32>,
    /// The detail square each frame comes with.
    pub detail: DetailSpec,
    /// Movement in the data is per this many milliseconds.
    pub move_per_ms: f32,
    pub frames: usize,
    pub width: u32,
    pub height: u32,
    /// The usual time between frames in the recordings it learned from.
    pub step_ms: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DetailSpec {
    /// Pixels a side.
    pub size: u32,
    /// Share of the window's height it covers.
    pub share: f64,
}

/// The program name as the trainer files it: lowercase ASCII words joined by "-".
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let t: String = out.trim_matches('-').chars().take(40).collect();
    let t = t.trim_end_matches('-').to_string();
    if t.is_empty() {
        "app".into()
    } else {
        t
    }
}

fn folder(slug: &str) -> Option<PathBuf> {
    Some(crate::config::app_dir().join("skills").join(slug))
}

/// How a skill file starts (the trainer's model.MAGIC).
const MAGIC: &[u8] = b"PANORAM-ONNX1\n";

/// A skill file's manifest and its ONNX graph, if it's a kind this Panoram runs.
fn split(bytes: &[u8]) -> Result<(Manifest, &[u8])> {
    let rest = bytes.strip_prefix(MAGIC).ok_or_else(|| anyhow!("made for another version of Panoram"))?;
    let n = u32::from_le_bytes(rest.get(..4).ok_or_else(|| anyhow!("not a model file"))?.try_into()?) as usize;
    let m: Manifest = serde_json::from_slice(rest.get(4..4 + n).ok_or_else(|| anyhow!("not a model file"))?)?;
    if m.arch != ARCH {
        bail!("made for another version of Panoram");
    }
    Ok((m, &rest[4 + n..]))
}

fn manifest(bytes: &[u8]) -> Result<Manifest> {
    Ok(split(bytes)?.0)
}

/// Projord's public keys for skills (Ed25519), by key id. The private halves never leave the
/// owner's computer (docs/keys.md). Made with projord-ai/training/sign_skill.mjs.
pub(crate) const SKILL_KEYS: &[(&str, &str)] = &[("s1", "m2gDbSXzM77CoFZE9BFoap6GYVHX54qzB1yenfOYAYY=")];

/// What a skill's signature signs: the program and the model file's fingerprint.
/// projord-ai/training/sign_skill.mjs is the same.
fn signed_text(slug: &str, model: &[u8]) -> String {
    use sha2::Digest as _;
    let hash = crate::fetch::hex(&sha2::Sha256::digest(model));
    format!("panoram-skill-v1|{slug}|{hash}")
}

/// Whether `signature` ("<key id>:<base64>") is one of `keys`' signature of this program's model.
fn signed_with(keys: &[(&str, &str)], slug: &str, model: &[u8], signature: &str) -> bool {
    let Some((kid, sig)) = signature.trim().split_once(':') else { return false };
    keys.iter().any(|(id, public)| *id == kid && crate::sign::verify(&signed_text(slug, model), sig, public))
}

/// What sign_skill.mjs adds to a skill file's manifest: its place in that program's line of
/// signed files. Read from any skill file ("PANORAM-<kind>\n", the manifest's length, the manifest).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
struct Head {
    /// Higher with every file signed for the program; 0 for files signed before serials.
    #[serde(default)]
    serial: u64,
    /// Serials of this program Panoram must never use again.
    #[serde(default)]
    revoked: Vec<u64>,
    /// No model: the file only revokes, and the skill here is removed.
    #[serde(default)]
    withdrawn: bool,
}

/// A skill file's [`Head`], whatever kind of skill it is.
fn head(bytes: &[u8]) -> Result<Head> {
    let rest = bytes.strip_prefix(b"PANORAM-").ok_or_else(|| anyhow!("not a model file"))?;
    let nl = rest.iter().take(32).position(|b| *b == b'\n').ok_or_else(|| anyhow!("not a model file"))?;
    let rest = &rest[nl + 1..];
    let n = u32::from_le_bytes(rest.get(..4).ok_or_else(|| anyhow!("not a model file"))?.try_into()?) as usize;
    Ok(serde_json::from_slice(rest.get(4..4 + n).ok_or_else(|| anyhow!("not a model file"))?)?)
}

/// What this computer has taken for one skill: the highest serial and the serials revoked.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
struct Serials {
    highest: u64,
    revoked: Vec<u64>,
}

/// The most revoked serials kept for one skill.
const MAX_REVOKED: usize = 1000;

/// Whether a signed file with this head may be used after what was taken (`seen`), and the record
/// after taking it. Err says why it's refused.
fn admit(head: &Head, seen: &Serials) -> Result<Serials> {
    if seen.revoked.contains(&head.serial) || head.revoked.contains(&head.serial) {
        bail!("serial {} was revoked", head.serial);
    }
    if head.serial < seen.highest {
        bail!("serial {} is older than {}, taken already", head.serial, seen.highest);
    }
    let mut revoked: Vec<u64> = seen.revoked.iter().chain(&head.revoked).copied().collect();
    revoked.sort_unstable();
    revoked.dedup();
    if revoked.len() > MAX_REVOKED {
        revoked.drain(..revoked.len() - MAX_REVOKED);
    }
    Ok(Serials { highest: head.serial.max(seen.highest), revoked })
}

/// Checks a skill file and its signature against `keys` and what was taken (`seen`): its head and
/// the record after taking it. Err says why it's refused.
fn check_file(keys: &[(&str, &str)], slug: &str, model: &[u8], signature: &str, seen: &Serials) -> Result<(Head, Serials)> {
    if !signed_with(keys, slug, model, signature) {
        bail!("it isn't signed by Projord");
    }
    let h = head(model)?;
    let next = admit(&h, seen)?;
    if !h.withdrawn {
        manifest(model)?;
    }
    Ok((h, next))
}

fn serials_path(slug: &str) -> Option<PathBuf> {
    Some(folder(slug)?.join("serials.json"))
}

/// What this computer has taken for a skill; nothing yet when there's no record.
fn serials(slug: &str) -> Serials {
    serials_path(slug).and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// This path's record for a skill (highest serial, revoked serials): seeds the update path's
/// first check of it (updates.rs `skill`).
pub(crate) fn old_serials(slug: &str) -> (u64, Vec<u64>) {
    let s = serials(slug);
    (s.highest, s.revoked)
}

fn save_serials(slug: &str, s: &Serials) -> Result<()> {
    let path = serials_path(slug).ok_or_else(|| anyhow!("no data folder"))?;
    std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
    let part = path.with_extension("part");
    std::fs::write(&part, serde_json::to_vec(s)?)?;
    std::fs::rename(&part, &path)?;
    Ok(())
}

/// Whether the skill file at `path` may run: Projord's signature (model.sig beside it), a model
/// this Panoram runs, and a serial that isn't revoked or older than one taken.
fn trusted(slug: &str, path: &std::path::Path) -> bool {
    let (Ok(model), Ok(sig)) = (std::fs::read(path), std::fs::read_to_string(path.with_file_name("model.sig"))) else { return false };
    match check_file(SKILL_KEYS, slug, &model, &sig, &serials(slug)) {
        Ok((h, _)) => !h.withdrawn,
        Err(e) => {
            crate::logs::append("skill", &format!("{slug}: the skill here can't run: {e:#}"));
            false
        }
    }
}

/// Last check per program: when, and the file it found (None: there's no skill).
static CHECKED: Mutex<Vec<(String, Instant, Option<PathBuf>)>> = Mutex::new(Vec::new());

/// The skill file for a program, downloading it or a newer version when there is one. Panoram's
/// one update path comes first (updates.rs, builds.projord.com/updates/skills/); while it has
/// nothing for the program, the tester service's copy, as before. Uses the copy already here if
/// neither can be reached.
pub fn fetch(slug: &str) -> Option<PathBuf> {
    if let Ok(c) = CHECKED.lock() {
        if let Some((_, at, found)) = c.iter().find(|(s, ..)| s == slug) {
            if at.elapsed() < CHECK_EVERY {
                return found.clone();
            }
        }
    }
    let found = match crate::updates::skill(slug) {
        crate::updates::Found::File(path) => Some(path),
        crate::updates::Found::Withdrawn => {
            // Withdrawn by Projord: the old path's copy goes too, and nothing runs.
            if let Some(dir) = folder(slug) {
                for f in ["model.bin", "model.sig", "etag"] {
                    let _ = std::fs::remove_file(dir.join(f));
                }
            }
            None
        }
        crate::updates::Found::Nothing => download(slug)
            .unwrap_or_else(|e| {
                crate::logs::append("skill", &format!("{slug}: {e:#}"));
                let path = folder(slug)?.join("model.bin");
                path.exists().then_some(path)
            })
            .filter(|p| trusted(slug, p)),
    };
    if let Ok(mut c) = CHECKED.lock() {
        c.retain(|(s, ..)| s != slug);
        c.push((slug.to_string(), Instant::now(), found.clone()));
    }
    found
}

fn download(slug: &str) -> Result<Option<PathBuf>> {
    let dir = folder(slug).ok_or_else(|| anyhow!("no data folder"))?;
    let path = dir.join("model.bin");
    let tag_path = dir.join("etag");
    let tag = std::fs::read_to_string(&tag_path).ok().filter(|_| path.exists());
    let url = format!("{}/v1/skills/{slug}", crate::tester::SERVICE);
    crate::gate::check(&url)?;
    let mut req = crate::llm::timed(crate::llm::agent().get(url), Duration::from_secs(300));
    if let Some(t) = &tag {
        req = req.header("if-none-match", t.trim());
    }
    let mut res = req.call()?;
    match res.status().as_u16() {
        304 => Ok(Some(path)),
        404 => Ok(None),
        200 => {
            let etag = res.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_string);
            let sig = res.headers().get("x-panoram-skill-signature").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
            let body = res.body_mut().with_config().limit(512 * 1024 * 1024).read_to_vec()?;
            let (h, next) = check_file(SKILL_KEYS, slug, &body, &sig, &serials(slug))
                .map_err(|e| anyhow!("refused the new model ({e:#}); keeping the one here, if any"))?;
            std::fs::create_dir_all(&dir)?;
            if h.withdrawn {
                // Projord withdrew this skill: the record keeps what it revokes, and the copy here goes.
                save_serials(slug, &next)?;
                for f in ["model.bin", "model.sig", "etag"] {
                    let _ = std::fs::remove_file(dir.join(f));
                }
                crate::logs::append("skill", &format!("{slug}: withdrawn by Projord (serial {})", h.serial));
                return Ok(None);
            }
            let part = dir.join("model.part");
            std::fs::write(&part, &body)?;
            // The signature file is replaced first: a file left half-swapped fails its signature
            // check and doesn't run, rather than running unchecked.
            std::fs::write(dir.join("model.sig"), &sig)?;
            std::fs::rename(&part, &path)?;
            save_serials(slug, &next)?;
            if let Some(e) = etag {
                std::fs::write(&tag_path, e)?;
            }
            Ok(Some(path))
        }
        s => bail!("the service answered {s}"),
    }
}

/// What the model does this step.
#[derive(Debug, Default, PartialEq)]
pub struct Step {
    pub keys: Vec<String>,
    pub buttons: Vec<String>,
    /// Mouse movement in the recordings' units, per `move_per_ms`.
    pub dx: f32,
    pub dy: f32,
    /// -1 (toward the user), 0 or 1.
    pub wheel: i32,
}

/// Features the network keeps for each frame: the frame's, its square's, and where the square was.
const PER_FRAME: usize = 2 * 512 + 2;

/// The network, run by Panoram's engine (neural/): on the graphics card, else the processor.
pub struct Net {
    pub manifest: Manifest,
    engine: crate::neural::Engine,
    /// The earlier frames' rows, oldest first.
    history: Vec<Vec<f32>>,
}

impl Net {
    pub fn load(path: &std::path::Path) -> Result<Net> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let (manifest, graph) = split(&bytes)?;
        let engine = crate::neural::Engine::load(graph)?;
        crate::logs::append("skill", &format!("{} v{} runs on the {}", manifest.program, manifest.version, engine.describe()));
        Ok(Net { manifest, engine, history: Vec::new() })
    }

    /// Where the network runs, for the log.
    pub fn describe(&self) -> String {
        self.engine.describe()
    }

    /// Forget earlier frames (after a pause): the next frame starts a new stack.
    pub fn reset(&mut self) {
        self.history.clear();
    }

    /// A picture (h x w x 3 bytes) as the network takes it: (1, 3, h, w), 0-1.
    /// Runs one step with `past` as the earlier frames' rows; the decisions and this frame's row.
    fn run(&mut self, rgb: &[u8], square: &[u8], has: f32, at: [f32; 2], past: &[Vec<f32>], cursor: [f32; 2]) -> Result<(Vec<Vec<f32>>, Vec<f32>)> {
        // The pictures go to the engine as their bytes: on the graphics card they're sent as they
        // are and turned into the network's numbers there.
        let flat: Vec<f32> = past.iter().flatten().copied().collect();
        let mut out = self.engine.run_pictures(&[("frame", rgb), ("square", square)], &[("has", &[has]), ("where", &at), ("past", &flat), ("cursor", &cursor)])?;
        let mut take = |name: &str| out.remove(name).ok_or_else(|| anyhow!("the model has no {name} output"));
        let heads = vec![take("keys")?, take("buttons")?, take("dx")?, take("dy")?, take("wheel")?];
        Ok((heads, take("row")?))
    }

    /// One step: `rgb` is the newest frame (width x height x 3), `square` its detail square
    /// (size x size x 3) and where its center was (0-1 in the window), `cursor` where the cursor
    /// is in the window (0-1), if it's showing.
    pub fn step(&mut self, rgb: &[u8], square: Option<(&[u8], [f64; 2])>, cursor: Option<[f64; 2]>) -> Result<Step> {
        let m = self.manifest.clone();
        let (w, h, s) = (m.width as usize, m.height as usize, m.detail.size as usize);
        if rgb.len() != w * h * 3 {
            bail!("frame is {} bytes, not {w}x{h}", rgb.len());
        }
        // Without a square, its features are zeros and its place -1, as for older recordings.
        let blank = vec![0u8; s * s * 3];
        let (sq, has, at) = match square {
            Some((px, at)) if px.len() == s * s * 3 => (px, 1.0, [at[0] as f32, at[1] as f32]),
            Some((px, _)) => bail!("square is {} bytes, not {s}x{s}", px.len()),
            None => (&blank[..], 0.0, [-1.0, -1.0]),
        };
        let c = cursor.map(|c| [c[0] as f32, c[1] as f32]).unwrap_or([-1.0, -1.0]);
        let keep = m.frames.saturating_sub(1);
        // Before there are enough frames, the first one stands in for the older ones, as in
        // training: its row is found first, then the step runs with it in every earlier place.
        if self.history.is_empty() {
            let (_, row) = self.run(rgb, sq, has, at, &vec![vec![0.0; PER_FRAME]; keep], c)?;
            self.history = vec![row; keep];
        }
        let past = self.history.clone();
        let (heads, row) = self.run(rgb, sq, has, at, &past, c)?;
        if keep > 0 {
            self.history.remove(0);
            self.history.push(row);
        }
        let on = |v: &[f32], names: &[String]| v.iter().zip(names).filter(|(x, _)| **x > 0.0).map(|(_, n)| n.clone()).collect();
        let pick = |v: &[f32]| v.iter().enumerate().fold((0, f32::MIN), |b, (i, x)| if *x > b.1 { (i, *x) } else { b }).0;
        let center = |bin: usize| match m.move_values.get(bin) {
            Some(v) if m.move_values.len() == m.move_edges.len() + 1 => *v,
            _ => move_value(&m.move_edges, bin),
        };
        Ok(Step {
            keys: on(&heads[0], &m.keys),
            buttons: on(&heads[1], &m.buttons),
            dx: center(pick(&heads[2])),
            dy: center(pick(&heads[3])),
            wheel: pick(&heads[4]) as i32 - 1,
        })
    }
}

/// ONNX Runtime with DirectML, only in a developer build with the `reference-runtime` feature: what
/// Panoram's engine is checked against (`Panoram --skill-compare <model>`).
#[cfg(all(windows, feature = "reference-runtime"))]
mod reference {
    use anyhow::{anyhow, Result};
    use std::collections::HashMap;

    mod runtime {
        use anyhow::{anyhow, Result};
        use std::sync::OnceLock;

        const VERSION: &str = "1.24.4-directml-1.15.4";
        static FILES: [(&str, &[u8]); 3] = [
            ("DirectML.dll", include_bytes!(concat!(env!("OUT_DIR"), "/DirectML.dll"))),
            ("onnxruntime_providers_shared.dll", include_bytes!(concat!(env!("OUT_DIR"), "/onnxruntime_providers_shared.dll"))),
            ("onnxruntime.dll", include_bytes!(concat!(env!("OUT_DIR"), "/onnxruntime.dll"))),
        ];
        static ENV: OnceLock<std::result::Result<ort::environment::Environment, String>> = OnceLock::new();

        pub fn env() -> Result<&'static ort::environment::Environment> {
            ENV.get_or_init(|| load().map_err(|e| format!("{e:#}"))).as_ref().map_err(|e| anyhow!("ONNX Runtime: {e}"))
        }

        fn load() -> Result<ort::environment::Environment> {
            let dir = crate::config::app_dir().join("onnxruntime").join(VERSION);
            std::fs::create_dir_all(&dir)?;
            for (name, bytes) in FILES {
                let path = dir.join(name);
                if std::fs::metadata(&path).map(|m| m.len() != bytes.len() as u64).unwrap_or(true) {
                    let part = dir.join(format!("{name}.part"));
                    std::fs::write(&part, bytes)?;
                    std::fs::rename(&part, &path)?;
                }
                // Loaded by full path first, so onnxruntime.dll finds DirectML.dll already loaded
                // rather than whichever one Windows would find on its own.
                if name != "onnxruntime.dll" {
                    let wide: Vec<u16> = path.as_os_str().encode_wide_nul();
                    if unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide.as_ptr()) }.is_null() {
                        return Err(anyhow!("couldn't load {name}"));
                    }
                }
            }
            let env = ort::init_from(dir.join("onnxruntime.dll"))?.with_name("panoram").build()?;
            Ok(env)
        }

        trait WideNul {
            fn encode_wide_nul(&self) -> Vec<u16>;
        }

        impl WideNul for std::ffi::OsStr {
            fn encode_wide_nul(&self) -> Vec<u16> {
                use std::os::windows::ffi::OsStrExt;
                self.encode_wide().chain(Some(0)).collect()
            }
        }
    }

    pub struct Ort {
        session: ort::session::Session,
    }

    impl Ort {
        pub fn load(graph: &[u8]) -> Result<Ort> {
            let fail = |e: ort::Error<ort::session::builder::SessionBuilder>| anyhow!("{e}");
            let session = ort::session::Session::builder(runtime::env()?)?
                // DirectML needs these two off; the processor is used if DirectML can't start.
                .with_memory_pattern(false)
                .map_err(fail)?
                .with_parallel_execution(false)
                .map_err(fail)?
                .with_execution_providers([ort::ep::DirectML::default().build()])
                .map_err(fail)?
                .commit_from_memory(graph)?;
            Ok(Ort { session })
        }

        /// Runs the network on numbers as they are.
        pub fn raw(&mut self, inputs: &[(String, Vec<usize>, Vec<f32>)]) -> Result<HashMap<String, Vec<f32>>> {
            let t = |name: &str| -> Result<ort::value::Tensor<f32>> {
                let (_, shape, v) = inputs.iter().find(|i| i.0 == name).ok_or_else(|| anyhow!("no input {name}"))?;
                Ok(ort::value::Tensor::from_array((shape.iter().map(|&d| d as i64).collect::<Vec<i64>>(), v.clone()))?)
            };
            let outputs = self.session.run(ort::inputs![
                "frame" => t("frame")?,
                "square" => t("square")?,
                "has" => t("has")?,
                "where" => t("where")?,
                "past" => t("past")?,
                "cursor" => t("cursor")?,
            ])?;
            let mut out = HashMap::new();
            for name in ["keys", "buttons", "dx", "dy", "wheel", "row"] {
                out.insert(name.to_string(), outputs[name].try_extract_tensor::<f32>()?.1.to_vec());
            }
            Ok(out)
        }
    }
}

/// For checking a model against the trainer: runs it on raw frames (n x height x width x 3
/// bytes, cursor at the center) and prints each step's decision as JSON, then the time per step.
/// With `<frames>.detail` next to it (n x size x size x 3 bytes), each frame gets its square, at
/// the center.
pub fn check(model: &str, frames: &str) -> Result<String> {
    let mut net = Net::load(std::path::Path::new(model))?;
    let (w, h) = (net.manifest.width as usize, net.manifest.height as usize);
    let s = net.manifest.detail.size as usize;
    let raw = std::fs::read(frames)?;
    let squares = std::fs::read(format!("{frames}.detail")).ok();
    let mut out = String::new();
    let n = raw.len() / (w * h * 3);
    let mut started = Instant::now();
    for (i, f) in raw.chunks_exact(w * h * 3).enumerate() {
        let square = squares.as_ref().and_then(|q| q.get(i * s * s * 3..(i + 1) * s * s * 3)).map(|q| (q, [0.5, 0.5]));
        let s = net.step(f, square, Some([0.5, 0.5]))?;
        out.push_str(&serde_json::json!({ "keys": s.keys, "buttons": s.buttons, "dx": s.dx, "dy": s.dy, "wheel": s.wheel }).to_string());
        out.push('\n');
        if i == 0 {
            started = Instant::now(); // the first step also sets things up
        }
    }
    out.push_str(&format!("{:.2} ms a step over {} steps", started.elapsed().as_secs_f64() * 1000.0 / n.saturating_sub(1).max(1) as f64, n.saturating_sub(1)));
    Ok(out)
}

/// Checks Panoram's own engine (neural/) against ONNX Runtime on a skill file (`Panoram
/// --skill-compare <model>`): operation by operation on the graphics card against the processor,
/// the outputs against ONNX Runtime, and the time a run takes on each.
pub fn compare(model: &str) -> Result<String> {
    use std::fmt::Write;
    let bytes = std::fs::read(model).with_context(|| format!("reading {model}"))?;
    let (_, graph) = split(&bytes)?;
    let t = Instant::now();
    let mut engine = crate::neural::Engine::load(graph)?;
    let mut out = format!("Panoram's engine: {} (ready in {:.0} ms)\n", engine.describe(), t.elapsed().as_secs_f64() * 1000.0);
    // Inputs in the ranges the network sees: pictures as bytes (as Panoram sends them), places
    // 0-1, earlier rows as features.
    let mut pictures: Vec<(String, Vec<u8>)> = vec![];
    let mut inputs: Vec<(String, Vec<usize>, Vec<f32>)> = vec![];
    for (i, (name, shape)) in engine.inputs().into_iter().enumerate() {
        let n = shape.iter().product();
        let v = match name.as_str() {
            "frame" | "square" => {
                let b: Vec<u8> = crate::neural::sample(n, 100 + i as u64, 0.0, 255.99).into_iter().map(|v| v as u8).collect();
                let v = engine.planes(&name, &b)?;
                pictures.push((name.clone(), b));
                v
            }
            "has" => vec![1.0; n],
            "past" => crate::neural::sample(n, 100 + i as u64, 0.0, 2.0),
            _ => crate::neural::sample(n, 100 + i as u64, 0.0, 1.0),
        };
        inputs.push((name, shape, v));
    }
    let named: Vec<(&str, &[f32])> = inputs.iter().map(|(n, _, v)| (n.as_str(), v.as_slice())).collect();
    let pics: Vec<(&str, &[u8])> = pictures.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let rest: Vec<(&str, &[f32])> = named.iter().filter(|(n, _)| !pics.iter().any(|(p, _)| p == n)).copied().collect();
    let layers = engine.layer_by_layer(&named)?;
    let worst = layers.iter().map(|l| l.2).fold(0f32, f32::max);
    writeln!(out, "{} operations; largest difference from the processor after any one: {worst:.2e}", layers.len())?;
    for (name, n, d) in layers.iter().filter(|l| l.2 > 1e-4) {
        writeln!(out, "  {name} ({n} numbers): {d:.2e}")?;
    }
    let cpu = engine.run_cpu(&named)?;
    let ours = engine.run_pictures(&pics, &rest)?;
    let time = |f: &mut dyn FnMut() -> Result<()>, n: usize| -> Result<(f64, f64)> {
        f()?;
        let mut v = vec![];
        for _ in 0..n {
            let t = Instant::now();
            f()?;
            v.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        v.sort_by(f64::total_cmp);
        Ok((v.iter().sum::<f64>() / n as f64, v[n * 9 / 10]))
    };
    let (avg, p90) = time(&mut || engine.run_pictures(&pics, &rest).map(|_| ()), 200)?;
    writeln!(out, "Panoram's engine: {avg:.2} ms a run average, {p90:.2} ms p90")?;
    let (avg, _) = time(&mut || engine.run_cpu(&named).map(|_| ()), 10)?;
    writeln!(out, "Panoram's engine on the processor (when there's no graphics card): {avg:.1} ms a run")?;
    match engine.profile(&named) {
        Ok(rows) => {
            let total: f64 = rows.iter().map(|r| r.1).sum();
            writeln!(out, "time on the card: {total:.2} ms; slowest operations:")?;
            let all = std::env::var("PANORAM_PROFILE_ALL").is_ok();
            for (name, ms) in rows.iter().take(if all { usize::MAX } else { 12 }) {
                writeln!(out, "  {ms:>6.3} ms  {name}")?;
            }
        }
        Err(e) => writeln!(out, "(no timing per operation: {e:#})")?,
    }
    #[cfg(all(windows, feature = "reference-runtime"))]
    {
        let mut net = reference::Ort::load(graph)?;
        let reference = net.raw(&inputs)?;
        for (name, want) in &reference {
            writeln!(
                out,
                "  {name:<8} engine vs ONNX Runtime {:.2e}, processor vs ONNX Runtime {:.2e}",
                crate::neural::max_diff(want, &ours[name]),
                crate::neural::max_diff(want, &cpu[name])
            )?;
        }
        let (avg, p90) = time(&mut || net.raw(&inputs).map(|_| ()), 200)?;
        writeln!(out, "ONNX Runtime + DirectML: {avg:.2} ms a run average, {p90:.2} ms p90")?;
    }
    #[cfg(not(all(windows, feature = "reference-runtime")))]
    for (name, want) in &cpu {
        writeln!(out, "  {name:<8} graphics card vs processor {:.2e}", crate::neural::max_diff(want, &ours[name]))?;
    }
    Ok(out)
}

/// Where a step's time goes, on live pictures of the screen (`Panoram --skill-bench <model>
/// [seconds]`): capturing (the screen's picture reaching this program), shrinking it and cutting
/// the square on the processor, and the network itself (from the pictures' bytes).
/// Put something that moves (a game, a video) on the main screen while it runs.
#[cfg(windows)]
pub fn bench(model: &str, secs: f64) -> Result<String> {
    use crate::recorder::Grabber;
    let mut net = Net::load(std::path::Path::new(model))?;
    let m = net.manifest.clone();
    let mon = xcap::Monitor::all()?.into_iter().next().ok_or_else(|| anyhow!("no screen"))?;
    let rect = (mon.x()?, mon.y()?, mon.width()?, mon.height()?);
    let mut grabber = Grabber::at(240);
    let (mut grab, mut shrink, mut square, mut network) = (vec![], vec![], vec![], vec![]);
    let (mut stale, mut started) = (0, Instant::now());
    let mut first = true;
    while started.elapsed().as_secs_f64() < secs {
        let t = Instant::now();
        let Some((rgb, (sq, at), _)) = grabber.grab_detail(rect, m.width, m.height, [0.5, 0.5], m.detail.share, m.detail.size) else {
            bail!("couldn't capture the screen");
        };
        let took_grab = t.elapsed();
        if !grabber.fresh() {
            stale += 1;
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let full = grabber.full().ok_or_else(|| anyhow!("no full picture"))?.clone();
        let t = Instant::now();
        let _ = crate::recorder::shrink(&full, m.width, m.height);
        let took_shrink = t.elapsed();
        let t = Instant::now();
        let _ = crate::recorder::square(&full, [0.5, 0.5], m.detail.share, m.detail.size);
        let took_square = t.elapsed();
        let t = Instant::now();
        net.step(&rgb, Some((&sq, at)), Some([0.5, 0.5]))?;
        let took_step = t.elapsed();
        if first {
            // The first step also sets things up.
            first = false;
            started = Instant::now();
            continue;
        }
        grab.push(took_grab);
        shrink.push(took_shrink);
        square.push(took_square);
        network.push(took_step);
    }
    let line = |name: &str, v: &mut Vec<Duration>| {
        v.sort();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let avg = v.iter().map(|d| ms(*d)).sum::<f64>() / v.len().max(1) as f64;
        let p90 = v.get(v.len() * 9 / 10).map(|d| ms(*d)).unwrap_or(0.0);
        format!("{name:<44} {avg:>7.2} ms average, {p90:>7.2} ms p90\n")
    };
    let mut out = format!(
        "{} new pictures of a {}x{} screen in {secs:.0} s ({stale} grabs found nothing new); network {}x{} + {}x{} square, {} frames\n",
        grab.len(), rect.2, rect.3, m.width, m.height, m.detail.size, m.detail.size, m.frames
    );
    out.push_str(&line("capture, shrink and square (whole grab)", &mut grab));
    out.push_str(&line("  of which shrinking on the processor", &mut shrink));
    out.push_str(&line("  of which the square on the processor", &mut square));
    out.push_str(&line(&format!("the network, pictures in ({})", net.describe()), &mut network));
    Ok(out)
}

#[cfg(not(windows))]
pub fn bench(_model: &str, _secs: f64) -> Result<String> {
    bail!("the live benchmark captures the screen the Windows way; use --skill-compare here")
}


/// A typical movement for a bin: the middle of its edges (the outer bins go half as far again).
fn move_value(edges: &[f32], bin: usize) -> f32 {
    let n = edges.len();
    match bin {
        0 => edges[0] * 1.5,
        b if b >= n => edges[n - 1] * 1.5,
        b => {
            let (lo, hi) = (edges[b - 1], edges[b]);
            if lo < 0.0 && hi > 0.0 {
                0.0
            } else {
                (lo + hi) / 2.0
            }
        }
    }
}

/// The program in front, by its display name ("Terraria"), not counting Panoram or the desktop.
/// Windows only; None elsewhere.
pub fn front_program() -> Option<String> {
    #[cfg(windows)]
    {
        let name = imp::front_program()?;
        const NOT_APPS: &[&str] = &[
            "windows explorer", "file explorer", "explorer", "program manager", "search", "start", "task switching",
            "windows shell experience host", "shellexperiencehost", "searchhost", "startmenuexperiencehost", "task manager",
            "lockapp", "panoram",
        ];
        (!NOT_APPS.contains(&name.trim().to_lowercase().as_str())).then_some(name)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// The program in front, its display name and whether Panoram has a learned skill for it.
pub fn for_front() -> Option<(String, PathBuf)> {
    let name = imp::front_program()?;
    let path = fetch(&slug(&name))?;
    Some((name, path))
}

/// While the learned model plays: what the user asked Pano to do. The Training Program marks
/// what it records meanwhile, so the trainer never learns from the model's own presses.
static PLAYING: Mutex<Option<String>> = Mutex::new(None);
/// The last time the model stopped because the user took over: when, and what it had been asked.
static TAKEN_OVER: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// What the learned model was asked to do, while it plays.
pub fn playing() -> Option<String> {
    PLAYING.lock().ok().and_then(|p| p.clone())
}

/// The goal the model had, if the user took over from it within `within`.
pub fn taken_over(within: Duration) -> Option<String> {
    let t = TAKEN_OVER.lock().ok()?;
    t.as_ref().filter(|(at, _)| at.elapsed() < within).map(|(_, g)| g.clone())
}

/// Marks projord-game's play (game.rs) the same way as a skill's, while it lives: the Training
/// Program leaves out what it presses, and a takeover is remembered with its instruction.
pub(crate) struct Marked(String);

impl Marked {
    pub(crate) fn new(goal: &str) -> Marked {
        if let Ok(mut p) = PLAYING.lock() {
            *p = Some(goal.to_string());
        }
        Marked(goal.to_string())
    }
}

impl Drop for Marked {
    fn drop(&mut self) {
        if let Ok(mut p) = PLAYING.lock() {
            *p = None;
        }
        if crate::takeover::taking_over() {
            if let Ok(mut t) = TAKEN_OVER.lock() {
                *t = Some((Instant::now(), self.0.clone()));
            }
        }
    }
}

/// Plays the program in front with its skill until `cancel` is set or the game leaves the front.
/// Keys and buttons are let go whenever it pauses (a checkout or chat window) and when it stops. `goal` is what the user asked.
pub fn play(path: &std::path::Path, goal: &str, cancel: &std::sync::atomic::AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<()> {
    // The game keeps the card awake: no keep-awake pulses meanwhile.
    let _playing = crate::neural::awake::Playing::start();
    if let Ok(mut p) = PLAYING.lock() {
        *p = Some(goal.to_string());
    }
    // What it presses is its own (actor.rs): the skill's folder is named after the program.
    let program = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let acting = crate::actor::acting(crate::actor::for_skill(&program));
    if let Some(t) = crate::actor::running_task() {
        crate::actor::note_task_actor(t, &crate::actor::for_skill(&program));
    }
    let out = imp::play(path, cancel, ui);
    drop(acting);
    if let Ok(mut p) = PLAYING.lock() {
        *p = None;
    }
    if crate::takeover::taking_over() {
        if let Ok(mut t) = TAKEN_OVER.lock() {
            *t = Some((Instant::now(), goal.to_string()));
        }
    }
    out
}

/// Keys a learned model may hold, whatever its signed manifest lists: never the Windows (or
/// Command) key, and nothing unnamed. A model can't ask, so these never reach the computer from it.
pub(crate) fn key_allowed(name: &str) -> bool {
    let n = name.to_lowercase().replace(['-', ' '], "_");
    !n.starts_with("vk")
        && !matches!(n.as_str(), "super" | "super_l" | "super_r" | "win" | "windows" | "meta" | "cmd" | "command" | "lwin" | "rwin")
}

/// Keys held together that close or switch away from the window (Alt+F4, Ctrl+F4, Alt+Tab,
/// Alt+Esc, Ctrl+Alt+Delete): the key that would finish the shortcut is dropped, so the modifier
/// alone stays held. Ctrl+W and Ctrl+Q stay: games crouch and walk with them, and play stops when
/// the window in front changes.
pub(crate) fn drop_window_shortcuts(keys: &mut std::collections::HashSet<String>) {
    let held = |k: &[&str], keys: &std::collections::HashSet<String>| k.iter().any(|x| keys.contains(*x));
    let alt = held(&["alt", "alt_l", "alt_r", "option"], keys);
    let ctrl = held(&["ctrl", "control", "control_l", "control_r", "ctl"], keys);
    if alt {
        for k in ["f4", "tab", "escape", "esc"] {
            keys.remove(k);
        }
    }
    if ctrl {
        keys.remove("f4");
        if alt {
            keys.remove("delete");
            keys.remove("del");
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::recorder::{app_name, client_rect, cursor_in, exe_path, title, Grabber};
    use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    pub fn front_program() -> Option<String> {
        let h = unsafe { GetForegroundWindow() };
        if h.is_null() {
            return None;
        }
        let pid = std::process::id();
        let mut owner = 0u32;
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, &mut owner) };
        if owner == pid {
            return None;
        }
        let name = app_name(exe_path(h).as_deref(), &title(h));
        (!name.trim().is_empty()).then_some(name)
    }

    fn key(name: &str) -> Option<Key> {
        // Never the Windows key or anything unnamed.
        if !super::key_allowed(name) {
            return None;
        }
        let one = match name {
            "capslock" => "caps_lock",
            other => other,
        };
        crate::hands::parse_combo(one).ok().filter(|k| k.len() == 1).map(|k| k[0])
    }

    fn button(name: &str) -> Option<Button> {
        Some(match name {
            "left" => Button::Left,
            "right" => Button::Right,
            "middle" => Button::Middle,
            "back" => Button::Back,
            "forward" => Button::Forward,
            _ => return None,
        })
    }

    struct Held {
        keys: HashSet<String>,
        buttons: HashSet<String>,
    }

    impl Held {
        fn apply(&mut self, enigo: &mut Enigo, keys: &[String], buttons: &[String]) {
            let mut want: HashSet<String> = keys.iter().filter(|k| key(k).is_some()).cloned().collect();
            super::drop_window_shortcuts(&mut want);
            for k in self.keys.difference(&want) {
                let _ = enigo.key(key(k).unwrap(), Direction::Release);
            }
            // A new key goes down only where the door lets a model press (door::fast_key_press_ok):
            // never into a password field, nor where a click would buy or send. Keys already held
            // stay held; a refused one is tried again at a later step.
            let pressing = want.difference(&self.keys).next().is_some();
            let ok = !pressing || crate::door::fast_key_press_ok(enigo.location().ok());
            let mut kept = self.keys.intersection(&want).cloned().collect::<HashSet<String>>();
            for k in want.difference(&self.keys) {
                if ok {
                    let _ = enigo.key(key(k).unwrap(), Direction::Press);
                    kept.insert(k.clone());
                }
            }
            self.keys = kept;
            let want: HashSet<String> = buttons.iter().filter(|b| button(b).is_some()).cloned().collect();
            for b in self.buttons.difference(&want) {
                let _ = enigo.button(button(b).unwrap(), Direction::Release);
            }
            // A new press only where nothing needs a request, such as a game's shop button
            // (screen_guard.rs): the learned model can't ask, so that press is skipped.
            let pressing = want.difference(&self.buttons).next().is_some();
            let ok = !pressing || enigo.location().ok().is_none_or(crate::door::fast_press_ok);
            let mut kept = self.buttons.intersection(&want).cloned().collect::<HashSet<String>>();
            for b in want.difference(&self.buttons) {
                if ok {
                    let _ = enigo.button(button(b).unwrap(), Direction::Press);
                    kept.insert(b.clone());
                }
            }
            self.buttons = kept;
        }

        fn release(&mut self, enigo: &mut Enigo) {
            self.apply(enigo, &[], &[]);
        }
    }

    pub fn play(path: &std::path::Path, cancel: &AtomicBool, ui: &crate::ui_state::UiHandle) -> Result<()> {
        if !crate::input_gate::allowed() {
            return Err(anyhow!("the keyboard and mouse aren't used under tests"));
        }
        // Checked again right before it drives the keys: a model only plays with Projord's signature.
        let program = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default();
        if !super::trusted(program, path) {
            bail!("this learned model isn't signed by Projord, or Projord revoked it");
        }
        let mut net = Net::load(path)?;
        let m = net.manifest.clone();
        let target = unsafe { GetForegroundWindow() };
        let mut enigo = Enigo::new(&crate::actor::enigo_settings()).map_err(|e| anyhow!("can't use the keyboard and mouse: {e}"))?;
        let mut held = Held { keys: HashSet::new(), buttons: HashSet::new() };
        // Pictures as fast as the screen gives them, so each step sees the newest.
        let mut grabber = Grabber::at(240);
        // As often as the model learned to act (the trainer picks this per program).
        let step = Duration::from_millis(m.step_ms.clamp(5, 250));
        ui.log(format!("Learned model: {} v{}, a step every {} ms", m.program, m.version, step.as_millis()));
        let (mut steps, mut slow, mut last) = (0u64, 0u64, Instant::now());
        let mut paused = false;
        // The window's title as last judged, and whether it reads as a checkout, payment, mail or
        // chat window (a browser game's tab can turn into one). Judged again only when it changes.
        let mut judged: Option<(String, bool)> = None;
        while !cancel.load(Ordering::Relaxed) {
            let started = Instant::now();
            let front = unsafe { GetForegroundWindow() } == target;
            let rect = if front { client_rect(target) } else { None };
            let careful = front && {
                let t = title(target);
                if judged.as_ref().is_none_or(|(was, _)| *was != t) {
                    let window = format!("{} \u{2014} {t}", app_name(exe_path(target).as_deref(), &t));
                    judged = Some((t, crate::screen_guard::player_blocked(&window).is_some()));
                }
                judged.as_ref().is_some_and(|(_, b)| *b)
            };
            if !front {
                // The game left the front: play ends at once, so no key reaches another window
                // (owner, Dec 28, 2026). The keys are let go after the loop.
                ui.status("Stopped: the game left the front");
                break;
            }
            let Some(rect) = rect.filter(|_| !careful) else {
                // Its window now reads as a checkout or a chat: let go of everything and wait.
                if !paused {
                    held.release(&mut enigo);
                    net.reset();
                    paused = true;
                    ui.status("Paused: this window could buy or send · stop me anytime");
                }
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            if paused {
                paused = false;
                ui.status("Playing with the learned model · stop me anytime");
            }
            let pointer = cursor_in(rect);
            let center = pointer.unwrap_or([0.5, 0.5]);
            let Some((rgb, (square, at), _)) = grabber.grab_detail(rect, m.width, m.height, center, m.detail.share, m.detail.size) else {
                std::thread::sleep(step);
                continue;
            };
            // A failed step lets go of every key and button before giving up, so nothing stays
            // pressed into the next task.
            let s = match net.step(&rgb, Some((&square, at)), pointer) {
                Ok(s) => s,
                Err(e) => {
                    held.release(&mut enigo);
                    return Err(e);
                }
            };
            held.apply(&mut enigo, &s.keys, &s.buttons);
            // Movement is learned per `move_per_ms`; scaled to the time this step really took.
            let k = last.elapsed().as_millis().clamp(10, 500) as f32 / m.move_per_ms;
            last = Instant::now();
            let (dx, dy) = ((s.dx * k).round() as i32, (s.dy * k).round() as i32);
            if dx != 0 || dy != 0 {
                let _ = enigo.move_mouse(dx, dy, Coordinate::Rel);
            }
            if s.wheel != 0 {
                // The recordings count a wheel turn toward the user as negative.
                let _ = enigo.scroll(-s.wheel, Axis::Vertical);
            }
            steps += 1;
            let took = started.elapsed();
            if took > step {
                slow += 1;
            } else {
                std::thread::sleep(step - took);
            }
        }
        held.release(&mut enigo);
        ui.log(format!("Learned model stopped after {steps} steps ({slow} slower than {} ms)", step.as_millis()));
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn front_program() -> Option<String> {
        None
    }

    pub fn play(_: &std::path::Path, _: &std::sync::atomic::AtomicBool, _: &crate::ui_state::UiHandle) -> Result<()> {
        bail!("learned models only play on Windows for now")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_learned_model_never_holds_the_windows_key_or_closes_the_window() {
        for k in ["win", "Super", "meta", "cmd", "command", "vk_5b"] {
            assert!(!key_allowed(k), "{k}");
        }
        for k in ["w", "a", "space", "shift", "ctrl", "alt"] {
            assert!(key_allowed(k), "{k}");
        }
        let set = |ks: &[&str]| ks.iter().map(|k| k.to_string()).collect::<std::collections::HashSet<String>>();
        for (held, gone) in [(&["alt", "f4"][..], "f4"), (&["ctrl", "f4"][..], "f4"), (&["alt", "tab"][..], "tab"),
                             (&["alt", "esc"][..], "esc"), (&["ctrl", "alt", "delete"][..], "delete")] {
            let mut ks = set(held);
            drop_window_shortcuts(&mut ks);
            assert!(!ks.contains(gone), "{held:?}");
        }
        // Ordinary play is left alone: W to walk, Shift to run, Ctrl to crouch while walking.
        let mut ks = set(&["w", "shift", "space", "ctrl"]);
        drop_window_shortcuts(&mut ks);
        assert_eq!(ks, set(&["w", "shift", "space", "ctrl"]));
        let mut ks = set(&["escape"]);
        drop_window_shortcuts(&mut ks);
        assert!(ks.contains("escape"));
    }

    #[test]
    fn only_skills_signed_by_projord_run() {
        use ring::signature::Ed25519KeyPair;
        let rng = ring::rand::SystemRandom::new();
        let pair = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
        let public = crate::sign::public_b64(&pair);
        let keys = [("s1", public.as_str())];
        let model = b"PANORAM-ONNX1\nmodel bytes";
        let sig = format!("s1:{}", crate::sign::sign(&pair, &signed_text("terraria", model)));
        assert!(signed_with(&keys, "terraria", model, &sig));
        assert!(!signed_with(&keys, "terraria", b"PANORAM-ONNX1\nchanged", &sig), "another model");
        assert!(!signed_with(&keys, "minecraft", model, &sig), "another program");
        assert!(!signed_with(&keys, "terraria", model, &sig.replacen("s1", "s2", 1)), "another key id");
        assert!(!signed_with(&keys, "terraria", model, ""), "unsigned");
        assert!(!signed_with(&[], "terraria", model, &sig), "no keys: nothing runs");
        // projord-ai/training/sign_skill.mjs signs the same text.
        assert_eq!(signed_text("t", b"abc"), "panoram-skill-v1|t|ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    /// A skill file as the trainer writes it, with sign_skill.mjs's fields in its manifest.
    fn skill_file(extra: serde_json::Value) -> Vec<u8> {
        let mut m = serde_json::json!({
            "arch": ARCH, "program": "terraria", "version": 4, "keys": ["w"], "buttons": ["left"],
            "move_edges": [0.0], "detail": {"size": 96, "share": 0.25}, "move_per_ms": 16.0,
            "frames": 4, "width": 224, "height": 128, "step_ms": 50,
        });
        m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let body = serde_json::to_vec(&m).unwrap();
        [MAGIC, &(body.len() as u32).to_le_bytes(), &body, b"onnx graph"].concat()
    }

    #[test]
    fn older_or_revoked_skills_never_run_again() {
        use ring::signature::Ed25519KeyPair;
        let rng = ring::rand::SystemRandom::new();
        let pair = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&rng).unwrap().as_ref()).unwrap();
        let public = crate::sign::public_b64(&pair);
        let keys = [("s1", public.as_str())];
        let sign = |f: &[u8]| format!("s1:{}", crate::sign::sign(&pair, &signed_text("terraria", f)));
        let none = Serials::default();

        // Files signed before serials count as 0, and run while nothing newer was taken.
        let old = skill_file(serde_json::json!({}));
        let (h, seen) = check_file(&keys, "terraria", &old, &sign(&old), &none).unwrap();
        assert_eq!((h.serial, seen.highest), (0, 0));

        let five = skill_file(serde_json::json!({"serial": 5}));
        let (_, seen) = check_file(&keys, "terraria", &five, &sign(&five), &seen).unwrap();
        assert_eq!(seen, Serials { highest: 5, revoked: vec![] });
        // The same file again (the copy here, checked before each use) still runs.
        assert!(check_file(&keys, "terraria", &five, &sign(&five), &seen).is_ok());
        // An older signed file served again is refused, the pre-serial one too.
        let three = skill_file(serde_json::json!({"serial": 3}));
        assert!(check_file(&keys, "terraria", &three, &sign(&three), &seen).is_err());
        assert!(check_file(&keys, "terraria", &old, &sign(&old), &seen).is_err());
        // The serial is part of what's signed: changing it breaks the signature.
        let forged = skill_file(serde_json::json!({"serial": 9}));
        assert!(check_file(&keys, "terraria", &forged, &sign(&five), &seen).is_err());

        // A newer file revokes 5; from then on 5 is refused even after a later file forgets it.
        let six = skill_file(serde_json::json!({"serial": 6, "revoked": [5]}));
        let (_, seen) = check_file(&keys, "terraria", &six, &sign(&six), &seen).unwrap();
        assert_eq!(seen, Serials { highest: 6, revoked: vec![5] });
        assert!(admit(&Head { serial: 5, ..Default::default() }, &Serials { highest: 0, revoked: vec![5] }).is_err());
        // A file that revokes itself never runs.
        let self_revoked = skill_file(serde_json::json!({"serial": 7, "revoked": [7]}));
        assert!(check_file(&keys, "terraria", &self_revoked, &sign(&self_revoked), &seen).is_err());

        // A withdrawal carries no model: accepted, recorded, and it revokes 6.
        let body = br#"{"program":"terraria","serial":7,"revoked":[5,6],"withdrawn":true}"#;
        let withdrawal = [MAGIC, &(body.len() as u32).to_le_bytes(), &body[..]].concat();
        let (h, seen) = check_file(&keys, "terraria", &withdrawal, &sign(&withdrawal), &seen).unwrap();
        assert!(h.withdrawn);
        assert_eq!(seen, Serials { highest: 7, revoked: vec![5, 6] });
        assert!(check_file(&keys, "terraria", &six, &sign(&six), &seen).is_err());
        // Unsigned withdrawals count for nothing.
        assert!(check_file(&keys, "terraria", &withdrawal, "", &none).is_err());

        // projord-game's files have their own first line; the head reads the same.
        let game = [&b"PANORAM-GAME1\n"[..], &(body.len() as u32).to_le_bytes(), &body[..]].concat();
        assert_eq!(head(&game).unwrap().serial, 7);
    }

    #[test]
    fn slugs_match_the_trainer() {
        assert_eq!(slug("Terraria"), "terraria");
        assert_eq!(slug("  Hollow Knight: Silksong!"), "hollow-knight-silksong");
        assert_eq!(slug("日本"), "app");
    }

    #[test]
    fn movement_bins() {
        let e = [-64.0, -24.0, -8.0, -3.0, -0.5, 0.5, 3.0, 8.0, 24.0, 64.0];
        assert_eq!(move_value(&e, 5), 0.0);
        assert_eq!(move_value(&e, 0), -96.0);
        assert_eq!(move_value(&e, 10), 96.0);
        assert_eq!(move_value(&e, 6), 1.75);
    }
}
