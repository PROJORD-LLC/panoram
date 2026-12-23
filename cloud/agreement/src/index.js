// Panoram agreement service: proof that someone agreed to Panoram's terms by voice (plan part M).
//
//   POST /v1/agreement     a record from Panoram (agreement.rs) -> { receipt } signed by Projord
//   POST /v1/lesson        a lesson a confirmed copy learned (telemetry.rs lesson), signed with the
//                          copy's pinned key, passed on to Panoram's database (panoram_lesson_add)
//
// Before signing, it checks the record: the audio's fingerprint matches, the clip is a plausible
// length, the notice is one Panoram really shows (its fingerprint is in NOTICES), the terms version
// is the current one (for joining the Training Program, any from TRAINING_TERMS_ACCEPTED_FROM to
// the current one, while copies showing the older terms are in use), it was said after that
// version was published and not in the future, its seal checks out with the copy's first key,
// and its own transcription of the clip (a different model from Panoram's) also hears a clear
// agreement. It never compares voices: no voiceprints are made.
//
// Since agreeing works offline, a record can arrive long after it was said. It comes sealed: the
// copy's own Ed25519 key (kept in the computer's credential store) signs its fields (sealedText),
// and its recording comes locked to Projord's public key (../shared/lock.js), opened here. The
// first key a copy uses is kept (agreements/<install_id>/seal-key.json); later records from that
// copy must carry it. Records without a seal, or with a plain recording, are refused. None of
// this proves a record is real (anyone can make a key and lock a recording); the checks above do
// that.
//
// Every request is rate-limited before any work: per connecting IP (AGREE_LIMIT, LESSON_LIMIT),
// and per copy (COPY_LIMIT, keyed by install_id; for lessons, by the pinned key). Whisper only
// runs on a request that passed them and every cheap check. A copy can keep at most
// MAX_RECORDS records.
//
// Receipts name the key that signed them (key_id, RECEIPT_KEY_ID in wrangler.jsonc), so the
// receipt key can be rotated: Panoram and the tester service keep a public key per key id.
//
// Lessons: only a copy whose terms agreement Projord confirmed (agreements/<install_id>/
// confirmed.json, written with its receipt) can send them, signed with the key pinned for it.
// They go to Panoram's database with the PROJORD_AGREEMENT_LESSONS_KEY secret, which may only call
// panoram_lesson_add; the database caps each copy's lessons a day by that pinned key.
//
// Everything in a request is treated as hostile: the body is capped while it's read, every field
// is checked for type and size before use, base64 and the WAV header are parsed strictly, R2 keys
// are built only from checked UUIDs and fingerprints, only known fields are stored, and nothing
// is served back except JSON (and, to Projord's admin, stored objects as downloads).
//
// Two kinds of record: Panoram's terms (no "kind"), and joining the Training Program
// ("kind": "training"). From notice version 3 the question says you must be 18 or older and the
// answer is just "I agree" (Panoram doesn't ask where the computer is set to the EU, EEA, UK or
// Switzerland). Notice versions 1 and 2 asked for three answers in one clip: 18 or older, living
// outside those places, and agreeing to the Training Program Terms; older copies still send those.
// A third kind, "connector:<slug>", is agreeing to one of Projord's connectors' own terms
// (projord.com/connectors/<slug>/terms/v<N>, Panoram's connectors/terms.rs). Its notice is Pano's
// question, which names the connector's terms and quotes "I agree"; the version agreed to must have
// its own page, and the plain address says which version is in force (none yet: only Projord's
// early copies, TRAINING_EARLY_KEYS, may agree).
// Each kind's receipt is signed under its own label (a connector's names the connector), so one
// can't pass for another; the tester service checks the training receipt.
//
// What's kept, in Projord's private R2 bucket for legal proof, projord-legal. Consent records
// follow Projord's one rule for every product (rule.js): under consents/panoram/ (REC),
//   agreements/<install_id>/<record_id>.json.sealed   the record, with when and from where it
//                                              arrived, sealed to Projord's key
//                                              (PROJORD_LOCK_PUBLIC_KEY) before it's kept
//   agreements/<install_id>/<record_id>.wav.sealed   the answer's audio, still sealed to Projord's
//                                              key as it arrived
//   agreements/<install_id>/<record_id>.receipt.json.sealed   its receipt, sealed
//   training/<install_id>/<record_id>.*        joining the Training Program, the same files
//   connectors/<install_id>/<record_id>.*      a connector's terms, the same files
// Everything sealed is opened only in memory: to check it, to send a lost receipt again, and by
// the admin read below. Records kept before Dec 23, 2026 are plain .json and .receipt.json (they
// are locked, so they can't be sealed in place); both are read. Nothing the purge needs is inside
// a seal: it goes by the key (the install id) and kept_at or the upload time.
// the public pages and notices agreed to, under panoram/versions/ (VERSIONS),
//   notice-<sha256>.txt                        each notice's words, once
//   terms-<version>.html, privacy-<version>.html, tester-terms-<version>.html,
//   connector-<slug>-<version>.html            each page as served, once
// and what's rewritten, under state/panoram/ (not locked):
//   copies/<install_id>/seal-key.json          the copy's first key
//   copies/<install_id>/confirmed.json         its latest confirmed terms agreement
//   purge.json                                 where the daily purge got to
// The bucket's lock rules (Bucket Lock) stop anything under consents/ being changed or deleted
// for six years less a week after it's written (rule.js LOCK_SECONDS), and panoram/versions/
// ever. So every object there is written once (putOnce).
// For a few hours on Dec 23, 2026 records were written under panoram/agreements/ etc. (with
// their own lock rules); POST /v1/admin/move?from=interim copied them to consents/panoram/, and
// purge.js still deletes those first copies on time.
// A record that doesn't check out is not kept. "Delete my data" doesn't delete agreements: they're
// kept for the period in the Privacy Policy, to show the terms were agreed to. Once a day (the
// cron trigger) purge.js deletes every record of a copy whose newest is six years old.
//
// Until it's removed, the old bucket panoram-agreements (OLD_BUCKET: the same layout without
// panoram/, plain .wav recordings, and the copies' files in agreements/<install_id>/) is read when
// something isn't found here. POST /v1/admin/move copies it here (moveOld).
//
// For Projord only, with the PROJORD_AGREEMENT_ADMIN_SECRET as bearer token:
//   GET /v1/admin/agreements?install_id=   every agreement from one copy of Panoram
//   GET /v1/admin/object?key=              read one stored object; a .wav.sealed recording is
//                                          opened (&sealed=1 for the sealed bytes)
//   POST /v1/admin/move?limit=&after=      copy the old bucket here, sealing its recordings
//                                          (&from=interim: the panoram/ copies, see above)
//
// Secrets (npx wrangler secret put ...): PROJORD_AGREEMENT_RECEIPT_KEY (the Ed25519 private key,
// JWK), PROJORD_AGREEMENT_ADMIN_SECRET, PROJORD_LOCK_KEY_<ID> (Projord's X25519 private keys for
// sealed recordings, ../shared/lock.js; PROJORD_LOCK_KEY_P1 at launch), PROJORD_AGREEMENT_LESSONS_KEY
// (its hash is private.job_keys 'lessons'). Until they're retired, the old names (RECEIPT_KEY,
// ADMIN_SECRET, LOCK_KEY_<ID>, LESSONS_KEY, REPORT_KEY) work too (../shared/env.js). Rotation:
// docs/keys.md.
// Vars (wrangler.jsonc): TERMS_VERSION, TERMS_PUBLISHED, NOTICES (allowed notice fingerprints,
// comma-separated), TRAINING_TERMS_VERSION, TRAINING_TERMS_ACCEPTED_FROM, TRAINING_TERMS_PUBLISHED,
// TRAINING_NOTICES, TRAINING_EARLY_KEYS, RECEIPT_KEY_ID, PROJORD_LOCK_PUBLIC_KEY (the public half
// of PROJORD_LOCK_KEY_P1, to seal the old bucket's plain recordings). Bindings: BUCKET
// (projord-legal), OLD_BUCKET (panoram-agreements), AGREE_LIMIT, COPY_LIMIT, LESSON_LIMIT
// (Cloudflare rate limits).

