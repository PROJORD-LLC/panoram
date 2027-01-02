// Refreshes the data files built into Panoram (assets/data/) from the live signed ones on the one
// update path, so a release carries the current file as its fallback (offline, first start, a file
// refused). Runs in the release build before cargo builds (.github/workflows/release.yml).
//
//   node scripts/data-builtin.mjs [--base URL-or-folder] [--keys-from src/updates.rs]
//
// For each file below it reads <base>/<name>.json, checks its signature over "panoram-data-v2\n"
// and the manifest's text with a key in DATA_KEYS, checks the manifest names that item and lists
// the file, downloads <base>/<name>/<version>/<file>, checks its size and SHA-256, and writes it
// to assets/data/<file>. With no live document yet (404), or a withdrawn one, the committed copy
// stays. Anything else wrong (a bad signature, a wrong file) fails the build.
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const FILES = [{ name: "permissions", file: "permissions.json" }];
const DOMAIN = "panoram-data-v2\n";
const SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");

const args = process.argv.slice(2);
const opt = (name, fallback) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 && args[i + 1] ? args[i + 1] : fallback;
};
const BASE = opt("base", "https://builds.projord.com/updates/data");
const KEYS_FROM = opt("keys-from", "src/updates.rs");

/** DATA_KEYS in updates.rs: { d1: "<base64>", ... }. */
function keys() {
  const m = readFileSync(KEYS_FROM, "utf8").match(/pub const DATA_KEYS: &\[\(&str, &str\)\] = &\[([^\]]*)\]/);
  if (!m) throw new Error(`no DATA_KEYS in ${KEYS_FROM}`);
  return Object.fromEntries([...m[1].matchAll(/\(\s*"([^"]+)"\s*,\s*"([A-Za-z0-9+/=]+)"\s*\)/g)].map((x) => [x[1], x[2]]));
}

/** The bytes at `path` under BASE, or null when there's nothing there. */
async function get(path) {
  if (!/^https:\/\//.test(BASE)) {
    try {
      return readFileSync(join(BASE, path));
    } catch (e) {
      if (e.code === "ENOENT") return null;
      throw e;
    }
  }
  const res = await fetch(`${BASE}/${path}`, { headers: { "cache-control": "no-cache" }, redirect: "error" });
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`${BASE}/${path} answered ${res.status}`);
  return Buffer.from(await res.arrayBuffer());
}

function signedWith(known, text, signature) {
  const [kid, sig] = String(signature).split(":");
  const pub = known[kid];
  if (!pub || !sig) return false;
  const key = createPublicKey({ key: Buffer.concat([SPKI_PREFIX, Buffer.from(pub, "base64")]), format: "der", type: "spki" });
  return verify(null, Buffer.from(DOMAIN + text), key, Buffer.from(sig, "base64"));
}

const known = keys();
for (const { name, file } of FILES) {
  const raw = await get(`${name}.json`);
  if (!raw) {
    console.log(`${name}: no signed file published yet; the committed assets/data/${file} stays`);
    continue;
  }
  const doc = JSON.parse(raw.toString("utf8"));
  if (!signedWith(known, doc.manifest, doc.signature)) throw new Error(`${name}: the signature doesn't check out with DATA_KEYS`);
  const m = JSON.parse(doc.manifest);
  if (m.format !== 2 || m.name !== name) throw new Error(`${name}: the signed manifest is for ${m.name} (format ${m.format})`);
  if (m.withdrawn) {
    console.log(`${name}: withdrawn; the committed assets/data/${file} stays`);
    continue;
  }
  const entry = (m.files ?? []).find((f) => f.name === file);
  if (!entry) throw new Error(`${name}: serial ${m.serial} doesn't list ${file}`);
  const bytes = await get(`${name}/${m.version}/${file}`);
  if (!bytes) throw new Error(`${name}: ${file} of version ${m.version} isn't there`);
  const sha = createHash("sha256").update(bytes).digest("hex");
  if (bytes.length !== entry.size || sha !== String(entry.sha256).toLowerCase()) {
    throw new Error(`${name}: ${file} came ${bytes.length} bytes with SHA-256 ${sha}, not the signed ${entry.size} bytes ${entry.sha256}`);
  }
  writeFileSync(join("assets", "data", file), bytes);
  console.log(`${name}: assets/data/${file} is serial ${m.serial} (${bytes.length} bytes)`);
}
