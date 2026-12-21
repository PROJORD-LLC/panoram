// Checks the service's own rules against Panoram's (node test.mjs).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { isClearAgreement, isClearJoining, isClearJoiningAnswer, clearFor, problem, wavSeconds, signedText, placeOf } from "./src/index.js";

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
v.setUint16(20, 1, true); v.setUint16(22, 1, true); v.setUint32(24, 16000, true); v.setUint16(34, 16, true);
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
