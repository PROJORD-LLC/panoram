// Panoram agreement service: proof that someone agreed to Panoram's terms by voice (plan part M).
//
//   POST /v1/agreement     a record from Panoram (agreement.rs) -> { receipt } signed by Projord
//
// Before signing, it checks the record: the audio's fingerprint matches, the clip is a plausible
// length, the notice is one Panoram really shows (its fingerprint is in NOTICES), the terms version
// is the current one, and its own transcription of the clip (a different model from Panoram's)
// also hears a clear agreement. It never compares voices: no voiceprints are made.
//
// Two kinds of record: Panoram's terms (no "kind"), and joining the Training Program
// ("kind": "training"). From notice version 3 the question says you must be 18 or older and the
// answer is just "I agree" (Panoram doesn't ask where the computer is set to the EU, EEA, UK or
// Switzerland). Notice versions 1 and 2 asked for three answers in one clip: 18 or older, living
// outside those places, and agreeing to the Training Program Terms; older copies still send those.
// Each kind's receipt is signed under its own label, so one can't pass for the other; the tester
// service checks the training receipt.
//
// What's kept, in the private R2 bucket panoram-agreements:
//   agreements/<install_id>/<record_id>.json   the record, with when and from where it arrived
//   agreements/<install_id>/<record_id>.wav    the answer's audio
//   versions/notice-<sha256>.txt               each notice's words, once
//   versions/terms-<version>.html              each terms page as served, once
//   versions/privacy-<version>.html            each privacy page as served, once
//   training/<install_id>/<record_id>.json|.wav|.receipt.json   joining the Training Program
//   versions/tester-terms-<version>.html       each Training Program Terms page as served, once
// A record that doesn't check out is not kept. "Delete my data" doesn't delete agreements: they're
// kept for the period in the Privacy Policy, to show the terms were agreed to. Once a day (the
// cron trigger) purge.js deletes every record of a copy whose newest is six years old.
//
// For Projord only, with the ADMIN_SECRET as bearer token:
//   GET /v1/admin/agreements?install_id=   every agreement from one copy of Panoram
//   GET /v1/admin/object?key=              read one stored object
//
// Secrets (npx wrangler secret put ...): RECEIPT_KEY (the Ed25519 private key, JWK), ADMIN_SECRET.
// Vars (wrangler.jsonc): TERMS_VERSION, NOTICES (allowed notice fingerprints, comma-separated),
// TRAINING_TERMS_VERSION, TRAINING_NOTICES.

import { purge, report } from "./purge.js";

const TERMS_URL = "https://www.projord.com/panoram/terms";
const PRIVACY_URL = "https://www.projord.com/panoram/privacy";
const TESTER_TERMS_URL = "https://www.projord.com/panoram/training-terms";
const TRAINING = "training";
const MAX_BODY = 3 * 1024 * 1024;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const HEX64 = /^[0-9a-f]{64}$/;
// Received more than this long after it was said (by the computer's clock): marked as sent late.
const LATE_MS = 10 * 60 * 1000;

const json = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const fail = (status, error) => json({ error }, status);
const enc = new TextEncoder();
const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
const sha256 = async (bytes) => hex(await crypto.subtle.digest("SHA-256", bytes));
const fromB64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
const toB64 = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf)));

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
const singleAnswer = (rec) => isTraining(rec) && rec.notice_version >= SINGLE_ANSWER_FROM;
export const clearFor = (rec, heard) =>
  !isTraining(rec) ? isClearAgreement(heard) : singleAnswer(rec) ? isClearJoiningAnswer(heard) : isClearJoining(heard);

// --- Checks ------------------------------------------------------------------------------------

/** Seconds of sound in a 16 kHz mono 16-bit WAV, or null if it isn't one. */
export function wavSeconds(bytes) {
  if (bytes.length < 44) return null;
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const tag = (o) => String.fromCharCode(bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]);
  if (tag(0) !== "RIFF" || tag(8) !== "WAVE" || tag(12) !== "fmt " || tag(36) !== "data") return null;
  if (v.getUint16(20, true) !== 1 || v.getUint16(22, true) !== 1) return null;
  if (v.getUint32(24, true) !== 16000 || v.getUint16(34, true) !== 16) return null;
  const len = v.getUint32(40, true);
  if (len > bytes.length - 44) return null;
  return len / 32000;
}

