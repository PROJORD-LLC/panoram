// Makes a key pair for sealing recordings to Projord (src/lock.rs, cloud/shared/lock.js).
//
//   node cloud/shared/make-lock-key.mjs p1 <folder>
//
// Writes two files in <folder> (which must not be in a git repository) and prints no secret:
//   lock-<id>.pub   the public key, base64: goes into KEYS in src/lock.rs
//   lock-<id>.key   the private key, base64: becomes the PROJORD_LOCK_KEY_<ID> secret of the tester and
//                   agreement services, then is kept offline (a password manager), never committed
//
// At launch (owner, once):
//   1. node cloud/shared/make-lock-key.mjs p1 <a folder outside any repository>
//   2. Put lock-p1.pub's text in KEYS in src/lock.rs: ("p1", "<base64>"), and release that build.
//   3. In cloud/tester and cloud/agreement: npx wrangler secret put PROJORD_LOCK_KEY_P1, paste lock-p1.key's
//      text, then deploy both before the release that seals goes out.
//   4. Keep lock-p1.key somewhere safe and offline, then delete the file. Without it, recordings
//      sealed to p1 and not yet opened can never be read.
// To replace a key: make "p2", add it to KEYS and point KEY_ID at it, add PROJORD_LOCK_KEY_P2, and keep
// PROJORD_LOCK_KEY_P1 until no copy that seals to p1 is still in use.
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { execSync } from "node:child_process";
import { join, resolve } from "node:path";

const [id, folder] = process.argv.slice(2);
if (!/^[a-z0-9]{1,32}$/.test(id || "") || !folder) throw new Error("usage: node make-lock-key.mjs <id, such as p1> <folder>");
const dir = resolve(folder);
try {
  execSync("git rev-parse --is-inside-work-tree", { cwd: dir, stdio: "ignore" });
  throw new Error(`${dir} is in a git repository: pick a folder outside it`);
} catch (e) {
  if (String(e.message).includes("git repository")) throw e;
}
mkdirSync(dir, { recursive: true });
const pubFile = join(dir, `lock-${id}.pub`);
const keyFile = join(dir, `lock-${id}.key`);
if (existsSync(keyFile)) throw new Error(`${keyFile} is already there: not replaced`);

const { privateKey, publicKey } = await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"]);
const pkcs8 = new Uint8Array(await crypto.subtle.exportKey("pkcs8", privateKey));
const raw = pkcs8.slice(pkcs8.length - 32);
writeFileSync(keyFile, Buffer.from(raw).toString("base64") + "\n", { mode: 0o600 });
writeFileSync(pubFile, Buffer.from(await crypto.subtle.exportKey("raw", publicKey)).toString("base64") + "\n");
console.log(`made ${pubFile} and ${keyFile}`);