import { purge, report } from "./purge.js";
import { copyConsents, purgeConsents } from "./consent.js";
import { CONSENTS, STATE } from "./rule.js";
import { isSealed, openBytes, publicKey, sealBytes } from "../../shared/lock.js";
import { envFirst } from "../../shared/env.js";

const TERMS_URL = "https://www.projord.com/panoram/terms";
const PRIVACY_URL = "https://www.projord.com/panoram/privacy";
const TESTER_TERMS_URL = "https://www.projord.com/panoram/training-terms";
const TRAINING = "training";
const CONNECTORS_URL = "https://www.projord.com/connectors/";
const CONNECTOR = /^connector:([a-z0-9]+(?:-[a-z0-9]+)*)$/;
const MAX_BODY = 3 * 1024 * 1024;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const HEX64 = /^[0-9a-f]{64}$/;
// Received more than this long after it was said (by the computer's clock): marked as sent late.
const LATE_MS = 10 * 60 * 1000;
// How far a computer's clock may be off: a record said more than this before its terms version
// was published, or this far in the future, is refused.
export const SKEW_MS = 24 * 3600 * 1000;
// The longest recording: 40 seconds of 16 kHz 16-bit audio, and the WAV header.
const MAX_WAV = 44 + 40 * 32000;
const B64 = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;
// The most records one copy can have kept: agreeing again each time the terms change, and a few
// retries, fit far below it.
export const MAX_RECORDS = 40;
// A lesson's signature is good for this long after it was made (by the computer's clock).
export const LESSON_SKEW_MS = 10 * 60 * 1000;

const HEADERS = { "content-type": "application/json", "x-content-type-options": "nosniff", "cache-control": "no-store" };
const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: HEADERS });
const fail = (status, error) => json({ error }, status);
const enc = new TextEncoder();
const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
const sha256 = async (bytes) => hex(await crypto.subtle.digest("SHA-256", bytes));
/** Strict base64 to bytes, or null. */
export const fromB64 = (s) => {
  if (typeof s !== "string" || !B64.test(s)) return null;
  try {
    return Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
  } catch {
    return null;
  }
};
// In pieces: a recording is too long to pass as one list of arguments.
export const toB64 = (buf) => {
  const bytes = new Uint8Array(buf);
  let out = "";
  for (let i = 0; i < bytes.length; i += 0x8000) out += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(out);
};

// --- Where things are kept -----------------------------------------------------------------------

/** Panoram's consent records, its pages, and what it rewrites, in projord-legal. */
export const REC = `${CONSENTS}panoram/`;
export const VERSIONS = "panoram/versions/";
export const COPIES = `${STATE}panoram/copies/`;
const OLD_COPY_FILE = /^agreements\/([^/]+)\/(seal-key|confirmed)\.json$/;
const RECORDS = /^(agreements|training|connectors)\//;

/** The old bucket's key for a key here, or null when it has none. */
export function oldKeyOf(key) {
  if (key.startsWith(COPIES)) {
    const [id, file] = key.slice(COPIES.length).split("/");
    return `agreements/${id}/${file}`;
  }
  if (key.startsWith(VERSIONS)) return `versions/${key.slice(VERSIONS.length)}`;
  if (key.startsWith(REC)) return key.slice(REC.length).replace(/\.wav\.sealed$/, ".wav").replace(/\.json\.sealed$/, ".json");
  return null;
}

/** The key here for a key in the old bucket, or null for what isn't moved (its purge state). */
export function newKeyOf(old) {
  const m = OLD_COPY_FILE.exec(old);
  if (m) return `${COPIES}${m[1]}/${m[2]}.json`;
  if (old.startsWith("versions/")) return VERSIONS + old.slice("versions/".length);
  if (RECORDS.test(old)) return REC + old.replace(/\.wav$/, ".wav.sealed");
  return null;
}

/** The key now for a copy written under panoram/ on Dec 23, 2026, or null. */
export function interimKeyOf(key) {
  if (!key.startsWith("panoram/")) return null;
  const rest = key.slice("panoram/".length);
  if (rest.startsWith("copies/")) return COPIES + rest.slice("copies/".length);
  return RECORDS.test(rest) ? REC + rest : null;
}

/** An object here, else (until it's removed) the old bucket's. */
async function read(env, key) {
  const o = await env.BUCKET.get(key);
  if (o || !env.OLD_BUCKET) return o;
  const old = oldKeyOf(key);
  return old ? env.OLD_BUCKET.get(old) : null;
}

/** Whether an object is kept, here or in the old bucket. */
async function exists(env, key) {
  if (await env.BUCKET.head(key)) return true;
  const old = env.OLD_BUCKET && oldKeyOf(key);
  return old ? !!(await env.OLD_BUCKET.head(old)) : false;
}