/** Why a record can't be accepted as sent, or null. Doesn't look at the audio's words. */
export async function problem(rec, env) {
  const s = (v, max) => typeof v === "string" && v.length > 0 && v.length <= max;
  const n = (v) => Number.isInteger(v) && v >= 0;
  if (!rec || typeof rec !== "object") return "not a record";
  if (rec.kind != null && rec.kind !== TRAINING) return "unknown kind";
  if (!UUID.test(rec.record_id || "") || !UUID.test(rec.install_id || "")) return "bad ids";
  if (rec.account_id != null && !s(rec.account_id, 64)) return "bad account";
  if (![rec.app_version, rec.os, rec.arch, rec.language].every((v) => s(v, 32))) return "bad details";
  if (!n(rec.terms_version) || !n(rec.notice_version) || !n(rec.said_at_ms)) return "bad numbers";
  if (!HEX64.test(rec.notice_sha256 || "") || !HEX64.test(rec.audio_sha256 || "")) return "bad fingerprints";
  if (!s(rec.notice_text, 4000) || !s(rec.transcript, 300) || !s(rec.audio_wav, MAX_BODY)) return "missing parts";
  if ((await sha256(enc.encode(rec.notice_text))) !== rec.notice_sha256) return "notice doesn't match its fingerprint";
  const allowed = String((isTraining(rec) ? env.TRAINING_NOTICES : env.NOTICES) || "").split(",").map((x) => x.trim());
  if (!allowed.includes(rec.notice_sha256)) return "not a notice Panoram shows";
  if (!clearFor(rec, rec.transcript)) return "the transcript isn't a clear agreement";
  return null;
}

// --- Keeping each version once -----------------------------------------------------------------

async function keepOnce(env, key, body) {
  if (await env.BUCKET.head(key)) return;
  await env.BUCKET.put(key, body);
}

/** The pages agreed to, as served now, kept once per version. Returns their fingerprints. */
async function keepPages(env, version, training) {
  const out = {};
  const pages = training ? [["tester-terms", TESTER_TERMS_URL]] : [["terms", TERMS_URL], ["privacy", PRIVACY_URL]];
  for (const [name, url] of pages) {
    const key = `versions/${name}-${version}.html`;
    let stored = await env.BUCKET.get(key);
    if (!stored) {
      const res = await fetch(url, { cf: { cacheTtl: 0 } });
      if (!res.ok) throw new Error(`couldn't read ${url}`);
      const text = await res.text();
      await env.BUCKET.put(key, text, { customMetadata: { fetched: new Date().toISOString() } });
      stored = { text: async () => text };
    }
    out[`${name.replace("-", "_")}_sha256`] = await sha256(enc.encode(await stored.text()));
  }
  return out;
}

// --- The receipt -------------------------------------------------------------------------------

export const signedText = (r) =>
  `${r.kind === TRAINING ? "panoram-training-v1" : "panoram-agreement-v1"}|${r.record_id}|${r.install_id}|${r.terms_version}|${r.notice_version}|${r.audio_sha256}|${r.confirmed_at_ms}`;

