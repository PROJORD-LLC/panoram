// Panoram's update key: makes it, and signs each release's list with it (src/updater.rs checks).
//
//   node scripts/sign-release.mjs make-key <folder>
//     Writes update-signing.key (the private key, base64) and update-signing.pub (the public key,
//     base64) in <folder>, which must not be in a git repository. Prints the public key only.
//
//   node scripts/sign-release.mjs sign --key <file> --tag v1.2.3 --out <folder> [--keys-from src/updater.rs] <files...>
//     Writes <folder>/panoram-release.json (the tag and each file's name, size and SHA-256) and
//     <folder>/panoram-release.json.sig (its Ed25519 signature, base64). The key file must not be
//     in a git repository. With --keys-from, the signature must also check out against one of the
//     public keys in UPDATE_KEYS there, when it lists any. Prints no secret.
//
// At launch (owner, once):
//   1. On your computer: node scripts/sign-release.mjs make-key <a folder outside any repository>
//   2. Put update-signing.pub's text in UPDATE_KEYS in src/updater.rs: &["<base64>"]. Every build
//      from then on checks updates against it; builds without it never update themselves.
//   3. GitHub: PROJORD-LLC/panoram > Settings > Secrets and variables > Actions > New repository
//      secret, named UPDATE_SIGNING_KEY, with update-signing.key's text as its value.
//   4. Keep update-signing.key in your password manager, offline, then delete the file. Anyone with
//      it can sign an update every copy of Panoram will install.
// To replace the key: make a new one, add its public half to UPDATE_KEYS beside the old, ship that
// release signed with the old key, then switch the secret to the new key and later drop the old.
import { createHash, createPrivateKey, createPublicKey, generateKeyPairSync, sign, verify } from "node:crypto";
import { execFileSync } from "node:child_process";
import { createReadStream, existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";

const PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");

function inGitRepo(dir) {
  try {
    execFileSync("git", ["rev-parse", "--is-inside-work-tree"], { cwd: dir, stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

function refuseInRepo(path, what) {
  let dir = resolve(path);
  while (!existsSync(dir)) dir = dirname(dir);
  if (inGitRepo(dir)) throw new Error(`${what} ${resolve(path)} is in a git repository: use a folder outside it`);
}

function privateFromSeed(seed) {
  if (seed.length !== 32) throw new Error("the key file doesn't hold a 32-byte Ed25519 key");
  return createPrivateKey({ key: Buffer.concat([PKCS8_PREFIX, seed]), format: "der", type: "pkcs8" });
}

function publicRaw(privateKey) {
  return createPublicKey(privateKey).export({ format: "der", type: "spki" }).subarray(-32);
}

function sha256(file) {
  return new Promise((ok, fail) => {
    const h = createHash("sha256");
    createReadStream(file).on("data", (b) => h.update(b)).on("end", () => ok(h.digest("hex"))).on("error", fail);
  });
}

function keysIn(rustFile) {
  const text = readFileSync(rustFile, "utf8");
  const m = text.match(/const UPDATE_KEYS: &\[&str\] = &\[([^\]]*)\]/);
  if (!m) throw new Error(`no UPDATE_KEYS in ${rustFile}`);
  return [...m[1].matchAll(/"([A-Za-z0-9+/=]+)"/g)].map((x) => x[1]);
}

const [cmd, ...rest] = process.argv.slice(2);

if (cmd === "make-key") {
  const [folder] = rest;
  if (!folder) throw new Error("usage: node scripts/sign-release.mjs make-key <folder>");
  refuseInRepo(folder, "the folder");
  mkdirSync(folder, { recursive: true });
  const keyFile = join(folder, "update-signing.key");
  const pubFile = join(folder, "update-signing.pub");
  if (existsSync(keyFile)) throw new Error(`${keyFile} is already there: not replaced`);
  const { privateKey } = generateKeyPairSync("ed25519");
  const seed = privateKey.export({ format: "der", type: "pkcs8" }).subarray(-32);
  writeFileSync(keyFile, seed.toString("base64") + "\n", { mode: 0o600 });
  const pub = publicRaw(privateKey).toString("base64");
  writeFileSync(pubFile, pub + "\n");
  console.log(`made ${keyFile} (secret: never print, commit or share it) and ${pubFile}`);
  console.log(`public key: ${pub}`);
} else if (cmd === "sign") {
  const opts = {};
  const files = [];
  for (let i = 0; i < rest.length; i++) {
    if (rest[i].startsWith("--")) opts[rest[i].slice(2)] = rest[++i];
    else files.push(rest[i]);
  }
  if (!opts.key || !opts.tag || !opts.out || files.length === 0) {
    throw new Error("usage: node scripts/sign-release.mjs sign --key <file> --tag <tag> --out <folder> [--keys-from src/updater.rs] <files...>");
  }
  if (!/^v[0-9A-Za-z.+-]{1,39}$/.test(opts.tag)) throw new Error(`${opts.tag} isn't a version tag`);
  refuseInRepo(opts.key, "the key file");
  const privateKey = privateFromSeed(Buffer.from(readFileSync(opts.key, "utf8").trim(), "base64"));
  const pub = publicRaw(privateKey);
  if (opts["keys-from"]) {
    const keys = keysIn(opts["keys-from"]);
    if (keys.length > 0 && !keys.includes(pub.toString("base64"))) {
      throw new Error(`this key's public half isn't in UPDATE_KEYS in ${opts["keys-from"]}: Panoram would refuse the release`);
    }
  }
  const listed = {};
  for (const f of files) {
    listed[basename(f)] = { size: statSync(f).size, sha256: await sha256(f) };
  }
  const text = JSON.stringify({ app: "panoram", tag: opts.tag, files: listed });
  const sig = sign(null, Buffer.from(text), privateKey);
  if (!verify(null, Buffer.from(text), createPublicKey(privateKey), sig)) throw new Error("the signature doesn't check out");
  mkdirSync(opts.out, { recursive: true });
  writeFileSync(join(opts.out, "panoram-release.json"), text);
  writeFileSync(join(opts.out, "panoram-release.json.sig"), sig.toString("base64") + "\n");
  console.log(`signed ${files.length} files for ${opts.tag} with the key ${pub.toString("base64")}`);
} else {
  throw new Error("usage: node scripts/sign-release.mjs make-key <folder> | sign ...");
}