/** A kept JSON object, sealed or (kept before Dec 23, 2026) plain, opened in memory. */
export async function openJson(env, o) {
  const b = new Uint8Array(await o.arrayBuffer());
  return JSON.parse(new TextDecoder().decode(isSealed(b) ? await openBytes(env, b) : b));
}

/** `value` as JSON sealed to Projord's key (PROJORD_LOCK_PUBLIC_KEY), checked to open again to
 * the same text before it's kept: a locked file that can't be opened could never be replaced.
 * Throws without the key or when it doesn't open. */
export async function sealJson(env, value) {
  const to = publicKey(env, "PROJORD_LOCK_PUBLIC_KEY");
  if (!to) throw new Error("PROJORD_LOCK_PUBLIC_KEY isn't set");
  const text = JSON.stringify(value, null, 2);
  const body = await sealBytes(to, enc.encode(text));
  if (new TextDecoder().decode(await openBytes(env, body)) !== text) throw new Error("a sealed record didn't open");
  return { body, options: { httpMetadata: { contentType: "application/octet-stream" }, customMetadata: { key_id: to.id } } };
}

/** Writes an object unless one is already kept here: a locked object can't be written again. */
async function putOnce(env, key, body, options) {
  if (await env.BUCKET.head(key)) return false;
  await env.BUCKET.put(key, body, options);
  return true;
}

// --- The same check as Panoram's (agreement.rs is_clear_agreement) --------------------------------

const PHRASES = new Set([
  "i agree",
  "yes i agree",
  "i agree to the terms",
  "i agree to them",
  "i agree to both",
  "i agree to the terms of use and privacy policy",
  "i agree to the terms of use and the privacy policy",
  "i accept",
  "yes i accept",
  "i accept the terms",
  "i accept them",
]);
const LEADING = new Set(["hey", "pano", "panno", "panoram", "panorama", "um", "uh", "erm", "er", "hmm"]);
const FILLER = new Set(["um", "uh", "erm"]);

