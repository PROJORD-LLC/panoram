// Signs a downloaded widget's manifest, or the revocation list, with Projord's widget-signing key
// (src/widgets/addon/manifest.rs checks). Runs in the publishing workflow
// (.github/workflows/widgets-publish.yml), which is the only place the key is.
//
//   node scripts/sign-widget.mjs sign --key-id w1 [--keys-from src/widgets/addon/manifest.rs] <folder>
//     <folder> holds manifest.json and the files it names (module, assets). Fills in each file's
//     SHA-256, writes manifest.json back as it's signed, and writes manifest.sig
//     ({"key_id": ..., "sig": <Ed25519 signature of manifest.json's bytes, base64>}).
//
//   node scripts/sign-widget.mjs sign-list --key-id w1 [--keys-from ...] <revoked.json>
//     Writes revoked.sig beside the list, the same way.
//
// The key is read from the environment variable PROJORD_WIDGETS_SIGNING_KEY (the 32-byte Ed25519
// seed, base64), never from a file or an argument. It's made by projord-ops
// (npm run keys:apply -- --only widgets-signing), which puts it in GitHub's secrets and prints
// its public half for KEYS in manifest.rs. With --keys-from, the key's public half must be KEYS'
// entry for --key-id, or nothing is signed: Panoram would refuse it. Prints no secret.
import { createHash, createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";

const PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");
const NAME = /^[a-z0-9][a-z0-9-]*$/;
const VERSION = /^\d+\.\d+\.\d+$/;
const INPUTS = ["pointer", "voice", "saved", "assets"];
const OUTPUTS = ["draw", "say", "sound", "move", "save"];

function key() {
  const b64 = process.env.PROJORD_WIDGETS_SIGNING_KEY ?? "";
  const seed = Buffer.from(b64.trim(), "base64");
  if (seed.length !== 32) throw new Error("PROJORD_WIDGETS_SIGNING_KEY isn't set to a 32-byte Ed25519 key (base64)");
  const k = createPrivateKey({ key: Buffer.concat([PKCS8_PREFIX, seed]), format: "der", type: "pkcs8" });
  seed.fill(0);
  return k;
}

function publicB64(privateKey) {
  return createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32).toString("base64");
}

/** KEYS in manifest.rs: [("w1", "<base64>"), ...]. */
function keysIn(rustFile) {
  const m = readFileSync(rustFile, "utf8").match(/pub const KEYS: &\[\(&str, &str\)\] = &\[([^\]]*)\]/);
  if (!m) throw new Error(`no KEYS in ${rustFile}`);
  return Object.fromEntries([...m[1].matchAll(/\(\s*"([^"]+)"\s*,\s*"([A-Za-z0-9+/=]+)"\s*\)/g)].map((x) => [x[1], x[2]]));
}

function args(rest) {
  const opts = {};
  const files = [];
  for (let i = 0; i < rest.length; i++) {
    if (rest[i].startsWith("--")) opts[rest[i].slice(2)] = rest[++i];
    else files.push(rest[i]);
  }
  if (!opts["key-id"]) throw new Error("--key-id is needed (the id KEYS lists the public key under)");
  return { opts, files };
}

/** Signs bytes; returns the .sig file's text. */
function signed(bytes, opts) {
  const k = key();
  const pub = publicB64(k);
  if (opts["keys-from"]) {
    const known = keysIn(opts["keys-from"]);
    if (known[opts["key-id"]] !== pub) {
      throw new Error(`KEYS in ${opts["keys-from"]} doesn't list this key as "${opts["key-id"]}": Panoram would refuse what it signs`);
    }
  }
  const sig = sign(null, bytes, k);
  if (!verify(null, bytes, createPublicKey(k), sig)) throw new Error("the signature doesn't check out");
  return JSON.stringify({ key_id: opts["key-id"], sig: sig.toString("base64") });
}

function sha256(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

const [cmd, ...rest] = process.argv.slice(2);

if (cmd === "sign") {
  const { opts, files } = args(rest);
  const [folder] = files;
  if (!folder) throw new Error("usage: node scripts/sign-widget.mjs sign --key-id ID [--keys-from FILE] <folder>");
  const m = JSON.parse(readFileSync(join(folder, "manifest.json"), "utf8"));
  if (!NAME.test(m.name ?? "")) throw new Error("name: lowercase letters, digits and dashes");
  if (!VERSION.test(m.version ?? "") || !VERSION.test(m.min_panoram ?? "")) throw new Error("version and min_panoram: major.minor.patch");
  if (!(m.expires > Date.now() / 1000)) throw new Error("expires is in the past");
  for (const i of m.inputs ?? []) if (!INPUTS.includes(i)) throw new Error(`input ${i} isn't one Panoram hands widgets`);
  for (const o of m.outputs ?? []) if (!OUTPUTS.includes(o)) throw new Error(`output ${o} isn't one Panoram takes`);
  for (const f of [m.module, ...(m.assets ?? [])]) {
    if (!f?.file || /[\\/]/.test(f.file) || f.file.startsWith(".")) throw new Error(`file ${f?.file} must be a plain name in the folder`);
    if (!existsSync(join(folder, f.file))) throw new Error(`${f.file} isn't in ${folder}`);
    f.sha256 = sha256(join(folder, f.file));
  }
  const bytes = Buffer.from(JSON.stringify(m));
  const sig = signed(bytes, opts);
  writeFileSync(join(folder, "manifest.json"), bytes);
  writeFileSync(join(folder, "manifest.sig"), sig);
  console.log(`signed ${m.name} ${m.version} (${1 + (m.assets?.length ?? 0)} files) with key ${opts["key-id"]}`);
} else if (cmd === "sign-list") {
  const { opts, files } = args(rest);
  const [list] = files;
  if (!list || basename(list) !== "revoked.json") throw new Error("usage: node scripts/sign-widget.mjs sign-list --key-id ID [--keys-from FILE] <revoked.json>");
  const bytes = readFileSync(list);
  JSON.parse(bytes.toString("utf8"));
  writeFileSync(join(dirname(list), "revoked.sig"), signed(bytes, opts));
  console.log(`signed the revocation list with key ${opts["key-id"]}`);
} else {
  throw new Error("usage: node scripts/sign-widget.mjs sign | sign-list ...");
}
