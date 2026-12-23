// Checks lock.js (node cloud/shared/lock.test.mjs): files sealed here and by Panoram (lock.sample.bin)
// open, whole and streamed; changed or cut-short ones don't.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { isSealed, openBytes, openStream, openedSize, sealBytes, sealStream, sealedSize, trainerKey } from "./lock.js";

// A key pair for this test only: it seals nothing real. lock.sample.bin was sealed to its public
// half by Panoram's own code (src/lock.rs, write_js_sample) under the id "t9".
const TEST_PRIVATE = "6IGh2giBMr0/b421qTuTacPYu5NbeCfWSG6CiIAkVHc=";
const TEST_PUBLIC = "vP8CYwcv454uP6yHwuNbb5BZ3U1RrghhxbYK92/ZdiI=";
const env = { LOCK_KEY_T9: TEST_PRIVATE };
const CHUNK = 64 * 1024;

/** The same pattern Panoram's lock.rs tests seal. */
const sample = (n) => Uint8Array.from({ length: n }, (_, i) => Number((BigInt(i) * 2654435761n) >> 13n) & 0xff);
const b64 = (u) => Buffer.from(u).toString("base64");
const unb64 = (s) => new Uint8Array(Buffer.from(s, "base64"));

/** Seals as Panoram does (a mirror of src/lock.rs, for the tests here). */
async function seal(plain, id = "t9", pub = unb64(TEST_PUBLIC)) {
  const eph = await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"]);
  const ephPub = new Uint8Array(await crypto.subtle.exportKey("raw", eph.publicKey));
  const header = new Uint8Array([0x50, 0x4c, 0x4b, 0x31, 1, id.length, ...new TextEncoder().encode(id), ...ephPub, 0, 1, 0, 0]);
  const peer = await crypto.subtle.importKey("raw", pub, { name: "X25519" }, false, []);
  const shared = await crypto.subtle.deriveBits({ name: "X25519", public: peer }, eph.privateKey, 256);
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array([...ephPub, ...pub]), info: new Uint8Array([...new TextEncoder().encode("panoram-lock-v1"), ...header]) },
    ikm,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
  );
  const parts = [header];
  for (let i = 0, c = 0; ; i += CHUNK, c++) {
    const piece = plain.slice(i, i + CHUNK);
    const last = piece.length < CHUNK;
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setUint32(7, c);
    iv[11] = last ? 1 : 0;
    parts.push(new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, piece)));
    if (last) break;
  }
  return new Uint8Array(Buffer.concat(parts));
}

/** A stream giving `bytes` in uneven pieces, as a request body does. */
const streamOf = (bytes) =>
  new ReadableStream({
    start(c) {
      for (let i = 0; i < bytes.length; i += 10007) c.enqueue(bytes.slice(i, i + 10007));
      c.close();
    },
  });

async function readAll(stream) {
  const parts = [];
  for await (const p of stream) parts.push(p);
  return new Uint8Array(Buffer.concat(parts));
}

// Panoram's own file opens, whole and streamed.
const fromRust = new Uint8Array(readFileSync(new URL("./lock.sample.bin", import.meta.url)));
assert.ok(isSealed(fromRust));
assert.deepEqual(await openBytes(env, fromRust), sample(CHUNK + 100));
// The key under its new name opens it too, and wins over a wrong one under the old name.
assert.deepEqual(await openBytes({ PROJORD_LOCK_KEY_T9: TEST_PRIVATE, LOCK_KEY_T9: TEST_PUBLIC }, fromRust), sample(CHUNK + 100));
const streamed = await openStream(env, streamOf(fromRust), fromRust.length);
assert.equal(streamed.size, CHUNK + 100);
assert.deepEqual(await readAll(streamed.body), sample(CHUNK + 100));

// Sizes around chunk edges, and a large one, round-trip both ways.
for (const n of [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 5 * CHUNK + 3, 12 * 1024 * 1024 + 7]) {
  const plain = sample(n);
  const sealed = await seal(plain);
  assert.equal(openedSize(sealed.length, 6 + 2 + 36), n, `size of ${n}`);
  assert.deepEqual(await openBytes(env, sealed), plain, `bytes of ${n}`);
  const s = await openStream(env, streamOf(sealed), sealed.length);
  assert.deepEqual(await readAll(s.body), plain, `stream of ${n}`);
}

// Anything changed fails: whole, and streamed (the stream errors, so nothing incomplete is stored).
const plain = sample(3 * CHUNK + 50);
const good = await seal(plain);
const h = 6 + 2 + 36;
const full = CHUNK + 16;
const changes = {
  "a flipped bit": (d) => ((d[h + full + 9] ^= 1), d),
  "a chunk dropped": (d) => new Uint8Array([...d.slice(0, h + full), ...d.slice(h + 2 * full)]),
  "chunks swapped": (d) => new Uint8Array([...d.slice(0, h), ...d.slice(h + full, h + 2 * full), ...d.slice(h, h + full), ...d.slice(h + 2 * full)]),
  "the end cut off": (d) => d.slice(0, h + 3 * full),
  "cut mid-chunk": (d) => d.slice(0, h + full + 100),
  "the header changed": (d) => ((d[10] ^= 1), d),
};
for (const [what, change] of Object.entries(changes)) {
  const bad = change(good.slice());
  await assert.rejects(openBytes(env, bad), `${what} (whole)`);
  await assert.rejects(
    (async () => readAll((await openStream(env, streamOf(bad), bad.length)).body))(),
    `${what} (streamed)`,
  );
}
// Unknown key id, or a key that isn't there.
await assert.rejects(openBytes(env, await seal(plain, "zz")));
await assert.rejects(openBytes({}, good));
// Plain files (from copies before sealing) aren't taken for sealed ones.
assert.ok(!isSealed(new TextEncoder().encode('{"program":"x"}')));
assert.ok(!isSealed(new Uint8Array([0, 0, 0, 1, 0x67])));
// Sealing again to the trainer: what this side seals opens with the trainer's key, whole and
// streamed, at sizes around chunk edges; the stated size is exact.
const to = trainerKey({ PROJORD_TRAINER_LOCK_PUBLIC_KEY: `t9:${TEST_PUBLIC}` });
assert.equal(to.id, "t9");
assert.equal(trainerKey({}), null);
assert.throws(() => trainerKey({ PROJORD_TRAINER_LOCK_PUBLIC_KEY: "no-colon" }));
for (const n of [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK, 5 * CHUNK + 3]) {
  const plain = sample(n);
  const whole = await sealBytes(to, plain);
  assert.equal(whole.length, sealedSize(n, "t9"), `sealed size of ${n}`);
  assert.deepEqual(await openBytes(env, whole), plain, `sealed bytes of ${n}`);
  const s = await sealStream(to, streamOf(plain), n);
  const streamedSealed = await readAll(s.body);
  assert.equal(streamedSealed.length, s.size, `sealed stream size of ${n}`);
  assert.deepEqual(await openBytes(env, streamedSealed), plain, `sealed stream of ${n}`);
}
// A stream longer or shorter than it said errors.
await assert.rejects((async () => readAll((await sealStream(to, streamOf(sample(100)), 99)).body))());
await assert.rejects((async () => readAll((await sealStream(to, streamOf(sample(100)), 101)).body))());
console.log("lock.js ok");