export function normalize(heard) {
  const words = String(heard)
    .toLowerCase()
    .replace(/[\u2018\u2019]/g, "'")
    .split(/[^\p{L}\p{N}']+/u)
    .filter(Boolean);
  let i = 0;
  while (i < words.length && LEADING.has(words[i])) i++;
  return words
    .slice(i)
    .filter((w) => !FILLER.has(w))
    .join(" ");
}

export const isClearAgreement = (heard) => PHRASES.has(normalize(heard));

// --- The same check as Panoram's for joining the Training Program (training_voice.rs) ----------

const AGE = [
  "i'm 18 or older", "i am 18 or older", "yes i'm 18 or older", "yes i am 18 or older", "i'm 18 or over",
  "i am 18 or over", "i'm over 18", "i am over 18", "yes i'm over 18", "yes i am over 18",
];
const COUNTRY = [
  "i live outside them", "yes i live outside them", "i live outside of them", "i live outside those places",
  "i live outside all of them", "i don't live in any of them", "i do not live in any of them", "i don't live there",
  "i do not live there",
];
const TRAINING_AGREE = new Set(["i agree", "yes i agree", "i agree to the terms", "i agree to them", "i accept", "yes i accept"]);

/** Notice versions 1 and 2: all three answers, one after another: 18 or older, outside those
 * places, I agree. */
export function isClearJoining(heard) {
  const w = normalize(heard)
    .split(" ")
    .map((x) => (x === "eighteen" ? "18" : x))
    .join(" ");
  return AGE.some((a) => {
    if (!w.startsWith(a + " ")) return false;
    const r = w.slice(a.length + 1);
    return COUNTRY.some((c) => r.startsWith(c + " ") && TRAINING_AGREE.has(r.slice(c.length + 1)));
  });
}

// From this notice version on, one answer: only the words the question asks for (training_voice.rs AGREE).
const SINGLE_ANSWER_FROM = 3;
const JOIN_AGREE = new Set(["i agree", "yes i agree"]);

/** Notice version 3 on: "I agree" or "Yes, I agree", nothing else. */
export const isClearJoiningAnswer = (heard) => JOIN_AGREE.has(normalize(heard));

const isTraining = (rec) => rec.kind === TRAINING;
/** The connector a record agrees to the terms of ("connector:<slug>"), or null. */
export const connectorSlug = (rec) => {
  const m = CONNECTOR.exec(typeof rec?.kind === "string" ? rec.kind : "");
  return m && m[1].length <= 64 ? m[1] : null;
};
/** Where a record of this kind is kept. */
const folderOf = (rec) => (isTraining(rec) ? "training" : connectorSlug(rec) ? "connectors" : "agreements");
const singleAnswer = (rec) => isTraining(rec) && rec.notice_version >= SINGLE_ANSWER_FROM;
export const clearFor = (rec, heard) =>
  !isTraining(rec) ? isClearAgreement(heard) : singleAnswer(rec) ? isClearJoiningAnswer(heard) : isClearJoining(heard);

// --- Checks ------------------------------------------------------------------------------------

/** Seconds of sound in a 16 kHz mono 16-bit WAV exactly as Panoram writes it (agreement.rs
 * wav_16k: a 44-byte header, then the samples and nothing else), or null if it isn't one. */
export function wavSeconds(bytes) {
  if (!(bytes instanceof Uint8Array) || bytes.length < 44 || bytes.length > MAX_WAV) return null;
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const tag = (o) => String.fromCharCode(bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]);
  if (tag(0) !== "RIFF" || tag(8) !== "WAVE" || tag(12) !== "fmt " || tag(36) !== "data") return null;
  if (v.getUint32(16, true) !== 16 || v.getUint16(20, true) !== 1 || v.getUint16(22, true) !== 1) return null;
  if (v.getUint32(24, true) !== 16000 || v.getUint32(28, true) !== 32000) return null;
  if (v.getUint16(32, true) !== 2 || v.getUint16(34, true) !== 16) return null;
  const len = v.getUint32(40, true);
  if (len !== bytes.length - 44 || len % 2 !== 0 || v.getUint32(4, true) !== 36 + len) return null;
  return len / 32000;
}

// --- The seal (Panoram's sign.rs; agreement.rs Record::sealed_text) -------------------------------

const sha256Text = (t) => sha256(enc.encode(t == null ? "" : String(t)));

export async function sealedText(r) {
  return [
    "panoram-record-v1",
    r.kind || "",
    r.record_id,
    r.install_id,
    await sha256Text(r.account_id),
    await sha256Text(r.app_version),
    await sha256Text(r.os),
    await sha256Text(r.arch),
    await sha256Text(r.language),
    r.terms_version,
    r.notice_version,
    r.notice_sha256,
    await sha256Text(r.transcript),
    r.said_at_ms,
    r.audio_sha256,
    r.audio_key_id || "",
    await sha256Text(r.audio_locked),
    await sha256Text(r.audio_wav),
  ].join("|");
}

/** Whether the record's seal is its seal_key's signature of its fields. */
export async function sealHolds(rec) {
  return signedBy(rec.seal_key, rec.seal, await sealedText(rec));
}

/** Whether `sigB64` is the Ed25519 key `keyB64`'s signature of `text`. */
export async function signedBy(keyB64, sigB64, text) {
  const key = fromB64(keyB64);
  const sig = fromB64(sigB64);
  if (!key || key.length !== 32 || !sig || sig.length !== 64) return false;
  try {
    const k = await crypto.subtle.importKey("raw", key, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, k, sig, enc.encode(text));
  } catch {
    return false;
  }
}

/** The key id written in a sealed file's header (../shared/lock.js), or null. */
export function sealedKeyId(b) {
  if (!isSealed(b) || b.length < 6) return null;
  const n = b[5];
  return b.length > 6 + n ? new TextDecoder().decode(b.slice(6, 6 + n)) : null;
}

/** The plain recording, from the locked one, or null. */
export async function recording(rec, env) {
  // Sealed to the key the record names (its seal covers audio_key_id); the caller checks the
  // opened recording against audio_sha256.
  const b = fromB64(rec.audio_locked);
  if (!b || b.length > MAX_WAV + 4096 || sealedKeyId(b) !== rec.audio_key_id) return null;
  try {
    const wav = await openBytes(env, b);
    return wav.length <= MAX_WAV ? wav : null;
  } catch {
    return null;
  }
}

/** The oldest terms version a record of this kind still gets a receipt for: for joining the
 * Training Program TRAINING_TERMS_ACCEPTED_FROM (empty or above the current: the current one),
 * for Panoram's terms the current one. */
export function acceptedFrom(rec, env) {
  const current = Number(isTraining(rec) ? env.TRAINING_TERMS_VERSION : env.TERMS_VERSION);
  if (!isTraining(rec)) return current;
  const from = Number(env.TRAINING_TERMS_ACCEPTED_FROM);
  return Number.isInteger(from) && from > 0 && from <= current ? from : current;
}

/** Why `said_at_ms` can't be right for this record's terms, or null. */
export function clockProblem(rec, env, now) {
  if (rec.said_at_ms > now + SKEW_MS) return "said in the future";
  const published = Date.parse((isTraining(rec) ? env.TRAINING_TERMS_PUBLISHED : env.TERMS_PUBLISHED) || "");
  const current = Number(isTraining(rec) ? env.TRAINING_TERMS_VERSION : env.TERMS_VERSION);
  if (rec.terms_version === current && Number.isFinite(published) && rec.said_at_ms < published - SKEW_MS)
    return "said before these terms were published";
  return null;
}

/** Why a record can't be accepted as sent, or null. Doesn't look at the audio's words. */
export async function problem(rec, env) {
  const s = (v, max) => typeof v === "string" && v.length > 0 && v.length <= max;
  const n = (v) => Number.isInteger(v) && v >= 0;
  if (!rec || typeof rec !== "object") return "not a record";
  if (rec.kind != null && rec.kind !== TRAINING && !connectorSlug(rec)) return "unknown kind";
  if (!UUID.test(rec.record_id || "") || !UUID.test(rec.install_id || "")) return "bad ids";
  if (rec.account_id != null && !s(rec.account_id, 64)) return "bad account";
  if (![rec.app_version, rec.os, rec.arch, rec.language].every((v) => s(v, 32))) return "bad details";
  if (!n(rec.terms_version) || !n(rec.notice_version) || !n(rec.said_at_ms)) return "bad numbers";
  if (!HEX64.test(rec.notice_sha256 || "") || !HEX64.test(rec.audio_sha256 || "")) return "bad fingerprints";
  if (!s(rec.notice_text, 4000) || !s(rec.transcript, 300)) return "missing parts";
  // The recording: locked to one of Projord's keys, never plain.
  if (rec.audio_wav != null) return "recording not locked";
  if (!s(rec.audio_locked, MAX_BODY) || !s(rec.audio_key_id, 32) || !/^[a-z0-9-]+$/.test(rec.audio_key_id))
    return "missing parts";
  // The seal: always, and the right shape.
  if (!s(rec.seal, 100) || !s(rec.seal_key, 60)) return "bad seal";
  if ((await sha256(enc.encode(rec.notice_text))) !== rec.notice_sha256) return "notice doesn't match its fingerprint";
  if (connectorSlug(rec)) {
    // Pano's question about a connector: it quotes the legal "I agree" (and nothing else).
    const quotes = rec.notice_text.split("\u201c").length - 1;
    if (!rec.notice_text.includes("\u201cI agree\u201d") || quotes > 2) return "not a notice Panoram shows";
  } else {
    const allowed = String((isTraining(rec) ? env.TRAINING_NOTICES : env.NOTICES) || "").split(",").map((x) => x.trim());
    if (!allowed.includes(rec.notice_sha256)) return "not a notice Panoram shows";
  }
  if (!clearFor(rec, rec.transcript)) return "the transcript isn't a clear agreement";
  return null;
}

// --- Keeping each version once -----------------------------------------------------------------

async function keepOnce(env, key, body) {
  if (await exists(env, key)) return;
  await putOnce(env, key, body);
}

/** The version a Training Program Terms page shows in its header ("Version 5 · Effective ..."), or
 * null when it shows none. */
export function pageVersion(html) {
  const m = /class="legal-date"[^>]*>\s*Version (\d+)\b/.exec(String(html));
  return m ? Number(m[1]) : null;
}

/** Each terms version's own permanent page: the plain address plus this, with {version} replaced
 * (projord.com/panoram/training-terms/v5). The plain address shows the latest released version.
 * Panoram and projord.com use the same pattern. */
export const VERSIONED_PAGE = "/v{version}";
export const versionedUrl = (url, version) => url + VERSIONED_PAGE.replace("{version}", String(version));

/** A page's text if it can be read and shows `version` in its header, else null. */
async function pageShowing(url, version) {
  try {
    const res = await fetch(url, { cf: { cacheTtl: 0 } });
    if (!res.ok) return null;
    const text = await res.text();
    return pageVersion(text) === version ? text : null;
  } catch {
    return null;
  }
}

/** The pages agreed to, kept once per version. Returns their fingerprints.
 * Each version's own page (versionedUrl) is read first, and kept if it shows that version.
 * Without one, the plain address is read: a Training Program Terms page is kept under a version
 * only if it shows that version (Panoram's terms and privacy pages show none, and are kept as
 * served). If an older version's page was never kept and the plain page has moved on, the record
 * is kept without it, marked page_archived: false with the version the page showed. If the plain
 * page shows an older version (or none), `version` isn't published yet: `unpublished` is set, and
 * the caller accepts the record only from an early copy (earlyCopy()). */
async function keepPages(env, version, training) {
  const out = {};
  const pages = training ? [["tester-terms", TESTER_TERMS_URL]] : [["terms", TERMS_URL], ["privacy", PRIVACY_URL]];
  for (const [name, url] of pages) {
    const key = `${VERSIONS}${name}-${version}.html`;
    let stored = await read(env, key);
    if (!stored) {
      let text = await pageShowing(versionedUrl(url, version), version);
      if (text == null) {
        const res = await fetch(url, { cf: { cacheTtl: 0 } });
        if (!res.ok) throw new Error(`couldn't read ${url}`);
        text = await res.text();
        if (training) {
          const seen = pageVersion(text);
          if (seen !== version) {
            if (seen == null || seen < version) out.unpublished = true;
            else console.error(`${url} shows version ${seen}, not ${version}: record kept without the page`);
            out.page_archived = false;
            out.page_version_seen = seen;
            continue;
          }
        }
      }
      const page = text;
      await putOnce(env, key, page, { customMetadata: { fetched: new Date().toISOString() } });
      stored = { text: async () => page };
    }
    out[`${name.replace("-", "_")}_sha256`] = await sha256(enc.encode(await stored.text()));
  }
  return out;
}

/** Whether the record comes from one of Projord's own copies (its seal key is in
 * TRAINING_EARLY_KEYS), which may agree to Training Terms before their page is published. The seal
 * key is the one identity a record proves: only the copy holding its private half can seal with it,
 * and the copy's first key is pinned. (account_id is only what the copy says.) */
export const earlyCopy = (rec, env) =>
  String(env.TRAINING_EARLY_KEYS || "").split(",").map((x) => x.trim()).filter(Boolean).includes(rec.seal_key);

export const NOT_PUBLISHED = "These Training Terms aren't published yet; please use the released Panoram.";
export const CONNECTOR_NOT_PUBLISHED = "These terms aren't in effect yet; please use the released Panoram.";

/** A connector's terms page for `version`: kept once, if its own page shows that version.
 * { missing } when it doesn't (not published, or Projord's side is behind); otherwise its
 * fingerprint, and from the plain address which version is in force: `newer` when a later one is
 * (the record is kept, without a receipt), `unpublished` when none or an older one is. */
export async function connectorPages(env, slug, version) {
  const key = `${VERSIONS}connector-${slug}-${version}.html`;
  let stored = await read(env, key);
  if (!stored) {
    const text = await pageShowing(versionedUrl(`${CONNECTORS_URL}${slug}/terms`, version), version);
    if (text == null) return { missing: true };
    await putOnce(env, key, text, { customMetadata: { fetched: new Date().toISOString() } });
    stored = { text: async () => text };
  }
  const out = { connector_terms_sha256: await sha256(enc.encode(await stored.text())) };
  let seen = null;
  try {
    const res = await fetch(`${CONNECTORS_URL}${slug}/terms`, { cf: { cacheTtl: 0 } });
    if (res.ok) seen = pageVersion(await res.text());
  } catch {
    // Unreadable: treated as not in force yet.
  }
  if (seen != null && seen > version) out.newer = seen;
  else if (seen == null || seen < version) out.unpublished = true;
  return out;
}

// --- The receipt -------------------------------------------------------------------------------

// The key id is signed too, so a receipt can't be moved to another key's id.
export const signedText = (r) =>
  `${r.kind === TRAINING ? "panoram-training-v2" : connectorSlug(r) ? `panoram-connector-v1:${connectorSlug(r)}` : "panoram-agreement-v2"}|${r.key_id}|${r.record_id}|${r.install_id}|${r.terms_version}|${r.notice_version}|${r.audio_sha256}|${r.confirmed_at_ms}`;

/** The id of the key receipts are signed with now (RECEIPT_KEY_ID): lowercase letters and digits. */
export function receiptKeyId(env) {
  const id = String(env.RECEIPT_KEY_ID || "");
  if (!/^[a-z0-9]{1,16}$/.test(id)) throw new Error("RECEIPT_KEY_ID isn't set");
  return id;
}

async function signReceipt(env, r) {
  const key = await crypto.subtle.importKey("jwk", JSON.parse(envFirst(env, "PROJORD_AGREEMENT_RECEIPT_KEY", "RECEIPT_KEY")), { name: "Ed25519" }, false, ["sign"]);
  return toB64(await crypto.subtle.sign({ name: "Ed25519" }, key, enc.encode(signedText(r))));
}

// --- Routes ------------------------------------------------------------------------------------

/**
 * Where Cloudflare saw the request from: country and state or province code ("US", "IL"). Sent
 * back beside the receipt so Panoram can tell where its voice print may be offered; nothing new
 * is asked of Panoram for it, and it isn't part of the signed receipt.
 */
export function placeOf(request) {
  const cf = request.cf || {};
  return { country: String(cf.country || ""), region: String(cf.regionCode || "") };
}

/** The request's body as text, read no further than `max` bytes; null if it's longer. */
export async function readCapped(request, max) {
  const len = Number(request.headers.get("content-length") || 0);
  if (len > max) return null;
  if (!request.body) return "";
  const reader = request.body.getReader();
  const parts = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) {
      await reader.cancel().catch(() => {});
      return null;
    }
    parts.push(value);
  }
  const all = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.byteLength;
  }
  return new TextDecoder("utf-8", { fatal: false }).decode(all);
}

