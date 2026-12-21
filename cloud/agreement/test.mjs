// Checks the service's own rules against Panoram's (node test.mjs).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { isClearAgreement, isClearJoining, isClearJoiningAnswer, clearFor, problem, wavSeconds, signedText, placeOf } from "./src/index.js";
import worker, { fromB64, toB64, sealedText, sealHolds, recording, clockProblem, readCapped, SKEW_MS } from "./src/index.js";

assert.deepEqual(placeOf({ cf: { country: "US", regionCode: "IL", region: "Illinois" } }), { country: "US", region: "IL" });
assert.deepEqual(placeOf({}), { country: "", region: "" });

for (const yes of ["I agree.", "Yes, I agree.", "I accept.", "Pano, I agree.", "Um, I agree.", "I AGREE!", "I agree to the terms."])
  assert.ok(isClearAgreement(yes), yes);
for (const no of ["Yes.", "Yeah.", "Sure.", "OK.", "I don't agree.", "I disagree.", "I agree, but not yet.", "Agree.", ""])
  assert.ok(!isClearAgreement(no), no);

const wav = new Uint8Array(44 + 32000);
const v = new DataView(wav.buffer);
wav.set([..."RIFF"].map((c) => c.charCodeAt(0)), 0);
wav.set([..."WAVEfmt "].map((c) => c.charCodeAt(0)), 8);
// Every header field as agreement.rs wav_16k writes it (the service checks them all).
v.setUint32(4, 36 + 32000, true); v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true);
v.setUint32(24, 16000, true); v.setUint32(28, 32000, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true);
wav.set([..."data"].map((c) => c.charCodeAt(0)), 36);
v.setUint32(40, 32000, true);
assert.equal(wavSeconds(wav), 1);

assert.equal(
  signedText({ record_id: "r", install_id: "i", terms_version: 3, notice_version: 1, audio_sha256: "a", confirmed_at_ms: 1 }),
  "panoram-agreement-v1|r|i|3|1|a|1",
);
for (const yes of ["I'm 18 or older. I live outside them. I agree.", "Pano, I'm eighteen or older, I live outside of them, yes I agree"])
  assert.ok(isClearJoining(yes), yes);
for (const no of ["I agree.", "I'm 18 or older. I agree.", "I'm 16. I live outside them. I agree.", ""])
  assert.ok(!isClearJoining(no), no);
assert.equal(
  signedText({ kind: "training", record_id: "r", install_id: "i", terms_version: 2, notice_version: 1, audio_sha256: "a", confirmed_at_ms: 1 }),
  "panoram-training-v1|r|i|2|1|a|1",
);

// Joining from notice version 3: one answer, "I agree" or "Yes, I agree" (training_voice.rs AGREE).
for (const yes of ["I agree.", "Yes, I agree.", "Pano, yes I agree", "Um, I agree!"]) assert.ok(isClearJoiningAnswer(yes), yes);
for (const no of ["No.", "No thanks.", "I accept.", "I agree to the terms.", "I don't agree.", "Yes.", ""])
  assert.ok(!isClearJoiningAnswer(no), no);
const training = (notice_version) => ({ kind: "training", notice_version });
assert.ok(clearFor(training(3), "I agree.") && clearFor(training(4), "Yes, I agree."));
assert.ok(!clearFor(training(3), "I'm 18 or older. I live outside them. I agree."));
// Older copies (versions 1 and 2) still answer three times, and a lone "I agree" isn't enough there.
assert.ok(clearFor(training(2), "I'm 18 or older. I live outside them. I agree."));
assert.ok(clearFor(training(1), "I'm 18 or older. I live outside them. I accept."));
assert.ok(!clearFor(training(2), "I agree."));

// The whole record check, with the vars as deployed.
const vars = readFileSync(new URL("./wrangler.jsonc", import.meta.url), "utf8");
const env = {
  NOTICES: vars.match(/"NOTICES": "([^"]*)"/)[1],
  TRAINING_NOTICES: vars.match(/"TRAINING_NOTICES": "([^"]*)"/)[1],
};
const sha = (t) => createHash("sha256").update(t, "utf8").digest("hex");
// training_voice.rs QUESTION, as every copy sends it.
const V3 =
  "{name}, want me to get better at {app} and your other apps? I'd learn from recordings of how you use them. I'm built to avoid passwords and private windows, and you can pause me anytime. If you're 18 or older and agree to the Training Terms, say \u201cI agree\u201d. If you'd rather not, just tell me.";