async function signReceipt(env, r) {
  const key = await crypto.subtle.importKey("jwk", JSON.parse(env.RECEIPT_KEY), { name: "Ed25519" }, false, ["sign"]);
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

async function agree(request, env) {
  const len = Number(request.headers.get("content-length") || 0);
  if (len > MAX_BODY) return fail(413, "too large");
  let rec;
  try {
    rec = JSON.parse(await request.text());
  } catch {
    return fail(400, "not JSON");
  }
  const why = await problem(rec, env);
  if (why) return fail(422, why);

  let audio;
  try {
    audio = fromB64(rec.audio_wav);
  } catch {
    return fail(422, "bad audio");
  }
  if ((await sha256(audio)) !== rec.audio_sha256) return fail(422, "audio doesn't match its fingerprint");
  const secs = wavSeconds(audio);
  // Three answers take a while to say; one "I agree" doesn't.
  const longAnswer = isTraining(rec) && !singleAnswer(rec);
  if (secs == null || secs < (longAnswer ? 1.5 : 0.3) || secs > (isTraining(rec) ? 40 : 25))
    return fail(422, "not a plausible answer");

  // Projord's own hearing of the clip, by a different model from Panoram's.
  let heard = "";
  try {
    const out = await env.AI.run("@cf/openai/whisper-large-v3-turbo", { audio: rec.audio_wav, language: "en" });
    heard = (out && out.text) || "";
  } catch (e) {
    return fail(503, "couldn't transcribe");
  }
  if (!clearFor(rec, heard)) return fail(422, "no clear agreement heard");

  const current = Number(isTraining(rec) ? env.TRAINING_TERMS_VERSION : env.TERMS_VERSION);
  if (rec.terms_version > current) return fail(422, "unknown terms version");

  const now = Date.now();
  const base = `${isTraining(rec) ? "training" : "agreements"}/${rec.install_id}/${rec.record_id}`;
  // Sent again after a lost answer: the same receipt, if there was one.
  if (await env.BUCKET.head(`${base}.json`)) {
    const r = await env.BUCKET.get(`${base}.receipt.json`);
    return r ? json({ receipt: await r.json(), place: placeOf(request) }) : fail(409, "outdated");
  }
  const pages = rec.terms_version === current ? await keepPages(env, current, isTraining(rec)) : {};
  await keepOnce(env, `versions/notice-${rec.notice_sha256}.txt`, rec.notice_text);
  const { audio_wav, notice_text, ...kept } = rec;
  const stored = {
    ...kept,
    ...pages,
    received_at_ms: now,
    sent_late: now - rec.said_at_ms > LATE_MS,
    clock_gap_ms: now - rec.said_at_ms,
    ip: request.headers.get("cf-connecting-ip") || "",
    country: (request.cf && request.cf.country) || "",
    user_agent: request.headers.get("user-agent") || "",
    projord_transcript: heard.trim(),
    audio_seconds: secs,
    status: rec.terms_version === current ? "confirmed" : "outdated",
  };
  await env.BUCKET.put(`${base}.wav`, audio, { httpMetadata: { contentType: "audio/wav" } });
  await env.BUCKET.put(`${base}.json`, JSON.stringify(stored, null, 2), { httpMetadata: { contentType: "application/json" } });

  // Kept as a true record of what was agreed, but not for the current terms: no receipt.
  if (rec.terms_version < current) return fail(409, "outdated");

  const receipt = {
    ...(isTraining(rec) ? { kind: TRAINING } : {}),
    record_id: rec.record_id,
    install_id: rec.install_id,
    terms_version: rec.terms_version,
    notice_version: rec.notice_version,
    audio_sha256: rec.audio_sha256,
    confirmed_at_ms: now,
  };
  receipt.signature = await signReceipt(env, receipt);
  await env.BUCKET.put(`${base}.receipt.json`, JSON.stringify(receipt));
  return json({ receipt, place: placeOf(request) });
}

/** Projord's own bearer token is right (compared in constant time). */
async function isAdmin(request, env) {
  if (!env.ADMIN_SECRET) return false;
  const got = enc.encode((request.headers.get("authorization") || "").replace(/^Bearer /, ""));
  const a = await crypto.subtle.digest("SHA-256", got);
  const b = await crypto.subtle.digest("SHA-256", enc.encode(env.ADMIN_SECRET));
  return crypto.subtle.timingSafeEqual(a, b);
}

async function adminRoute(request, env, url) {
  if (request.method !== "GET") return fail(405, "method");
  if (url.pathname === "/v1/admin/agreements") {
    const id = url.searchParams.get("install_id") || "";
    if (!UUID.test(id)) return fail(400, "bad install_id");
    const objects = [];
    for (const prefix of [`agreements/${id}/`, `training/${id}/`]) {
      const list = await env.BUCKET.list({ prefix });
      objects.push(...list.objects.map((o) => ({ key: o.key, size: o.size, uploaded: o.uploaded })));
    }
    return json({ objects });
  }
  if (url.pathname === "/v1/admin/object") {
    const key = url.searchParams.get("key") || "";
    if (!key || key.includes("..") || key.startsWith("/")) return fail(400, "bad key");
    const o = await env.BUCKET.get(key);
    if (!o) return fail(404, "not found");
    return new Response(o.body, { headers: { "content-type": o.httpMetadata?.contentType || "application/octet-stream" } });
  }
  return fail(404, "not found");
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
}

export default {
  async scheduled(event, env, ctx) {
    ctx.waitUntil(daily(env));
  },

  async fetch(request, env) {
    const url = new URL(request.url);
    try {
      if (url.pathname === "/v1/agreement" && request.method === "POST") return await agree(request, env);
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