/** Only these fields of a record are stored (with what the service adds). */
const KEPT = [
  "kind", "record_id", "install_id", "account_id", "app_version", "os", "arch", "language", "terms_version",
  "notice_version", "notice_sha256", "transcript", "said_at_ms", "audio_sha256", "audio_key_id", "seal_key", "seal",
];

/** Whether `limiter` lets `key` through now. A missing binding refuses: a rate limit that isn't
 * set up must never mean no limit. */
export async function allowed(limiter, key) {
  if (!limiter) return false;
  try {
    return (await limiter.limit({ key })).success === true;
  } catch {
    return false;
  }
}

const ipOf = (request) => request.headers.get("cf-connecting-ip") || "unknown";

async function agree(request, env) {
  // Before anything is read: per connecting IP.
  if (!(await allowed(env.AGREE_LIMIT, ipOf(request)))) return fail(429, "too many requests");
  const text = await readCapped(request, MAX_BODY);
  if (text == null) return fail(413, "too large");
  let rec;
  try {
    rec = JSON.parse(text);
  } catch {
    return fail(400, "not JSON");
  }
  const why = await problem(rec, env);
  if (why) return fail(422, why);

  // The cheap checks first, before any audio is opened or heard.
  const now = Date.now();
  const connector = connectorSlug(rec);
  // A connector's versions come from its pages (below), not from vars.
  const current = connector ? rec.terms_version : Number(isTraining(rec) ? env.TRAINING_TERMS_VERSION : env.TERMS_VERSION);
  if (rec.terms_version > current || (connector && rec.terms_version < 1)) return fail(422, "unknown terms version");
  // Terms a receipt is still given for: the current ones, or for joining, older ones still shown.
  let accepted = connector ? true : rec.terms_version >= acceptedFrom(rec, env);
  const late = connector ? (rec.said_at_ms > now + SKEW_MS ? "said in the future" : null) : clockProblem(rec, env, now);
  if (late) return fail(422, late);
  if (!(await sealHolds(rec))) return fail(422, "seal doesn't check out");
  if (!(await allowed(env.COPY_LIMIT, rec.install_id))) return fail(429, "too many requests");
  // The copy's first key: later records from the copy must carry the same one.
  const pinKey = `${COPIES}${rec.install_id}/seal-key.json`;
  const pinned = await read(env, pinKey);
  const pin = pinned ? await pinned.json() : null;
  if (pin && pin.seal_key !== rec.seal_key) return fail(409, "seal key changed");

  // Sent again after a lost answer: the same receipt, before any more work.
  const base = `${REC}${folderOf(rec)}/${rec.install_id}/${rec.record_id}`;
  if ((await exists(env, `${base}.json.sealed`)) || (await exists(env, `${base}.json`))) {
    const r = (await read(env, `${base}.receipt.json.sealed`)) || (await read(env, `${base}.receipt.json`));
    return r ? json({ receipt: await openJson(env, r), place: placeOf(request) }) : fail(409, "outdated");
  }
  // A copy keeps only so many records (here and, until it's removed, in the old bucket).
  const folder = `${folderOf(rec)}/${rec.install_id}/`;
  const limit = MAX_RECORDS * 3 + 5;
  const held = new Set((await env.BUCKET.list({ prefix: REC + folder, limit })).objects.map((o) => o.key.slice(REC.length)));
  if (env.OLD_BUCKET) for (const o of (await env.OLD_BUCKET.list({ prefix: folder, limit })).objects) held.add(o.key);
  if ([...held].filter((k) => /\.json(\.sealed)?$/.test(k) && !/\.receipt\.json(\.sealed)?$|\/(seal-key|confirmed)\.json$/.test(k)).length >= MAX_RECORDS)
    return fail(429, "too many records from this copy");

  // The pages agreed to, before the audio is heard: terms whose page isn't live yet are refused,
  // except from Projord's own copies.
  let pages;
  if (connector) {
    pages = await connectorPages(env, connector, rec.terms_version);
    if (pages.missing) return fail(422, "unknown terms version");
    if (pages.newer) accepted = false;
  } else {
    pages = accepted ? await keepPages(env, rec.terms_version, isTraining(rec)) : {};
  }
  if (pages.unpublished) {
    if (!earlyCopy(rec, env)) return fail(409, connector ? CONNECTOR_NOT_PUBLISHED : NOT_PUBLISHED);
    delete pages.unpublished;
    pages.accepted_early = true;
  }

  const audio = await recording(rec, env);
  if (!audio) return fail(422, "bad audio");
  if ((await sha256(audio)) !== rec.audio_sha256) return fail(422, "audio doesn't match its fingerprint");
  const secs = wavSeconds(audio);
  // Three answers take a while to say; one "I agree" doesn't.
  const longAnswer = isTraining(rec) && !singleAnswer(rec);
  if (secs == null || secs < (longAnswer ? 1.5 : 0.3) || secs > (isTraining(rec) ? 40 : 25))
    return fail(422, "not a plausible answer");

  // Projord's own hearing of the clip, by a different model from Panoram's.
  let heard = "";
  try {
    const out = await env.AI.run("@cf/openai/whisper-large-v3-turbo", { audio: toB64(audio), language: "en" });
    heard = (out && typeof out.text === "string" && out.text) || "";
  } catch (e) {
    return fail(503, "couldn't transcribe");
  }
  if (!clearFor(rec, heard)) return fail(422, "no clear agreement heard");

  const kept = Object.fromEntries(KEPT.filter((k) => rec[k] != null).map((k) => [k, rec[k]]));
  const stored = {
    ...kept,
    ...pages,
    audio_was_locked: true,
    received_at_ms: now,
    sent_late: now - rec.said_at_ms > LATE_MS,
    clock_gap_ms: now - rec.said_at_ms,
    ip: request.headers.get("cf-connecting-ip") || "",
    country: (request.cf && request.cf.country) || "",
    user_agent: (request.headers.get("user-agent") || "").slice(0, 200),
    projord_transcript: heard.trim().slice(0, 1000),
    audio_seconds: secs,
    status: accepted ? "confirmed" : "outdated",
  };
  // The receipt, then the record and receipt sealed before either is kept: never kept plain.
  let receipt = null;
  if (accepted) {
    receipt = {
      ...(isTraining(rec) || connector ? { kind: rec.kind } : {}),
      key_id: receiptKeyId(env),
      record_id: rec.record_id,
      install_id: rec.install_id,
      terms_version: rec.terms_version,
      notice_version: rec.notice_version,
      audio_sha256: rec.audio_sha256,
      confirmed_at_ms: now,
    };
    receipt.signature = await signReceipt(env, receipt);
  }
  let sealedRecord, sealedReceipt;
  try {
    sealedRecord = await sealJson(env, stored);
    sealedReceipt = receipt && (await sealJson(env, receipt));
  } catch {
    return fail(503, "couldn't keep the record");
  }

  if (!pin)
    await putOnce(env, pinKey, JSON.stringify({ seal_key: rec.seal_key, first_record_id: rec.record_id, at_ms: now }), {
      httpMetadata: { contentType: "application/json" },
    });
  await keepOnce(env, `versions/notice-${rec.notice_sha256}.txt`, rec.notice_text);
  // The recording as it arrived, sealed to Projord's key (recording() checked it opens).
  await putOnce(env, `${base}.wav.sealed`, fromB64(rec.audio_locked), {
    httpMetadata: { contentType: "application/octet-stream" },
    customMetadata: { key_id: rec.audio_key_id },
  });
  await putOnce(env, `${base}.json.sealed`, sealedRecord.body, sealedRecord.options);

  // Kept as a true record of what was agreed, but not for terms still accepted: no receipt.
  if (!accepted) return fail(409, "outdated");
  await putOnce(env, `${base}.receipt.json.sealed`, sealedReceipt.body, sealedReceipt.options);
  // The copy's terms agreement is confirmed: from now on it may send lessons, signed with its key.
  if (!rec.kind)
    await env.BUCKET.put(
      `${COPIES}${rec.install_id}/confirmed.json`,
      JSON.stringify({ seal_key: rec.seal_key, record_id: rec.record_id, terms_version: rec.terms_version, at_ms: now }),
      { httpMetadata: { contentType: "application/json" } },
    );
  return json({ receipt, place: placeOf(request) });
}

