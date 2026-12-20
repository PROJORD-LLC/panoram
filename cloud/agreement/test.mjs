// Checks the service's own rules against Panoram's (node test.mjs).
import assert from "node:assert/strict";
import { isClearAgreement, isClearJoining, wavSeconds, signedText } from "./src/index.js";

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
console.log("ok");