assert.equal(sha(V3), "747a3d92291c6d2fa845c6b57bf899d96562ec4ec2783c0fb404b207cb88af2f");
// training_voice.rs RENEW, a member's answer to the changed terms.
const RENEW =
  "{name}, the Training Terms have changed. I'd now keep your recordings while you're helping, for up to three years, so each new version of me learns from all of them. If you agree, say \u201cI agree\u201d. If you'd rather not, tell me, and I'll stop and delete everything you've sent.";
assert.equal(sha(RENEW), "e916b08d8994fb582868b1e3d430040b5db80f488f797e6c6d2cfe458a6a6252");
// Only the legal "I agree" is quoted in the notices on the list (WRITING.md: don't script what people say).
for (const n of [V3, RENEW]) assert.equal(n.split("\u201c").length - 1, n.split("\u201cI agree\u201d").length - 1, n);
assert.ok(!env.TRAINING_NOTICES.includes(sha(V3.replace("If you'd rather not, just tell me.", "Otherwise, just say no."))), "the old wording is off the list");
const rec = (notice_text, notice_version, transcript) => ({
  kind: "training", record_id: "00000000-0000-4000-8000-000000000001", install_id: "00000000-0000-4000-8000-000000000002",
  app_version: "0.0.0", os: "windows", arch: "x86_64", language: "en", terms_version: 3, notice_version, said_at_ms: 1,
  notice_text, notice_sha256: sha(notice_text), audio_wav: "AAAA", audio_sha256: "0".repeat(64), transcript,
});
assert.equal(await problem(rec(V3, 4, "I agree."), env), null);
assert.equal(await problem(rec(RENEW, 4, "I agree."), env), null);
assert.equal(await problem(rec(V3, 4, "Yes, I agree."), env), null);
assert.equal(await problem(rec(V3, 4, "No."), env), "the transcript isn't a clear agreement");
assert.equal(await problem(rec(V3 + " ", 3, "I agree."), env), "not a notice Panoram shows");
assert.equal(await problem(rec("Some other notice.", 3, "I agree."), env), "not a notice Panoram shows");
// An older copy's notice (any allowed one) with its three answers still passes.
const OLD = "An older copy's notice.";
const oldEnv = { ...env, TRAINING_NOTICES: `${env.TRAINING_NOTICES},${sha(OLD)}` };
assert.equal(await problem(rec(OLD, 2, "I'm 18 or older. I live outside them. I agree."), oldEnv), null);
assert.equal(await problem(rec(OLD, 2, "I agree."), oldEnv), "the transcript isn't a clear agreement");
console.log("ok");

// The six-year purge: a copy's records all go once its newest is six years old, and a pass that
// runs out of pages carries on next time without skipping anyone.
{
  const { purge, KEEP_MS } = await import("./src/purge.js");
  const DAY = 24 * 3600 * 1000;
  const now = Date.UTC(2035, 0, 1);
  const store = new Map();
  const put = (key, ms) => store.set(key, { key, uploaded: new Date(ms).toISOString() });
  const bucket = {
    async get(key) {
      const o = store.get(key);
      return o && o.body ? { json: async () => JSON.parse(o.body) } : null;
    },
    async put(key, body) {
      store.set(key, { key, body, uploaded: new Date(now).toISOString() });
    },
    async delete(keys) {
      for (const k of [].concat(keys)) store.delete(k);
    },
    async list({ prefix, startAfter, limit }) {
      const keys = [...store.keys()].filter((k) => k.startsWith(prefix) && (!startAfter || k > startAfter)).sort();
      return { objects: keys.slice(0, limit).map((k) => store.get(k)), truncated: keys.length > limit };
    },
  };
  const old = now - KEEP_MS - DAY;
  for (let i = 0; i < 5; i++) {
    put(`agreements/old${i}/a.json`, old);
    put(`agreements/old${i}/a.wav`, old);
  }
  // Agreed long ago, and again recently: still in use, so both stay.
  put("agreements/used/1.json", old);
  put("agreements/used/2.json", now - DAY);
  put("training/old9/t.json", old);
  put("versions/terms-3.html", old);
  // Two keys a page, one page a run: several runs make one pass.
  const small = { ...bucket, list: (o) => bucket.list({ ...o, limit: 2 }) };
  let done = false;
  for (let run = 0; run < 20 && !done; run++) done = (await purge(small, { now, pages: 1 })).done;
  assert.ok(done);
  const left = [...store.keys()].filter((k) => !k.startsWith("purge/")).sort();
  assert.deepEqual(left, ["agreements/used/1.json", "agreements/used/2.json", "versions/terms-3.html"]);
  console.log("purge ok");
}