// --- Lessons -----------------------------------------------------------------------------------

const LESSON_SOURCES = new Set(["correction", "retry", "faster"]);

/** What a copy signs when it sends a lesson (telemetry.rs lesson_text): the variable-length
 * fields by fingerprint, so no field can run into the next. */
export async function lessonText(l) {
  return [
    "panoram-lesson-v1",
    l.install_id,
    await sha256Text(l.app),
    await sha256Text(l.lesson),
    l.source,
    await sha256Text(l.app_version),
    await sha256Text(l.os),
    l.sent_at_ms,
  ].join("|");
}

/** Why a lesson can't be accepted as sent (its shape only), or null. */
export function lessonProblem(l, now) {
  const s = (v, min, max) => typeof v === "string" && [...v].length >= min && [...v].length <= max;
  if (!l || typeof l !== "object" || Array.isArray(l)) return "not a lesson";
  if (!UUID.test(l.install_id || "")) return "bad ids";
  if (!s(l.app, 1, 64) || !s(l.lesson, 12, 400) || !LESSON_SOURCES.has(l.source)) return "bad lesson";
  if (!s(l.app_version, 1, 32) || !s(l.os, 1, 16)) return "bad details";
  if (!Number.isInteger(l.sent_at_ms) || Math.abs(now - l.sent_at_ms) > LESSON_SKEW_MS) return "stale";
  if (!s(l.seal, 1, 100)) return "bad seal";
  return null;
}

