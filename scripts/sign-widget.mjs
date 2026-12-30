// Signs a downloaded widget for Panoram's one update path (src/updates.rs WIDGETS) with Projord's
// widget-signing key. Runs in the publishing workflow (.github/workflows/widgets-publish.yml), which
// is the only place the key is.
//
//   node scripts/sign-widget.mjs sign --key-id w1 [--keys-from src/widgets/addon/manifest.rs] [--serial N] <folder>
//     <folder> holds manifest.json and the files it names (module, assets). Checks the manifest
//     (src/widgets/addon/manifest.rs verify), fills in each file's SHA-256 and writes manifest.json
//     back, then writes <folder>/update.json: the format 2 document Panoram reads, listing
//     manifest.json and every file it names with its size and SHA-256, signed over
//     "panoram-widget-v2\n" + the manifest's text. Its serial (and version) is one above the live
//     document's (builds.projord.com/updates/widgets/<name>.json), or --serial.
//
//   node scripts/sign-widget.mjs withdraw --key-id w1 [--keys-from ...] [--serial N] <name> <out.json>
//     Writes a signed withdrawal: Panoram removes the widget and never uses the live serial again.
//     Publishing a new version afterwards brings it back.
//
//   node scripts/sign-widget.mjs sign-data --key-id d1 [--keys-from src/updates.rs] [--min-panoram V] <name> <folder>
//     A data pack (src/packs.rs: a language's lines, the looks, the sounds) for the data group
//     (src/updates.rs DATA): every file in <folder> listed and signed over "panoram-data-v2\n",
//     with PROJORD_DATA_SIGNING_KEY, checked against DATA_KEYS.
//
//   --if-changed (sign, sign-data): when every file matches the live document's, writes nothing
//     and says "unchanged", so CI on main publishes only packs whose files changed.
//
// The key is read from the environment variable PROJORD_WIDGETS_SIGNING_KEY (the 32-byte Ed25519
// seed, base64), never from a file or an argument. It's made by projord-ops
// (npm run keys:apply -- --only widgets-signing), which puts it in GitHub's secrets and prints
// its public half for KEYS in manifest.rs. With --keys-from, the key's public half must be KEYS'
// entry for --key-id, or nothing is signed: Panoram would refuse it. Prints no secret.
import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { existsSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");
const GROUPS = {
  widgets: { domain: "panoram-widget-v2\n", env: "PROJORD_WIDGETS_SIGNING_KEY", keys: "KEYS", live: process.env.PANORAM_WIDGETS_LIVE || "https://builds.projord.com/updates/widgets" },
  data: { domain: "panoram-data-v2\n", env: "PROJORD_DATA_SIGNING_KEY", keys: "DATA_KEYS", live: process.env.PANORAM_DATA_LIVE || "https://builds.projord.com/updates/data" },
};
let GROUP = GROUPS.widgets;
const NAME = /^[a-z0-9][a-z0-9-]*$/;
const FILE = /^[a-z0-9_-][a-z0-9._-]{0,63}$/;
const VERSION = /^\d+\.\d+\.\d+$/;
const INPUTS = ["pointer", "voice", "saved", "assets", "data"];
const OUTPUTS = ["draw", "say", "sound", "move", "save", "schedule"];
const MOST_FILES = 64;

function key() {
  const b64 = process.env[GROUP.env] ?? "";
  const seed = Buffer.from(b64.trim(), "base64");
  if (seed.length !== 32) throw new Error(`${GROUP.env} isn't set to a 32-byte Ed25519 key (base64)`);
  const k = createPrivateKey({ key: Buffer.concat([PKCS8_PREFIX, seed]), format: "der", type: "pkcs8" });
  seed.fill(0);
  return k;
}

function publicB64(privateKey) {
  return createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
}

/** KEYS in manifest.rs or DATA_KEYS in updates.rs: [("w1", "<base64>"), ...]. */
function keysIn(rustFile) {
  const m = readFileSync(rustFile, "utf8").match(new RegExp(`pub const ${GROUP.keys}: &\\[\\(&str, &str\\)\\] = &\\[([^\\]]*)\\]`));
  if (!m) throw new Error(`no ${GROUP.keys} in ${rustFile}`);
  return Object.fromEntries([...m[1].matchAll(/\(\s*"([^"]+)"\s*,\s*"([A-Za-z0-9+/=]+)"\s*\)/g)].map((x) => [x[1], x[2]]));
}

function args(rest) {
  const opts = {};
  const files = [];
  for (let i = 0; i < rest.length; i++) {
    if (rest[i] === "--if-changed") opts["if-changed"] = true;
    else if (rest[i].startsWith("--")) opts[rest[i].slice(2)] = rest[++i];
    else files.push(rest[i]);
  }
  if (!/^[a-z0-9]{1,16}$/.test(opts["key-id"] ?? "")) throw new Error("--key-id is needed (the id KEYS lists the public key under)");
  return { opts, files };
}

/** The live document's manifest for `name`, or null when there's none. */
async function liveManifest(name) {
  const res = await fetch(`${GROUP.live}/${name}.json`, { headers: { "cache-control": "no-cache" } });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`reading the live document for ${name}: ${res.status}`);
  return JSON.parse((await res.json()).manifest);
}

/** The live document's serial for `name`, or 0 when there's none. */
async function liveSerial(name) {
  return Number((await liveManifest(name))?.serial) || 0;
}

/** Whether the live document lists exactly these files (name and SHA-256), not withdrawn. */
async function unchanged(name, files) {
  const live = await liveManifest(name);
  if (!live || live.withdrawn) return false;
  const key = (fs) => JSON.stringify(fs.map((f) => [f.name, f.sha256]).sort());
  return key(live.files ?? []) === key(files);
}

async function serialFor(name, opts) {
  if (opts.serial !== undefined) {
    const n = Number(opts.serial);
    if (!Number.isInteger(n) || n < 1) throw new Error("--serial is a whole number above 0");
    return { serial: n, live: n - 1 };
  }
  const live = await liveSerial(name);
  return { serial: live + 1, live };
}

/** The signed document's text for `manifest`, refusing a key Panoram doesn't list. */
function signedDoc(manifest, opts) {
  const k = key();
  if (opts["keys-from"]) {
    const known = keysIn(opts["keys-from"]);
    if (known[opts["key-id"]] !== publicB64(k)) {
      throw new Error(`KEYS in ${opts["keys-from"]} doesn't list this key as "${opts["key-id"]}": Panoram would refuse what it signs`);
    }
  }
  const text = JSON.stringify(manifest);
  const bytes = Buffer.from(GROUP.domain + text);
  const sig = sign(null, bytes, k);
  if (!verify(null, bytes, createPublicKey(k), sig)) throw new Error("the signature doesn't check out");
  return JSON.stringify({ manifest: text, signature: `${opts["key-id"]}:${sig.toString("base64")}` });
}

function entry(folder, file) {
  const path = join(folder, file);
  return { name: file, size: statSync(path).size, sha256: createHash("sha256").update(readFileSync(path)).digest("hex") };
}

const [cmd, ...rest] = process.argv.slice(2);

if (cmd === "sign") {
  const { opts, files } = args(rest);
  const [folder] = files;
  if (!folder) throw new Error("usage: node scripts/sign-widget.mjs sign --key-id ID [--keys-from FILE] [--serial N] <folder>");
  const m = JSON.parse(readFileSync(join(folder, "manifest.json"), "utf8"));
  if (!NAME.test(m.name ?? "")) throw new Error("name: lowercase letters, digits and dashes");
  if (!VERSION.test(m.version ?? "") || !VERSION.test(m.min_panoram ?? "")) throw new Error("version and min_panoram: major.minor.patch");
  for (const i of m.inputs ?? []) if (!INPUTS.includes(i)) throw new Error(`input ${i} isn't one Panoram hands widgets`);
  for (const o of m.outputs ?? []) if (!OUTPUTS.includes(o)) throw new Error(`output ${o} isn't one Panoram takes`);
  delete m.expires;
  const named = [m.module, ...(m.assets ?? [])];
  if (named.length + 1 > MOST_FILES) throw new Error(`a widget has at most ${MOST_FILES} files, its manifest included`);
  for (const f of named) {
    if (!FILE.test(f?.file ?? "") || f.file === "manifest.json" || f.file === "update.json") throw new Error(`file ${f?.file}: a plain lowercase name in the folder`);
    if (!existsSync(join(folder, f.file))) throw new Error(`${f.file} isn't in ${folder}`);
    f.sha256 = entry(folder, f.file).sha256;
  }
  writeFileSync(join(folder, "manifest.json"), JSON.stringify(m));
  const listed = ["manifest.json", ...named.map((f) => f.file)].map((f) => entry(folder, f));
  if ("if-changed" in opts && (await unchanged(m.name, listed))) {
    rmSync(join(folder, "update.json"), { force: true });
    console.log(`${m.name}: unchanged`);
    process.exit(0);
  }
  const { serial } = await serialFor(m.name, opts);
  const doc = {
    format: 2,
    name: m.name,
    version: serial,
    serial,
    min_panoram: m.min_panoram,
    files: listed,
    revoked: [],
  };
  writeFileSync(join(folder, "update.json"), signedDoc(doc, opts));
  console.log(`signed ${m.name} ${m.version} as serial ${serial} (${doc.files.length} files) with key ${opts["key-id"]}`);
} else if (cmd === "sign-data") {
  GROUP = GROUPS.data;
  const { opts, files } = args(rest);
  const [name, folder] = files;
  if (!NAME.test(name ?? "") || !folder) throw new Error("usage: node scripts/sign-widget.mjs sign-data --key-id ID [--keys-from FILE] [--min-panoram V] [--if-changed] <name> <folder>");
  const minPanoram = opts["min-panoram"] ?? "0.5.8";
  if (!VERSION.test(minPanoram)) throw new Error("--min-panoram: major.minor.patch");
  const names = readdirSync(folder).filter((f) => f !== "update.json").sort();
  if (names.length === 0 || names.length > MOST_FILES) throw new Error(`a pack has 1 to ${MOST_FILES} files`);
  for (const f of names) if (!FILE.test(f)) throw new Error(`file ${f}: a plain lowercase name in the folder`);
  const listed = names.map((f) => entry(folder, f));
  if ("if-changed" in opts && (await unchanged(name, listed))) {
    rmSync(join(folder, "update.json"), { force: true });
    console.log(`${name}: unchanged`);
    process.exit(0);
  }
  const { serial } = await serialFor(name, opts);
  const doc = { format: 2, name, version: serial, serial, min_panoram: minPanoram, files: listed, revoked: [] };
  writeFileSync(join(folder, "update.json"), signedDoc(doc, opts));
  console.log(`signed ${name} as serial ${serial} (${listed.length} files) with key ${opts["key-id"]}`);
} else if (cmd === "withdraw") {
  const { opts, files } = args(rest);
  const [name, out] = files;
  if (!NAME.test(name ?? "") || !out) throw new Error("usage: node scripts/sign-widget.mjs withdraw --key-id ID [--keys-from FILE] [--serial N] <name> <out.json>");
  const { serial, live } = await serialFor(name, opts);
  const doc = { format: 2, name, version: serial, serial, min_panoram: "0.5.2", files: [], revoked: live > 0 ? [live] : [], withdrawn: true };
  writeFileSync(out, signedDoc(doc, opts));
  console.log(`withdrew ${name} (serial ${serial}, revoking ${live || "nothing"}) with key ${opts["key-id"]}`);
} else {
  throw new Error("usage: node scripts/sign-widget.mjs sign | withdraw | sign-data ...");
}