// --- Offline agreement: locked recordings, seals, and hostile input --------------------------------
{
  const fixture = (name) => JSON.parse(readFileSync(new URL(`./fixtures/${name}`, import.meta.url), "utf8"));
  const testKey = fixture("test-key.json");
  const lockEnv = { [`LOCK_KEY_${testKey.kid.toUpperCase()}`]: testKey.private };

  // A recording sealed by Panoram (src/lock.rs) opens here only unchanged, under its key id.
  const L = fixture("locked-audio.json");
  const as = (patch) => ({ audio_locked: L.audio_locked, audio_key_id: L.kid, ...patch });
  const plain = await recording(as({}), lockEnv);
  assert.ok(plain, "the locked recording should open");
  assert.equal(toB64(plain), L.wav_b64);
  assert.equal(createHash("sha256").update(plain).digest("hex"), L.audio_sha256);
  const flip = (b64, at) => {
    const b = fromB64(b64);
    b[at] ^= 1;
    return toB64(b);
  };
  assert.equal(await recording(as({ audio_locked: flip(L.audio_locked, 120) }), lockEnv), null, "changed ciphertext");
  assert.equal(await recording(as({ audio_locked: flip(L.audio_locked, 10) }), lockEnv), null, "changed one-time key");
  assert.equal(await recording(as({ audio_key_id: "p1" }), lockEnv), null, "another key id than the file's");
  assert.equal(await recording(as({}), {}), null, "no private key");
  assert.equal(await recording(as({ audio_locked: "not base64!" }), lockEnv), null);
  assert.equal(await recording(as({ audio_locked: toB64(fromB64(L.audio_locked).slice(0, -5)) }), lockEnv), null, "cut short");
  assert.equal(await recording(as({}), { [`LOCK_KEY_${testKey.kid.toUpperCase()}`]: toB64(new Uint8Array(32).fill(7)) }), null, "another private key");

  // The seal: the same text as Panoram's, checked with the record's key.
  const R = fixture("sealed-record.json");
  assert.equal(await sealedText(R.record), R.sealed_text);
  assert.ok(await sealHolds(R.record));
  for (const [field, value] of [["transcript", "I accept."], ["said_at_ms", R.record.said_at_ms - 1], ["audio_locked", flip(R.record.audio_locked, 60)], ["audio_key_id", "p1"]])
    assert.ok(!(await sealHolds({ ...R.record, [field]: value })), `a changed ${field} breaks the seal`);
  assert.ok(!(await sealHolds({ ...R.record, seal: "AAAA" })));
  const wav = await recording(R.record, lockEnv);
  assert.ok(wav && wavSeconds(wav) === 1);

  // Strict parsing.
  assert.equal(fromB64("AAA A"), null);
  assert.equal(fromB64("AAA"), null);
  assert.equal(fromB64(5), null);
  const good = fromB64(L.wav_b64);
  assert.equal(wavSeconds(good), 1);
  const longer = new Uint8Array(good.length + 2);
  longer.set(good);
  assert.equal(wavSeconds(longer), null, "bytes after the samples");
  const lying = good.slice();
  new DataView(lying.buffer).setUint32(40, 1 << 30, true);
  assert.equal(wavSeconds(lying), null, "a data length that isn't the file's");
  const stereo = good.slice();
  new DataView(stereo.buffer).setUint16(22, 2, true);
  assert.equal(wavSeconds(stereo), null);
  assert.equal(wavSeconds("RIFF"), null);

  // The clock.
  const env0 = { TERMS_VERSION: "3", TERMS_PUBLISHED: "2026-12-19" };
  const now = Date.parse("2026-12-21T12:00:00Z");
  assert.equal(clockProblem({ terms_version: 3, said_at_ms: now }, env0, now), null);
  assert.equal(clockProblem({ terms_version: 3, said_at_ms: now + SKEW_MS + 1 }, env0, now), "said in the future");
  assert.equal(clockProblem({ terms_version: 3, said_at_ms: Date.parse("2026-12-01") }, env0, now), "said before these terms were published");
  assert.equal(clockProblem({ terms_version: 2, said_at_ms: Date.parse("2026-12-01") }, env0, now), null);
  assert.equal(clockProblem({ terms_version: 3, said_at_ms: Date.parse("2026-12-01") }, { ...env0, TERMS_PUBLISHED: "" }, now), null);

  // A body is read no further than the cap, with or without a length.
  const stream = (n) => new Request("https://x/v1/agreement", { method: "POST", body: new ReadableStream({ start(c) { c.enqueue(new Uint8Array(n)); c.close(); } }), duplex: "half" });
  assert.equal(await readCapped(stream(10), 5), null);
  assert.equal((await readCapped(stream(5), 5)).length, 5);

  // The whole service, with storage, hearing and pages stood in for.
  const store = new Map();
  const BUCKET = {
    async head(k) { return store.has(k) ? {} : null; },
    async get(k) { const v = store.get(k); return v == null ? null : { json: async () => JSON.parse(v), text: async () => String(v) }; },
    async put(k, v) { store.set(k, typeof v === "string" ? v : v); },
  };
  const { privateKey: receiptKey } = (await import("node:crypto")).generateKeyPairSync("ed25519");
  const env = {
    ...env0,
    NOTICES: vars.match(/"NOTICES": "([^"]*)"/)[1],
    TRAINING_NOTICES: vars.match(/"TRAINING_NOTICES": "([^"]*)"/)[1],
    TRAINING_TERMS_VERSION: "4",
    ...lockEnv,
    RECEIPT_KEY: JSON.stringify(receiptKey.export({ format: "jwk" })),
    BUCKET,
    AI: { run: async () => ({ text: "I agree." }) },
  };
  globalThis.fetch = async () => new Response("<html>terms</html>");
  const post = (body) => worker.fetch(new Request("https://x/v1/agreement", { method: "POST", body: typeof body === "string" ? body : JSON.stringify(body) }), env);
  const res = await post(R.record);
  const body = await res.json();
  assert.equal(res.status, 200, JSON.stringify(body));
  assert.equal(body.receipt.record_id, R.record.record_id);
  assert.equal(res.headers.get("x-content-type-options"), "nosniff");
  const base = `agreements/${R.record.install_id}/${R.record.record_id}`;
  assert.ok(store.has(`${base}.wav`) && store.has(`agreements/${R.record.install_id}/seal-key.json`));
  const kept = JSON.parse(store.get(`${base}.json`));
  assert.ok(kept.audio_was_locked && !("audio_locked" in kept) && !("audio_wav" in kept));
  // Unknown fields aren't kept.
  const extra = await post({ ...R.record, record_id: "00000000-0000-4000-8000-0000000000aa", evil: "x".repeat(100) });
  assert.equal(extra.status, 422, "a changed record_id breaks the seal");
  // Another key for the same copy: refused, sealed or not.
  const { generateKeyPairSync, sign } = await import("node:crypto");
  const k2 = generateKeyPairSync("ed25519");
  const resealed = { ...R.record, record_id: "00000000-0000-4000-8000-0000000000bb" };
  resealed.seal_key = Buffer.from(k2.publicKey.export({ format: "jwk" }).x, "base64url").toString("base64");
  resealed.seal = sign(null, Buffer.from(await sealedText(resealed)), k2.privateKey).toString("base64");
  assert.ok(await sealHolds(resealed));
  let r = await post(resealed);
  assert.equal(r.status, 409);
  assert.equal((await r.json()).error, "seal key changed");
  const { seal, seal_key, ...unsealed } = resealed;
  assert.equal((await post(unsealed)).status, 409);
  // Hostile input.
  assert.equal((await post({ ...R.record, install_id: "../../versions/x" })).status, 422);
  assert.equal((await post({ ...R.record, audio_key_id: "dev-1" })).status, 422);
  assert.equal((await post({ ...R.record, audio_key_id: "../x" })).status, 422);
  assert.equal((await post({ ...R.record, audio_wav: "AAAA" })).status, 422, "both a plain and a locked recording");
  assert.equal((await post({ ...R.record, said_at_ms: Date.now() + 2 * SKEW_MS })).status, 422);
  assert.equal((await post("x".repeat(4 * 1024 * 1024))).status, 413);
  assert.equal((await post("{")).status, 400);
  assert.equal((await post("null")).status, 422);
  assert.equal((await post([])).status, 422);
  // A path with ../ is resolved before routing: it reaches the admin check, which refuses it.
  assert.equal((await worker.fetch(new Request("https://x/v1/agreement/../admin/object?key=a"), env)).status, 401);
  console.log("offline agreement ok");
}