/** Whether `seal` is the copy's pinned key's signature of the lesson. */
export async function lessonSealHolds(l, sealKey) {
  return signedBy(sealKey, l.seal, await lessonText(l));
}

async function lesson(request, env) {
  if (!(await allowed(env.LESSON_LIMIT, ipOf(request)))) return fail(429, "too many requests");
  const text = await readCapped(request, 8 * 1024);
  if (text == null) return fail(413, "too large");
  let l;
  try {
    l = JSON.parse(text);
  } catch {
    return fail(400, "not JSON");
  }
  const now = Date.now();
  const why = lessonProblem(l, now);
  if (why) return fail(422, why);
  // Only a copy Projord confirmed, with the key pinned for it.
  const [pinned, confirmed] = await Promise.all([
    read(env, `${COPIES}${l.install_id}/seal-key.json`),
    read(env, `${COPIES}${l.install_id}/confirmed.json`),
  ]);
  const pin = pinned ? await pinned.json() : null;
  const ok = confirmed ? await confirmed.json() : null;
  if (!pin || !ok || ok.seal_key !== pin.seal_key) return fail(403, "not a confirmed copy");
  if (!(await lessonSealHolds(l, pin.seal_key))) return fail(403, "seal doesn't check out");
  // The copy is its pinned key, whatever IP it comes from.
  const copy = await sha256Text(pin.seal_key);
  if (!(await allowed(env.COPY_LIMIT, `lesson:${copy}`))) return fail(429, "too many requests");
  const lessonsKey = envFirst(env, "PROJORD_AGREEMENT_LESSONS_KEY", "LESSONS_KEY");
  if (!lessonsKey || !env.SUPABASE_URL) return fail(503, "lessons aren't set up");
  const res = await fetch(`${env.SUPABASE_URL}/rest/v1/rpc/panoram_lesson_add`, {
    method: "POST",
    headers: { apikey: env.SUPABASE_PUBLISHABLE_KEY, "content-type": "application/json" },
    body: JSON.stringify({
      p_key: lessonsKey,
      p_copy: copy,
      p_install_id: l.install_id,
      p_app: l.app,
      p_lesson: l.lesson,
      p_source: l.source,
      p_app_version: l.app_version,
      p_os: l.os,
    }),
  });
  if (res.ok) return json({ sent: true });
  const body = await res.text();
  if (/too many lessons/.test(body)) return fail(429, "too many lessons from this copy today");
  console.error("lesson insert", res.status, body.slice(0, 300));
  return fail(502, "couldn't store the lesson");
}

/** Projord's own bearer token is right (compared in constant time). */
async function isAdmin(request, env) {
  const secret = envFirst(env, "PROJORD_AGREEMENT_ADMIN_SECRET", "ADMIN_SECRET");
  if (!secret) return false;
  const got = enc.encode((request.headers.get("authorization") || "").replace(/^Bearer /, ""));
  const a = await crypto.subtle.digest("SHA-256", got);
  const b = await crypto.subtle.digest("SHA-256", enc.encode(secret));
  return crypto.subtle.timingSafeEqual(a, b);
}

async function adminRoute(request, env, url) {
  if (url.pathname === "/v1/admin/move") return request.method === "POST" ? json(await moveOld(env, url)) : fail(405, "method");
  if (request.method !== "GET") return fail(405, "method");
  if (url.pathname === "/v1/admin/agreements") {
    const id = url.searchParams.get("install_id") || "";
    if (!UUID.test(id)) return fail(400, "bad install_id");
    const objects = [];
    for (const prefix of [`${REC}agreements/${id}/`, `${REC}training/${id}/`, `${REC}connectors/${id}/`, `${COPIES}${id}/`]) {
      const list = await env.BUCKET.list({ prefix });
      objects.push(...list.objects.map((o) => ({ key: o.key, size: o.size, uploaded: o.uploaded })));
    }
    // Until it's removed, what's only in the old bucket, under the key it has here.
    if (env.OLD_BUCKET) {
      const here = new Set(objects.map((o) => o.key));
      for (const folder of [`agreements/${id}/`, `training/${id}/`, `connectors/${id}/`]) {
        const list = await env.OLD_BUCKET.list({ prefix: folder });
        for (const o of list.objects) {
          const key = newKeyOf(o.key);
          if (key && !here.has(key)) objects.push({ key, size: o.size, uploaded: o.uploaded, old_bucket: true });
        }
      }
    }
    return json({ objects });
  }
  if (url.pathname === "/v1/admin/object") {
    const key = url.searchParams.get("key") || "";
    if (!key || key.length > 300 || key.includes("..") || key.startsWith("/") || /[\\\0-\x1f]/.test(key)) return fail(400, "bad key");
    const o = await read(env, key);
    if (!o) return fail(404, "not found");
    const download = { "content-disposition": "attachment", "x-content-type-options": "nosniff", "cache-control": "no-store" };
    // A sealed recording or record is opened here, in memory, for Projord only; &sealed=1 gives
    // the sealed bytes. The old bucket's are already plain.
    if (key.endsWith(".sealed") && url.searchParams.get("sealed") !== "1") {
      const bytes = new Uint8Array(await o.arrayBuffer());
      const plain = isSealed(bytes) ? await openBytes(env, bytes) : bytes;
      const type = key.endsWith(".wav.sealed") ? "audio/wav" : key.endsWith(".json.sealed") ? "application/json" : "application/octet-stream";
      return new Response(plain, { headers: { "content-type": type, ...download } });
    }
    // Always a download, never shown or run in the browser, whatever was stored.
    const type = o.httpMetadata?.contentType === "audio/wav" ? "audio/wav" : o.httpMetadata?.contentType === "application/json" ? "application/json" : "application/octet-stream";
    return new Response(o.body, { headers: { "content-type": type, ...download } });
  }
  return fail(404, "not found");
}

/** Copies the old bucket here, up to `limit` objects after `after`: each to its key here
 * (newKeyOf), a plain recording sealed to Projord's key (PROJORD_LOCK_PUBLIC_KEY) and checked to
 * open to the same bytes, with when it was first kept as `kept_at` (purge.js counts from it, not
 * from the copy). Anything already here is left as it is. Returns counts and where to carry on. */
export async function moveOld(env, url) {
  // From the old bucket, or (from=interim) from panoram/ in this bucket.
  const interim = url.searchParams.get("from") === "interim";
  const from = interim ? env.BUCKET : env.OLD_BUCKET;
  const keyOf = interim ? interimKeyOf : newKeyOf;
  if (!from) return { error: "no old bucket" };
  const to = publicKey(env, "PROJORD_LOCK_PUBLIC_KEY");
  if (!to) return { error: "PROJORD_LOCK_PUBLIC_KEY isn't set" };
  const limit = Math.min(Math.max(Number(url.searchParams.get("limit")) || 25, 1), 200);
  const page = await from.list({ prefix: interim ? "panoram/" : undefined, startAfter: url.searchParams.get("after") || undefined, limit, include: ["customMetadata"] });
  const out = { read: 0, copied: 0, sealed: 0, already: 0, skipped: 0 };
  for (const o of page.objects) {
    out.read++;
    const key = keyOf(o.key);
    if (!key) {
      out.skipped++;
      continue;
    }
    if (await env.BUCKET.head(key)) {
      out.already++;
      continue;
    }
    const got = await from.get(o.key);
    if (!got) continue;
    let body = new Uint8Array(await got.arrayBuffer());
    // When it was first kept: a copy keeps its original's time.
    const customMetadata = { ...(got.customMetadata || {}), kept_at: String(Number(got.customMetadata?.kept_at) || new Date(o.uploaded).getTime()) };
    let httpMetadata = got.httpMetadata;
    if (o.key.endsWith(".wav") && !isSealed(body)) {
      const plain = body;
      body = await sealBytes(to, plain);
      // Opened again before it's kept: the sealed copy must give back exactly the same bytes.
      if ((await sha256(await openBytes(env, body))) !== (await sha256(plain))) throw new Error(`sealing ${o.key} didn't round-trip`);
      customMetadata.key_id = to.id;
      httpMetadata = { contentType: "application/octet-stream" };
      out.sealed++;
    }
    await env.BUCKET.put(key, body, { httpMetadata, customMetadata });
    out.copied++;
  }
  if (page.truncated) out.next = page.objects[page.objects.length - 1]?.key;
  return out;
}

/** The daily six-year purge, reported for legal_checks(). */
async function daily(env) {
  try {
    const r = await purge(env.BUCKET);
    console.log("purge", JSON.stringify(r));
    await report(env, "agreements", r.done, `${r.deleted} records of ${r.copies} copies deleted${r.done ? ", full pass" : ", pass continues tomorrow"}`);
  } catch (e) {
    console.error("purge failed", e);
    await report(env, "agreements", false, `purge failed: ${e.message}`).catch(() => {});
  }
  // The nightly locked copies of other products' consent records (consent.js), on their own.
  try {
    console.log("consent copies", JSON.stringify(await copyConsents(env)), "deleted", await purgeConsents(env.BUCKET));
  } catch (e) {
    console.error("consent copies failed", e);
  }
}

export default {
  async scheduled(event, env, ctx) {
    ctx.waitUntil(daily(env));
  },

  async fetch(request, env) {
    const url = new URL(request.url);
    try {
      if (url.pathname === "/v1/agreement" && request.method === "POST") return await agree(request, env);
      if (url.pathname === "/v1/lesson" && request.method === "POST") return await lesson(request, env);
      if (url.pathname.startsWith("/v1/admin/")) {
        if (!(await isAdmin(request, env))) return fail(401, "unauthorized");
        return await adminRoute(request, env, url);
      }
      return fail(404, "not found");
    } catch (e) {
      return fail(500, "server error");
    }
  },
};
