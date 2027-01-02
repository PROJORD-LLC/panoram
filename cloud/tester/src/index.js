import { purge, report, sealStored } from "./purge.js";
import { isSealed, openBytes, openStream, sealBytes, sealStream, trainerKey } from "../../shared/lock.js";
import { healthAnswer } from "../../shared/health.js";
import { testerCheck } from "../../shared/health-checks.js";

// Panoram Training Program service: members join, upload recordings as soon as each is finished,
// and can delete one recording or leave (which deletes every recording they sent). Also serves
// trained skills for Panoram to download, and gives the trainer (training/) its work.
//
//   POST   /v1/join                      join with Projord's receipt and a Projord access token -> { tester, token }
//   GET    /v1/me                        still allowed here? how much sent today
//   PUT    /v1/upload/<session>/<file>   one file of one recording (video.ivf, detail.ivf and keyframes.bin if any, frames.jsonl, then meta.json; video.h264 and detail.h264 from Panoram before 0.5.3)
//                                         or a conversation recording's meta.json alone
//                                         or a pause clips recording's pauses.pcm, then its meta.json
//   DELETE /v1/recording/<session>       delete one recording the member sent
//   DELETE /v1/me                        leave: delete the member and every recording they sent
//   POST   /v1/terms                     a member agrees to the current Training Terms
//   GET    /v1/skills/<program>          a trained skill, when there is one (HEAD to check for updates),
//                                         with Projord's offline signature in x-panoram-skill-signature
//
// Projord's accounts service only (accountRoute), with PROJORD_TESTER_DELETION_KEY as bearer token:
//   POST   /v1/account                   { action, request_id, agreements: [record_id, ...] }
//     action "pause":  the Projord account is set to be deleted (30 days): each member who joined or
//                      agreed with one of these Training Program agreements stays a member, but
//                      uploads are refused (423) and the trainer leaves their recordings out
//                      (the member record's "paused" metadata), until "resume" or "end";
//     action "resume": the account was kept: the pause by that request_id ends, nothing else changes;
//     action "end":    the account was deleted: each member leaves (as DELETE /v1/me).
//   -> 200 { done: true, members: <how many members it found> }; repeating a call is harmless.
//
// Joining needs the agreement service's signed receipt for joining (kind "training"), made in the
// last day. Each receipt joins one member once (receipts/<record_id>.json), and each copy of
// Panoram (the receipt's install_id) is one member at a time (installs/<install_id>.json, deleted
// when the member leaves). Joins are rate-limited per connecting IP (JOIN_LIMIT). Agreeing to new
// Training Terms needs a receipt too, from the same copy.
//
// Nothing a copy says about itself is trusted: Panoram is open source, so any request may come from
// a changed copy or a script. What ties a member to a person is their Projord account, checked with
// Projord's accounts service (account_token, a Projord access token, with account_proof when the
// token is bound to the computer's session key: verifiedAccount). Each account
// is one member (accounts/<hash>.json, the SHA-256 of the account id; deleted when the member
// leaves), so the daily upload limit (MAX_DAY) and the trainer's cap on one member's share of a
// round are per account. Copies released before this send no account token (the "legacy" path):
// they still join, at most LEGACY_JOINS_PER_DAY new members a day across all of them, and each
// join logs which path it took. The legacy path goes once a release that sends the token is
// confirmed working.
//
// Projord can ban a member (POST /v1/admin/ban, the trainer's write token; projord-ai's
// `python -m pano_train.ban`): the member leaves as if they'd asked (every recording deleted, and
// what earlier rounds kept of them, through the training loop's deletion call), and their account
// and copy can't join again (banned/accounts/<hash>.json, banned/installs/<install_id>.json).
//
// Panoram seals each file to Projord's public key before it's sent (src/lock.rs): it's opened here as
// it arrives (cloud/shared/lock.js, with the PROJORD_LOCK_KEY_<id> secret), checked, and sealed again
// to the trainer's public key (PROJORD_TRAINER_LOCK_PUBLIC_KEY, "<id>:<base64>") as it streams into
// storage, so R2 holds only files that the trainer's private key opens (a Modal secret, never this
// service's; projord-ai/training/pano_train/lock.py). Each sealed object has "sealed": <key id> in
// its metadata; the daily run seals files stored before this (purge.js sealStored). Until the var
// is set, files are stored opened, as before. Files that aren't sealed are refused.
//
// When a recording's meta.json arrives the recording is complete: its video and inputs must be
// here already; it's checked for quality by the numbers Panoram sent (junk is deleted at once) and
// put in the trainer's inbox (inbox/<member>/<session>.json). The trainer measures each recording
// again itself (projord-ai/training/pano_train/quality.py): these numbers are only a first sieve.
//
// Conversation recordings (Panoram's tester/said.rs, from Training Terms version 5, and accepted
// only from members who agreed to version 5): what a member said to Pano, as text, with what Panoram did with it, in a meta.json alone ("kind":
// "conversation", program "Panoram", its sentences in "said"; conversation()). No video or inputs
// come before it, it isn't junk while it has sentences, and Pano's replies are kept in it only when
// Projord's own model or a model on the member's computer wrote them (cleanSaid()).
//
// Pause clips recordings (Panoram's tester/turn_clips.rs, from Training Terms version 8, accepted
// only from members who agreed to version 8: PAUSES_FROM): short sound clips at the pauses in what a
// member said to Pano, each with whether they carried on or had finished, the words, the end-of-turn
// model's chance and the situation, plus the computer's pause counts (numbers only). pauses.pcm
// (16-bit samples at 16 kHz) comes first, then a meta.json ("kind": "pauses", program "Panoram",
// its clips in "pauses", the counts in "pause_counts"; pauses()). Kept and deleted like any
// recording. They train Projord's end-of-turn model and the starting pauses (projord-ai turn_end/).
//
// Who did each step (actors(): the person, or Panoram for which AI model) is stored with the
// meta.json object and in the inbox entry, so the trainer can leave out steps chosen by models
// whose terms forbid training on them without downloading anything. Recordings from before
// Panoram wrote it have no actor_version: the trainer leaves them out.
//
// Trainer only, with one of two bearer tokens (docs/keys.md):
//   PROJORD_TRAINER_READ_SECRET:
//   GET    /v1/admin/list?prefix=&cursor=   list objects
//   GET    /v1/admin/object?key=            read one
//   PROJORD_TRAINER_WRITE_SECRET:
//   PUT    /v1/admin/object?key=            write one (models/, skills/ and trainer/ only)
//   DELETE /v1/admin/object?key=            delete one (recordings/ and inbox/ only)
//   POST   /v1/admin/ban                 { member, reason }: bans a member (above)
// Neither can make Panoram run a skill: Panoram runs only a model.bin whose skills/<program>/
// model.sig carries a signature by Projord's offline skill key (projord-ai/training/sign_skill.mjs), which
// never leaves the owner's computer.
//
// Once a day (the cron trigger) the purge in purge.js deletes unfinished uploads, recordings past
// one year, and recordings of members who didn't agree to version 4 in time, seals files stored
// before sealing began, then reports to Panoram's database, with when the trainer last checked in
// (trainer/last-check.json).
//
// Projord AI's training loop (projord-ai/training/projord_ai/autoloop.py) runs only when called, never on a
// timer: after every TRIGGER_UPLOADS new usable recordings (ones with a request in them), and when
// recordings are deleted (a member leaves or deletes one, or the daily purge), so what earlier
// rounds kept of them is deleted too. It's called at PROJORD_AI_TRIGGER_URL with the secret
// PROJORD_AI_TRIGGER_SECRET; with either unset, nothing is called. A call that fails is tried
// again: an upload count at the next upload, a deletion at the next daily purge.
//
// Models (models/, skills/) are kept apart from recordings: deleting recordings never touches them.
// The bucket is private: nothing in it is reachable except through these routes, and members'
// recordings can only be written, never read back, through the member routes.

// EU, EEA, UK and Switzerland: their data rules would make the recordings worse, so testing isn't
// offered there. T1 is Tor and XX unknown: where the tester is can't be told.
const BLOCKED = new Set([
  "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU",
  "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "IS", "LI", "NO", "GB", "CH", "T1", "XX",
]);
// Videos are AV1 in IVF; H.264 from recordings made before Panoram 0.5.3.
const FILES = new Set(["video.ivf", "detail.ivf", "video.h264", "detail.h264", "keyframes.bin", "frames.jsonl", "pauses.pcm", "meta.json"]);
const SESSION = /^\d{8}-\d{6}-[a-z0-9-]{1,48}$/;
const MAX_FILE = 64 * 1024 * 1024;
// A conversation recording's meta.json, and its sentences (Panoram writes at most 200 of up to
// 1,000 characters, with replies of up to 4,000).
const MAX_CONVERSATION = 4 * 1024 * 1024;
const MAX_SAID = 500;
const MAX_SAID_TEXT = 2000;
const MAX_SAID_REPLY = 8000;
const MAX_DAY = 3 * 1024 * 1024 * 1024;
// Raise with Panoram's tester::TERMS_VERSION (and the agreement service's TRAINING_TERMS_VERSION).
// From version 4, recordings are kept while the member stays (up to one year since Dec 23, 2026; three
// before): a member who
// agreed to an earlier version keeps uploading nothing, and their recordings aren't trained on,
// until they agree (TERMS_RELEASED in wrangler.jsonc starts their 30 days).
export const TERMS_VERSION = 10;
// The oldest version still accepted, while copies of Panoram that show it are in use: such a copy
// can join, agree and send screen recordings under it. Members who agreed to at least this version
// keep the recordings they sent; recordings by members below it are deleted 30 days after
// TERMS_RELEASED (version 4's release) unless they agree (purge.js). Raise it to TERMS_VERSION once
// copies showing older terms should stop sending (they are then asked to update).
export const KEEP_FROM = 4;
// Conversation recordings (what members say to Pano, as text) come only from members who agreed
// to this version or later: earlier versions don't cover them.
export const CONVERSATIONS_FROM = 5;
// A sentence's signals (how loud against usual, computer sound, the voice print's result, another
// voice just before, time since Pano last spoke or acted) are kept only from members who agreed to
// this version or later; for anyone else cleanSaid() takes them out.
export const SIGNALS_FROM = 8;
// Pause clips recordings (sound at the pauses in what a member says to Pano) come only from members
// who agreed to this version or later.
export const PAUSES_FROM = 8;
// A pause clips recording: Panoram writes at most 100 clips of up to 11 s (16 kHz, 16-bit: 352 KB).
const MAX_PAUSES = 200;
const MAX_PAUSES_META = 4 * 1024 * 1024;
const PAUSE_HOWS = new Set(["resumed", "held", "give_way", "new_request", "next_own", "quiet"]);
const PAUSE_CELLS = new Set(["talk-short", "talk-long", "answer-short", "answer-long", "busy-short", "busy-long"]);
/** Whether a copy may join or agree under `terms` (a version it showed and the member agreed to).
 * Terms whose page isn't published yet need no check here: the agreement service gives a receipt
 * for them only to Projord's own copies (its TRAINING_EARLY_KEYS), and joining and agreeing need
 * that receipt, for that version. */
const acceptedTerms = (terms) => Number.isInteger(terms) && terms >= KEEP_FROM && terms <= TERMS_VERSION;
// The agreement service's public keys by key id (RECEIPT_KEYS in Panoram's agreement.rs; the
// service signs with RECEIPT_KEY_ID). Add a new key here before the service starts using it;
// remove one only if it leaked (docs/keys.md).
export const RECEIPT_KEYS = {
  r1: "NSsL6SPxyCwkUMBT1kejihaYdAoRSTgkTgHzXsYaiwE=",
  r2: "SZv64hnYKmv0LaeQj5VikTrlHcs1krHvIRClZb6366A=",
};
// A receipt joins (or renews) only this soon after Projord confirmed it.
export const RECEIPT_FRESH_MS = 24 * 3600 * 1000;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
// New members a day from copies that send no Projord account (released before accounts were
// checked here), across all of them. A number, not a measurement: the account is what bounds a
// person's share, and this path has none, so it only caps how fast a script could make members
// until the path is removed. Real joins are far below it (Projord's own copies, a few a week).
export const LEGACY_JOINS_PER_DAY = 10;
const ACCOUNTS_URL = "https://accounts.projord.com";
// A Projord-Proof header's characters: v1.<ts>.<nonce>.<key>.<signature>, all base64url or digits.
const PROOF_RE = /^v1\.[0-9]{1,16}\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+$/;

/** The Projord account a request's access token belongs to, as { id, key } (key: the SHA-256 of
 * the id, the only form stored here), or null when the token isn't one Projord's accounts service
 * accepts now (expired, signed out, the account deactivated, or bound to a computer's session key
 * with no valid proof by it). Asked of the accounts service itself (GET /api/me), never read from
 * the token alone.
 *
 * proof: the copy's Projord-Proof for GET /api/me with this token (account_proof), made by the
 * session key the token is bound to. It goes to the accounts service as the header, which checks
 * it as it checks every signed-in request there (projord-accounts worker/proof.js): a copied token
 * without the key that made it is refused. The check stays there, with the session's current key
 * and the used nonces; a token that isn't bound needs no proof. */
export async function verifiedAccount(env, token, proof = null) {
  if (typeof token !== "string" || token.length < 20 || token.length > 4096 || /\s/.test(token)) return null;
  if (proof != null && (typeof proof !== "string" || proof.length > 512 || !PROOF_RE.test(proof))) return null;
  try {
    const headers = { authorization: `Bearer ${token}`, ...(proof ? { "projord-proof": proof } : {}) };
    const req = new Request(`${env.ACCOUNTS_URL || ACCOUNTS_URL}/api/me`, { headers });
    const res = env.ACCOUNTS ? await env.ACCOUNTS.fetch(req) : await fetch(req);
    if (res.status !== 200) return null;
    const id = String((await res.json())?.id || "").toLowerCase();
    if (!UUID.test(id)) return null;
    return { id, key: await accountKey(id) };
  } catch {
    return null;
  }
}

/** The stored form of an account id. */
export async function accountKey(id) {
  const d = await crypto.subtle.digest("SHA-256", enc.encode(`projord-account:${id}`));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** The live member of an account (by its key), or null. */
async function memberOfAccount(env, key) {
  const o = await env.BUCKET.get(`accounts/${key}.json`);
  const id = o ? (await o.json().catch(() => ({}))).member : null;
  return id && UUID.test(String(id)) && (await env.BUCKET.head(`testers/${id}.json`)) ? id : null;
}

/** Whether this account (its key) or copy is banned. */
async function banned(env, key, install) {
  const [a, i] = await Promise.all([
    key ? env.BUCKET.head(`banned/accounts/${key}.json`) : null,
    UUID.test(String(install)) ? env.BUCKET.head(`banned/installs/${install}.json`) : null,
  ]);
  return !!(a || i);
}

/** Counts a new member from the legacy path today; false once today's LEGACY_JOINS_PER_DAY are
 * used. (R2 has no compare-and-set: two joins in one instant may both count as one.) */
async function legacyJoinAllowed(env) {
  const k = `joins/legacy-${today()}.json`;
  const o = await env.BUCKET.get(k);
  const n = o ? Number((await o.json().catch(() => ({}))).joins) || 0 : 0;
  if (n >= LEGACY_JOINS_PER_DAY) return false;
  await env.BUCKET.put(k, JSON.stringify({ joins: n + 1 }));
  return true;
}

/** The receipt keys to check against: Projord's, or, in Panoram's local test only
 * (scripts/local-test.ps1, which sets the RECEIPT_PUBLIC_KEY var), the local agreement service's
 * test key under whatever id it signs with. The live service never sets it. */
function receiptKeys(env, r) {
  return env.RECEIPT_PUBLIC_KEY ? { [String(r?.key_id)]: env.RECEIPT_PUBLIC_KEY } : RECEIPT_KEYS;
}

/** Whether `r` is the agreement service's receipt for joining under terms still accepted
 * (KEEP_FROM to TERMS_VERSION), signed by one of `keys`, and fresh. */
export async function joiningReceiptOk(r, now = Date.now(), keys = RECEIPT_KEYS) {
  if (!r || typeof r !== "object" || r.kind !== "training" || !acceptedTerms(r.terms_version)) return false;
  if (!UUID.test(String(r.record_id)) || !UUID.test(String(r.install_id))) return false;
  if (!Number.isInteger(r.confirmed_at_ms) || r.confirmed_at_ms > now + 5 * 60 * 1000 || now - r.confirmed_at_ms > RECEIPT_FRESH_MS) return false;
  const pub = Object.hasOwn(keys, String(r.key_id)) ? keys[r.key_id] : null;
  if (!pub) return false;
  const text = `panoram-training-v2|${r.key_id}|${r.record_id}|${r.install_id}|${r.terms_version}|${r.notice_version}|${r.audio_sha256}|${r.confirmed_at_ms}`;
  try {
    const raw = Uint8Array.from(atob(pub), (c) => c.charCodeAt(0));
    const sig = Uint8Array.from(atob(String(r.signature || "")), (c) => c.charCodeAt(0));
    const key = await crypto.subtle.importKey("raw", raw, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, key, sig, enc.encode(text));
  } catch {
    return false;
  }
}

/** Marks a receipt used by `member`; false if it was used already. (R2 has no compare-and-set:
 * two joins with one receipt in the same instant could both pass; the join rate limit and the
 * one-member-per-copy check below keep that to a copy's own retry.) The member is kept in the mark,
 * so Projord's accounts service can find the member by the agreement's record id (accountRoute). */
async function useReceipt(env, r, member) {
  const key = `receipts/${r.record_id}.json`;
  if (await env.BUCKET.head(key)) return false;
  await env.BUCKET.put(key, JSON.stringify({ at: new Date().toISOString(), member }));
  return true;
}

/** Whether `limiter` lets `key` through now; a missing binding refuses. */
async function allowed(limiter, key) {
  if (!limiter) return false;
  try {
    return (await limiter.limit({ key })).success === true;
  } catch {
    return false;
  }
}

const json = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const fail = (status, error) => json({ error }, status);

const enc = new TextEncoder();
const b64url = (buf) =>
  btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const unb64url = (s) => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));

async function key(env) {
  return crypto.subtle.importKey("raw", enc.encode(env.PROJORD_TESTER_TOKEN_SECRET), { name: "HMAC", hash: "SHA-256" }, false, [
    "sign",
    "verify",
  ]);
}

async function sign(env, id) {
  return `${id}.${b64url(await crypto.subtle.sign("HMAC", await key(env), enc.encode(id)))}`;
}

/** The member from a valid token ({ id, terms }), else null. */
async function tester(request, env) {
  const m = /^Bearer ([0-9a-f-]{36})\.([A-Za-z0-9_-]+)$/.exec(request.headers.get("authorization") || "");
  if (!m) return null;
  let sig;
  try {
    sig = unb64url(m[2]);
  } catch {
    return null;
  }
  const ok = await crypto.subtle.verify("HMAC", await key(env), sig, enc.encode(m[1]));
  if (!ok) return null;
  // Someone who left has no record any more: their old token is dead too.
  const rec = await env.BUCKET.head(`testers/${m[1]}.json`);
  return rec ? { id: m[1], terms: Number(rec.customMetadata?.terms) || 0, paused: rec.customMetadata?.paused === "1" } : null;
}

/** Writes a member's record, with the terms version they agreed to in its metadata, and "paused"
 * while their Projord account waits to be deleted (so the purge and the trainer can list them
 * without reading every record). */
const putMember = (env, id, record) =>
  env.BUCKET.put(`testers/${id}.json`, JSON.stringify(record), {
    httpMetadata: { contentType: "application/json" },
    customMetadata: { terms: String(record.terms), ...(record.paused ? { paused: "1" } : {}) },
  });

const country = (request) => (request.cf && request.cf.country) || "XX";
const today = () => new Date().toISOString().slice(0, 10);

async function sentToday(env, id) {
  const o = await env.BUCKET.get(`usage/${id}/${today()}.json`);
  return o ? (await o.json()).bytes || 0 : 0;
}

async function deletePrefix(env, prefix) {
  let cursor;
  do {
    const list = await env.BUCKET.list({ prefix, cursor });
    const keys = list.objects.map((o) => o.key);
    if (keys.length) await env.BUCKET.delete(keys);
    cursor = list.truncated ? list.cursor : undefined;
  } while (cursor);
}

/** A member leaves: their record, every recording they sent, their inbox entries, usage and
 * used-receipt marks are deleted, and their copy of Panoram may join again later. */
async function leave(env, id) {
  const o = await env.BUCKET.get(`testers/${id}.json`);
  const rec = o ? await o.json() : {};
  const install = rec.agreement?.install_id;
  // Nothing about the member stays: the used-receipt marks go too (a receipt is good for a
  // day only, so it can't be reused to make more members).
  const used = (rec.receipts || []).filter((x) => UUID.test(String(x))).map((x) => `receipts/${x}.json`);
  if (used.length) await env.BUCKET.delete(used);
  await deletePrefix(env, `recordings/${id}/`);
  await deletePrefix(env, `inbox/${id}/`);
  await deletePrefix(env, `usage/${id}/`);
  await env.BUCKET.delete(`testers/${id}.json`);
  // The copy can join again later, with a new agreement (a used receipt stays used).
  if (install && UUID.test(install)) await env.BUCKET.delete(`installs/${install}.json`);
  // So can the account.
  if (/^[0-9a-f]{64}$/.test(String(rec.account || ""))) await env.BUCKET.delete(`accounts/${rec.account}.json`);
}

/** Projord bans a member (POST /v1/admin/ban): their account and copy can't join again, then they
 * leave, which deletes everything they sent and calls the training loop so what earlier rounds kept
 * of it goes too. */
export async function banRoute(request, env, later) {
  let body;
  try {
    body = await request.json();
  } catch {
    return fail(400, "bad request");
  }
  const id = String(body?.member || "").toLowerCase();
  const reason = String(body?.reason || "").slice(0, 500);
  if (!UUID.test(id) || !reason.trim()) return fail(400, "send { member, reason }");
  const o = await env.BUCKET.get(`testers/${id}.json`);
  if (!o) return fail(404, "no such member");
  const rec = await o.json();
  const mark = JSON.stringify({ at: new Date().toISOString(), reason });
  const install = rec.agreement?.install_id;
  if (/^[0-9a-f]{64}$/.test(String(rec.account || ""))) await env.BUCKET.put(`banned/accounts/${rec.account}.json`, mark);
  if (UUID.test(String(install))) await env.BUCKET.put(`banned/installs/${install}.json`, mark);
  await leave(env, id);
  await later(deletedForTrainer(env));
  console.log(JSON.stringify({ route: "ban", account: !!rec.account }));
  return json({ banned: true, account: !!rec.account });
}

/** The member who joined or agreed with the Training Program agreement `recordId`, or null (it
 * was never used here, or the member left). Marks made before they named the member are found by
 * reading the member records once, and then name it. */
export async function memberOfAgreement(env, recordId) {
  const mark = await env.BUCKET.get(`receipts/${recordId}.json`);
  if (!mark) return null;
  const used = await mark.json().catch(() => ({}));
  if (used.member && UUID.test(String(used.member))) {
    return (await env.BUCKET.head(`testers/${used.member}.json`)) ? used.member : null;
  }
  let cursor;
  do {
    const page = await env.BUCKET.list({ prefix: "testers/", cursor });
    for (const o of page.objects) {
      const id = o.key.slice("testers/".length, -".json".length);
      const rec = await env.BUCKET.get(o.key);
      if (rec && ((await rec.json()).receipts || []).includes(recordId)) {
        await env.BUCKET.put(`receipts/${recordId}.json`, JSON.stringify({ ...used, member: id }));
        return id;
      }
    }
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
  return null;
}

/** Projord's accounts service pauses, resumes or ends the members linked to a Projord account
 * (POST /v1/account, described at the top). */
export async function accountRoute(request, env, later) {
  let body;
  try {
    body = await request.json();
  } catch {
    return fail(400, "bad request");
  }
  const action = body?.action;
  const requestId = String(body?.request_id || "");
  const agreements = Array.isArray(body?.agreements) ? body.agreements.map((x) => String(x).toLowerCase()) : null;
  if (!["pause", "resume", "end"].includes(action) || !UUID.test(requestId) || !agreements || agreements.length > 50 || !agreements.every((x) => UUID.test(x)))
    return fail(400, "bad request");
  const found = new Set();
  for (const a of agreements) {
    const id = await memberOfAgreement(env, a);
    if (id) found.add(id);
  }
  for (const id of found) {
    if (action === "end") {
      await leave(env, id);
      continue;
    }
    const o = await env.BUCKET.get(`testers/${id}.json`);
    if (!o) continue;
    const record = await o.json();
    if (action === "pause") {
      record.paused = { at: new Date().toISOString(), request_id: requestId };
    } else {
      // Only the pause this request made: a later deletion's pause stays.
      if (!record.paused || (record.paused.request_id && record.paused.request_id !== requestId)) continue;
      delete record.paused;
    }
    await putMember(env, id, record);
  }
  // What Projord AI's earlier rounds kept of their recordings goes too.
  if (action === "end" && found.size) await later(deletedForTrainer(env));
  return json({ done: true, members: found.size });
}

/** A folder- and URL-safe name, the same as Panoram's. */
const slug = (s) =>
  String(s || "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/, "") || "app";

/**
 * Why a finished recording can't teach anything, or null if it's worth keeping. Uses the numbers
 * Panoram measured while recording (meta.quality); older recordings without them are kept.
 */
function junk(meta) {
  if (meta.kind === "conversation") return Array.isArray(meta.said) && meta.said.length ? null : "nothing was said";
  if (meta.kind === "pauses") return Array.isArray(meta.pauses) && meta.pauses.length ? null : "no pauses";
  const q = meta.quality || {};
  const n = (v) => (typeof v === "number" && Number.isFinite(v) ? v : null);
  if ((n(meta.seconds_recorded) ?? 0) < 20) return "shorter than 20 seconds";
  if ((n(meta.fps_kept) ?? 20) < 4) return "fewer than 4 frames a second";
  if ((n(q.input_share) ?? 1) < 0.03) return "almost no keys or mouse";
  if ((n(q.changing_share) ?? 1) < 0.03) return "the picture hardly changes";
  return null;
}

/** Whether Pano's reply by `actor` may be kept: Projord's own models and models on the member's
 * computer, never one naming Anthropic's, OpenAI's or Google's (Panoram's actor::restricted and
 * said::reply_kept; projord-ai checks again). */
export function replyKept(actor) {
  const a = String(actor || "");
  if (a === "pano:rule") return true;
  const m = /^pano:(projord|local):(.+)$/.exec(a);
  if (!m) return false;
  return !/^(claude|gpt-|gemini|anthropic|openai|google)/i.test(m[2]);
}

/** Why a conversation recording's meta.json can't be stored, or null. */
export function conversation(meta, size) {
  if (size > MAX_CONVERSATION) return "too large";
  if (meta.program !== "Panoram") return "not Panoram's";
  const said = meta.said;
  if (!Array.isArray(said) || said.length > MAX_SAID) return "no list of sentences, or too many";
  for (const s of said) {
    if (!s || typeof s !== "object" || Array.isArray(s)) return "a sentence isn't an object";
    if (s.text != null && (typeof s.text !== "string" || s.text.length > MAX_SAID_TEXT)) return "a sentence's words are too long";
    if (s.text == null && typeof s.hidden !== "string") return "a sentence without words doesn't say why";
    if (s.heard != null && (typeof s.heard !== "string" || s.heard.length > MAX_SAID_TEXT)) return "a sentence as heard is too long";
    if (s.reply != null && (typeof s.reply !== "string" || s.reply.length > MAX_SAID_REPLY)) return "a reply is too long";
    if (typeof s.decided_by !== "string" || !/^[a-z0-9:._\/-]{1,120}$/i.test(s.decided_by)) return "a sentence doesn't say who decided";
    if (s.signals != null && !signalsOk(s.signals)) return "a sentence's signals aren't as Panoram writes them";
  }
  return null;
}

/** Why a pause clips recording's meta.json can't be stored, or null. `pcm`: its pauses.pcm's size
 * in bytes, opened. */
export function pauses(meta, size, pcm) {
  if (size > MAX_PAUSES_META) return "too large";
  if (meta.program !== "Panoram") return "not Panoram's";
  if (meta.pauses_version !== 1 || meta.rate !== 16000) return "not a version this service reads";
  const list = meta.pauses;
  if (!Array.isArray(list) || list.length > MAX_PAUSES) return "no list of pauses, or too many";
  const samples = Math.floor((pcm || 0) / 2);
  const whole = (v) => Number.isInteger(v) && v >= 0;
  for (const p of list) {
    if (!p || typeof p !== "object" || Array.isArray(p)) return "a pause isn't an object";
    if (!whole(p.at) || !whole(p.n) || p.n === 0 || p.at + p.n > samples) return "a pause's sound isn't in pauses.pcm";
    if (!whole(p.pause_at) || p.pause_at > p.n) return "a pause doesn't say where its silence starts";
    if (!whole(p.silence_ms) || !whole(p.kept_silence_ms)) return "a pause doesn't say how long it was";
    if (typeof p.carried_on !== "boolean" || !PAUSE_HOWS.has(p.how)) return "a pause doesn't say what came after it";
    if (!PAUSE_CELLS.has(p.cell)) return "a pause's situation isn't one Panoram writes";
    if (p.chance != null && !(typeof p.chance === "number" && p.chance >= 0 && p.chance <= 1)) return "a pause's chance isn't a chance";
    if (typeof p.words !== "string" || p.words.length > MAX_SAID_TEXT) return "a pause's words are missing or too long";
  }
  const c = meta.pause_counts;
  if (c != null && (typeof c !== "object" || Array.isArray(c) || !Array.isArray(c.cells))) return "the pause counts aren't Panoram's";
  return null;
}

/** Whether a sentence's signals are Panoram's (tester/said.rs `Signals`): only these fields, each
 * one of its few values. */
export function signalsOk(g) {
  if (!g || typeof g !== "object" || Array.isArray(g)) return false;
  const allowed = {
    voice: (v) => typeof v === "boolean",
    other_recent: (v) => typeof v === "boolean",
    computer_sound: (v) => typeof v === "boolean",
    since_pano: (v) => ["5", "30", "300", "long"].includes(v),
    loudness: (v) => ["low", "mid", "high"].includes(v),
  };
  return Object.entries(g).every(([k, v]) => allowed[k] && allowed[k](v));
}

/** A conversation's sentences with every reply a model that may not teach wrote taken out, no
 * words where the member's words weren't to be kept, and no signals unless the member agreed to
 * Training Terms that list them (`terms`, the version they agreed to). */
export function cleanSaid(meta, terms = 0) {
  const said = (meta.said || []).map((s) => {
    const out = { ...s };
    if (!(terms >= SIGNALS_FROM)) delete out.signals;
    if (out.reply != null && !replyKept(out.reply_by)) delete out.reply;
    if (out.hidden != null) {
      delete out.signals;
      delete out.text;
      delete out.heard;
      delete out.reply;
      if (out.decision && typeof out.decision === "object") {
        out.decision = { ...out.decision };
        delete out.decision.request;
      }
    }
    return out;
  });
  return { ...meta, said };
}

/**
 * The actor fields of a finished recording's meta.json, as object metadata (strings): the version
 * of the actor fields (none: recorded before Panoram said who did each step), and how many frames
 * training leaves out by default, were corrections, or were made by each actor.
 */
export function actors(meta) {
  const v = Number(meta.actor_version);
  if (!Number.isInteger(v) || v < 1) return {};
  if (meta.kind === "conversation") {
    const said = Array.isArray(meta.said) ? meta.said : [];
    return { actor_version: String(v), kind: "conversation", said: String(said.length) };
  }
  if (meta.kind === "pauses") return {};
  const n = (x) => (typeof x === "number" && Number.isFinite(x) && x >= 0 ? Math.round(x) : 0);
  const frames = meta.actor_frames && typeof meta.actor_frames === "object" ? meta.actor_frames : {};
  const by = Object.entries(frames)
    .filter(([a]) => /^[a-z0-9:._\/-]{1,120}$/i.test(a))
    .slice(0, 20)
    .map(([a, c]) => `${a}=${n(c)}`)
    .join(";");
  return {
    actor_version: String(v),
    restricted_frames: String(n(meta.restricted_frames)),
    correction_frames: String(n(meta.correction_frames)),
    tasks: String(Array.isArray(meta.tasks) ? meta.tasks.length : 0),
    actor_frames: by.slice(0, 1000),
  };
}

/** Whether the request's bearer token is `secret` (compared in constant time). */
async function bearerIs(request, secret) {
  if (!secret || secret.length < 32) return false;
  const got = enc.encode((request.headers.get("authorization") || "").replace(/^Bearer /, ""));
  const a = await crypto.subtle.digest("SHA-256", got);
  const b = await crypto.subtle.digest("SHA-256", enc.encode(secret));
  return crypto.subtle.timingSafeEqual(a, b);
}

/** Which trainer token the request carries: "read", "write" or null. Reading takes the read
 * token; writing and deleting take the write token. */
export async function trainerAccess(request, env) {
  const write = request.method === "PUT" || request.method === "DELETE";
  if (write) return (await bearerIs(request, env.PROJORD_TRAINER_WRITE_SECRET)) ? "write" : null;
  if (request.method === "GET") return (await bearerIs(request, env.PROJORD_TRAINER_READ_SECRET)) ? "read" : null;
  return null;
}

export async function adminRoute(request, env, url, op) {
  const key = url.searchParams.get("key") || "";
  if (key.includes("..") || key.startsWith("/") || /[\\\0-\x1f]/.test(key)) return fail(400, "bad key");
  if (op === "list" && request.method === "GET") {
    const meta = url.searchParams.get("meta") === "1";
    const list = await env.BUCKET.list({
      prefix: url.searchParams.get("prefix") || "",
      cursor: url.searchParams.get("cursor") || undefined,
      limit: 1000,
      ...(meta ? { include: ["customMetadata"] } : {}),
    });
    return json({
      objects: list.objects.map((o) => ({
        key: o.key,
        size: o.size,
        uploaded: o.uploaded,
        ...(meta ? { meta: o.customMetadata || {} } : {}),
      })),
      cursor: list.truncated ? list.cursor : null,
    });
  }
  if (op !== "object" || !key) return fail(404, "not found");
  if (request.method === "GET") {
    const o = await env.BUCKET.get(key);
    return o ? new Response(o.body, { headers: { "content-length": String(o.size) } }) : fail(404, "no such object");
  }
  if (request.method === "PUT") {
    if (!/^(models|skills|trainer)\//.test(key)) return fail(403, "the trainer only writes models, skills and its own state");
    // The skill signature is checked by Panoram against Projord's offline key: anyone with the
    // write token can store one, but only the offline key can make one Panoram accepts.
    await env.BUCKET.put(key, request.body);
    return json({ stored: true });
  }
  if (request.method === "DELETE") {
    if (!/^(recordings|inbox)\//.test(key)) return fail(403, "the trainer only deletes recordings");
    await env.BUCKET.delete(key);
    return json({ deleted: true });
  }
  return fail(404, "not found");
}

// Usable recordings between two calls to Projord AI's loop (autoloop.TRIGGER_UPLOADS).
export const TRIGGER_UPLOADS = 20;
const PENDING = "trainer/projord-ai-pending.json";

/** Calls Projord AI's loop (its `trigger` on Modal). Returns whether it answered OK. */
export async function notifyTrainer(env, reason) {
  if (!env.PROJORD_AI_TRIGGER_URL || !env.PROJORD_AI_TRIGGER_SECRET) return false;
  try {
    const r = await fetch(env.PROJORD_AI_TRIGGER_URL, {
      method: "POST",
      headers: { authorization: `Bearer ${env.PROJORD_AI_TRIGGER_SECRET}`, "content-type": "application/json" },
      body: JSON.stringify({ reason }),
    });
    return r.ok;
  } catch {
    return false;
  }
}

async function pending(env) {
  const o = await env.BUCKET.get(PENDING);
  return (o && (await o.json())) || {};
}

/** Counts a finished recording with a request in it; every TRIGGER_UPLOADS, calls the loop. */
export async function countForTrainer(env, meta) {
  const asked = (meta.tasks || []).some((t) => String(t?.request || "").trim());
  // A conversation counts when something in it was for Pano.
  const said = (meta.said || []).some((s) => s && s.answer && s.answer !== "ignored");
  if (!asked && !said) return false;
  const p = await pending(env);
  const n = (p.uploads || 0) + 1;
  if (n >= TRIGGER_UPLOADS && (await notifyTrainer(env, "uploads"))) {
    await env.BUCKET.put(PENDING, JSON.stringify({ ...p, uploads: 0, called: new Date().toISOString() }));
    return true;
  }
  await env.BUCKET.put(PENDING, JSON.stringify({ ...p, uploads: n }));
  return false;
}

/** Recordings were deleted: calls the loop, or keeps the call for the next daily purge. */
export async function deletedForTrainer(env) {
  if (!env.PROJORD_AI_TRIGGER_URL || !env.PROJORD_AI_TRIGGER_SECRET) return false;
  const ok = await notifyTrainer(env, "deleted");
  const p = await pending(env);
  if (ok === !p.deleted) return ok; // nothing to change
  const { deleted, ...rest } = p;
  await env.BUCKET.put(PENDING, JSON.stringify(ok ? rest : { ...rest, deleted: true }));
  return ok;
}

/** The daily purge (purge.js), then reports: the purge, and when the trainer last checked in. */
async function daily(env) {
  const released = env.TERMS_RELEASED ? Date.parse(env.TERMS_RELEASED) : null;
  try {
    const counts = await purge(env.BUCKET, { termsVersion: KEEP_FROM, released: Number.isNaN(released) ? null : released });
    // Files stored before sealing began: sealed to the trainer, a few GB a day.
    const to = trainerKey(env);
    const sealing = to ? await sealStored(env.BUCKET, to) : { unsealed: "no trainer key" };
    console.log("purge", JSON.stringify(counts), "seal", JSON.stringify(sealing));
    await report(env, "training", true, JSON.stringify({ ...counts, seal: sealing }));
    // Recordings the trainer may have used were deleted, or an earlier deletion's call failed.
    if (counts.one_year || counts.not_a_member || counts.not_agreed || (await pending(env)).deleted) await deletedForTrainer(env);
  } catch (e) {
    console.error("purge failed", e);
    await report(env, "training", false, `purge failed: ${e.message}`).catch(() => {});
  }
  const beat = await env.BUCKET.head("trainer/last-check.json");
  await report(env, "trainer", !!beat, beat ? "last check-in" : "never checked in", 0, beat ? beat.uploaded : new Date(0)).catch((e) =>
    console.error("trainer report failed", e),
  );
}

export default {
  async scheduled(event, env, ctx) {
    ctx.waitUntil(daily(env));
  },

  async fetch(request, env, ctx) {
    // Work after the answer (calling the training loop) where the runtime allows it.
    const later = (p) => (ctx?.waitUntil ? ctx.waitUntil(p) : p);
    const url = new URL(request.url);
    // Whether it's working; why only for Gate (PROJORD_HEALTH_SECRET).
    if (url.pathname === "/health" && request.method === "GET") return healthAnswer(request, env, testerCheck(env));
    const parts = url.pathname.split("/").filter(Boolean);
    if (parts[0] !== "v1") return fail(404, "not found");
    const where = country(request);

    if (parts[1] === "account" && parts.length === 2 && request.method === "POST") {
      if (!(await bearerIs(request, env.PROJORD_TESTER_DELETION_KEY))) return fail(404, "not found");
      return accountRoute(request, env, later);
    }

    if (parts[1] === "admin" && parts[2] === "ban" && parts.length === 3 && request.method === "POST") {
      if (!(await bearerIs(request, env.PROJORD_TRAINER_WRITE_SECRET))) return fail(404, "not found");
      return banRoute(request, env, later);
    }

    if (parts[1] === "admin" && parts.length === 3) {
      if (!(await trainerAccess(request, env))) return fail(404, "not found");
      return adminRoute(request, env, url, parts[2]);
    }

    if (parts[1] === "join" && request.method === "POST" && parts.length === 2) {
      if (!(await allowed(env.JOIN_LIMIT, request.headers.get("cf-connecting-ip") || "unknown")))
        return fail(429, "Too many tries to join from here; try again in a minute.");
      let body;
      try {
        body = await request.json();
      } catch {
        return fail(400, "bad request");
      }
      if (!body || typeof body !== "object") return fail(400, "bad request");
      if (BLOCKED.has(where))
        return fail(451, "Testing isn't offered in the EU, UK or Switzerland, or when your location can't be told (Tor).");
      if (!acceptedTerms(body.terms)) return fail(409, "Please update Panoram to accept the current tester terms.");
      // Joined by voice: Projord's receipt (18 or older, agreeing to the Training Terms) is required.
      const r = body.agreement;
      if (!(await joiningReceiptOk(r, Date.now(), receiptKeys(env, r))) || r.terms_version !== body.terms)
        return fail(403, "Projord couldn't confirm your agreement to the Training Program Terms.");
      // The Projord account, checked with the accounts service; none from copies released before
      // it was sent (the legacy path).
      const sentAccount = body.account_token != null;
      const account = sentAccount ? await verifiedAccount(env, body.account_token, body.account_proof) : null;
      console.log(JSON.stringify({ route: "join", path: sentAccount ? "account" : "legacy", account_ok: !!account }));
      if (sentAccount && !account) return fail(403, "Projord couldn't confirm your Projord account. Sign in to Projord in Panoram and try again.");
      if (await banned(env, account?.key, r.install_id)) return fail(403, "This Projord account can't join the Training Program.");
      // One member per account, and per copy of Panoram at a time. The account's member, or the
      // member this copy already is (its token was lost on the computer: the receipt is bound to
      // this copy's own key, as when it joined) unless that member belongs to another account,
      // gets its token back.
      let was = account ? await memberOfAccount(env, account.key) : null;
      if (!was) {
        const bound = await env.BUCKET.get(`installs/${r.install_id}.json`);
        const candidate = bound ? (await bound.json()).member : null;
        const o = candidate ? await env.BUCKET.get(`testers/${candidate}.json`) : null;
        const owner = o ? (await o.json()).account : null;
        if (o && (!owner || owner === account?.key)) was = candidate;
      }
      const o = was ? await env.BUCKET.get(`testers/${was}.json`) : null;
      if (o) {
        if (!(await useReceipt(env, r, was))) return fail(409, "That agreement was already used to join.");
        const record = await o.json();
        record.receipts = [...(record.receipts || []), r.record_id].slice(-50);
        record.agreed = [...(record.agreed || []), { terms: body.terms, at: new Date().toISOString(), country: where }];
        record.terms = Math.max(Number(record.terms) || 0, body.terms);
        const before = record.agreement?.install_id;
        record.agreement = { record_id: r.record_id, install_id: r.install_id };
        if (account && !record.account) record.account = account.key;
        await putMember(env, was, record);
        if (account) await env.BUCKET.put(`accounts/${account.key}.json`, JSON.stringify({ member: was }));
        // The account moved to another copy: that copy is now its one.
        if (before && before !== r.install_id && UUID.test(String(before))) await env.BUCKET.delete(`installs/${before}.json`);
        await env.BUCKET.put(`installs/${r.install_id}.json`, JSON.stringify({ member: was }));
        return json({ tester: was, token: await sign(env, was), rejoined: true });
      }
      if (!account && !(await legacyJoinAllowed(env)))
        return fail(429, "Too many people are joining right now. Update Panoram, or try again tomorrow.");
      const id = crypto.randomUUID();
      if (!(await useReceipt(env, r, id))) return fail(409, "That agreement was already used to join.");
      const record = {
        joined: new Date().toISOString(),
        country: where,
        terms: body.terms,
        app_version: String(body.app_version || "").slice(0, 32),
        agreement: { record_id: r.record_id, install_id: r.install_id },
        receipts: [r.record_id],
        ...(account ? { account: account.key } : {}),
      };
      await putMember(env, id, record);
      if (account) await env.BUCKET.put(`accounts/${account.key}.json`, JSON.stringify({ member: id }));
      await env.BUCKET.put(`installs/${r.install_id}.json`, JSON.stringify({ member: id }));
      return json({ tester: id, token: await sign(env, id) });
    }

    if (parts[1] === "skills" && parts.length === 3 && (request.method === "GET" || request.method === "HEAD")) {
      if (!/^[a-z0-9-]{1,64}$/.test(parts[2])) return fail(404, "no skill");
      const k = `skills/${parts[2]}/model.bin`;
      const etag = request.headers.get("if-none-match");
      const o = request.method === "HEAD" ? await env.BUCKET.head(k) : await env.BUCKET.get(k);
      if (!o) return fail(404, "no skill");
      // Projord's offline signature over the model (projord-ai/training/sign_skill.mjs): Panoram checks it.
      const sig = await env.BUCKET.get(`skills/${parts[2]}/model.sig`);
      const signature = sig ? (await sig.text()).trim().slice(0, 200) : "";
      const headers = { etag: o.httpEtag, "content-length": String(o.size), "cache-control": "no-cache" };
      if (/^[a-z0-9]{1,16}:[A-Za-z0-9+/=]{80,100}$/.test(signature)) headers["x-panoram-skill-signature"] = signature;
      if (etag && etag === o.httpEtag) return new Response(null, { status: 304, headers });
      return new Response(request.method === "HEAD" ? null : o.body, { headers });
    }

    const member = await tester(request, env);
    if (!member) return fail(401, "Not a tester (or you left).");
    const id = member.id;

    if (parts[1] === "terms" && request.method === "POST" && parts.length === 2) {
      let body;
      try {
        body = await request.json();
      } catch {
        return fail(400, "bad request");
      }
      if (!acceptedTerms(body.terms)) return fail(409, "Please update Panoram to accept the current tester terms.");
      const r = body.agreement;
      if (!(await joiningReceiptOk(r, Date.now(), receiptKeys(env, r))) || r.terms_version !== body.terms)
        return fail(403, "Projord couldn't confirm your agreement to the Training Program Terms.");
      const o = await env.BUCKET.get(`testers/${id}.json`);
      const record = o ? await o.json() : {};
      // The same copy that joined.
      if (record.agreement && record.agreement.install_id !== r.install_id)
        return fail(403, "Projord couldn't confirm your agreement to the Training Program Terms.");
      // A member who joined without an account (the legacy path) is tied to it here, when the
      // account has no member yet; one tied already must agree from that account.
      const sentAccount = body.account_token != null;
      const account = sentAccount ? await verifiedAccount(env, body.account_token, body.account_proof) : null;
      console.log(JSON.stringify({ route: "terms", path: sentAccount ? "account" : "legacy", account_ok: !!account }));
      if (sentAccount && !account) return fail(403, "Projord couldn't confirm your Projord account. Sign in to Projord in Panoram and try again.");
      if (account && record.account && record.account !== account.key)
        return fail(403, "This membership belongs to another Projord account.");
      const tie = account && !record.account && !(await memberOfAccount(env, account.key));
      if (!(await useReceipt(env, r, id))) return fail(409, "That agreement was already used.");
      if (tie) {
        record.account = account.key;
        await env.BUCKET.put(`accounts/${account.key}.json`, JSON.stringify({ member: id }));
      }
      record.receipts = [...(record.receipts || []), r.record_id].slice(-50);
      const now = new Date().toISOString();
      record.agreed = [...(record.agreed || []), { terms: body.terms, at: now, country: where }];
      // An agreement to newer terms stands while the member stays, even if an older copy agrees again.
      record.terms = Math.max(Number(record.terms) || 0, body.terms);
      record.agreement = { record_id: r.record_id, install_id: r.install_id };
      await putMember(env, id, record);
      return json({ terms: record.terms });
    }

    if (parts[1] === "me" && parts.length === 2) {
      if (request.method === "GET")
        return json({ allowed_here: !BLOCKED.has(where), sent_today: await sentToday(env, id), max_day: MAX_DAY, paused: member.paused });
      if (request.method === "DELETE") {
        await leave(env, id);
        // What Projord AI's earlier rounds kept of their recordings goes too.
        await later(deletedForTrainer(env));
        return json({ deleted: true });
      }
    }

    if (parts[1] === "recording" && request.method === "DELETE" && parts.length === 3) {
      const session = parts[2];
      if (!SESSION.test(session)) return fail(400, "bad name");
      await deletePrefix(env, `recordings/${id}/${session}/`);
      await env.BUCKET.delete(`inbox/${id}/${session}.json`);
      await later(deletedForTrainer(env));
      return json({ deleted: true });
    }

    if (parts[1] === "upload" && request.method === "PUT" && parts.length === 4) {
      const [, , session, file] = parts;
      if (!SESSION.test(session) || !FILES.has(file)) return fail(400, "bad name");
      if (BLOCKED.has(where)) return fail(451, "Uploads aren't accepted from the EU, UK or Switzerland.");
      if (member.terms < KEEP_FROM) return fail(409, "The Training Terms changed: agree to the new ones to send recordings.");
      // The member's Projord account is set to be deleted: nothing is taken until it's kept. 423
      // isn't 401, 451 or a 2xx, so every Panoram keeps the recording and tries again later.
      if (member.paused) return json({ error: "Your Projord account is set to be deleted, so the Training Program is paused.", paused: true }, 423);
      // Sound at pauses only under terms that cover it: refused before anything is stored, and
      // answered as not kept so Panoram drops the recording and goes on with the rest.
      if (file === "pauses.pcm" && member.terms < PAUSES_FROM)
        return json({
          stored: false,
          kept: false,
          reason: `pause clips are kept only under version ${PAUSES_FROM} of the Training Terms or later, and you agreed to version ${member.terms}`,
        });
      const size = Number(request.headers.get("content-length"));
      if (!Number.isFinite(size) || size <= 0) return fail(411, "size needed");
      if (size > MAX_FILE) return fail(413, "file too large");
      const sent = await sentToday(env, id);
      if (sent + size > MAX_DAY) return fail(429, "Today's upload limit is reached; the rest goes tomorrow.");
      // The trainer's key, to seal what's stored (null while it isn't set: stored opened).
      let to;
      try {
        to = trainerKey(env);
      } catch (e) {
        console.error(e.message);
        return fail(503, "storage isn't set up; try again later");
      }
      let body = request.body;
      // A sealed file streams through being opened as it's stored.
      let opening = null;
      let meta = null;
      // A file's size as Panoram sent it, opened (before it's sealed again for storage).
      let openedSize = null;
      if (file === "meta.json") {
        let bytes = new Uint8Array(await request.arrayBuffer());
        if (!isSealed(bytes)) return fail(400, "meta.json isn't sealed");
        try {
          bytes = await openBytes(env, bytes);
        } catch (e) {
          return fail(400, `couldn't open meta.json: ${e.message}`);
        }
        const text = new TextDecoder().decode(bytes);
        try {
          meta = JSON.parse(text);
        } catch {
          return fail(400, "meta.json isn't JSON");
        }
        if (!meta || typeof meta !== "object" || Array.isArray(meta)) return fail(400, "meta.json isn't an object");
        body = text;
        if (meta.kind === "conversation") {
          // Only under terms that cover it. Answered as a recording not kept (as for junk), so
          // Panoram drops it and goes on sending the member's other recordings; nothing is stored
          // or counted.
          if (member.terms < CONVERSATIONS_FROM)
            return json({
              stored: false,
              kept: false,
              reason: `what you say to Pano is kept only under version ${CONVERSATIONS_FROM} of the Training Terms or later, and you agreed to version ${member.terms}`,
            });
          // What was said, alone: no video or inputs come with it.
          const why = conversation(meta, bytes.length);
          if (why) return fail(400, `conversation: ${why}`);
          meta = cleanSaid(meta, member.terms);
          body = JSON.stringify(meta);
        } else if (meta.kind === "pauses") {
          if (member.terms < PAUSES_FROM)
            return json({
              stored: false,
              kept: false,
              reason: `pause clips are kept only under version ${PAUSES_FROM} of the Training Terms or later, and you agreed to version ${member.terms}`,
            });
          // The sound comes before its description.
          const pcm = await env.BUCKET.head(`recordings/${id}/${session}/pauses.pcm`);
          if (!pcm) return fail(409, "send pauses.pcm before its meta.json");
          const opened = Number(pcm.customMetadata?.opened_size) || pcm.size;
          const why = pauses(meta, bytes.length, opened);
          if (why) {
            await deletePrefix(env, `recordings/${id}/${session}/`);
            return fail(400, `pauses: ${why}`);
          }
        } else {
          // The recording comes before its description: a meta.json alone is refused.
          const [av1, h264, frames] = await Promise.all([
            env.BUCKET.head(`recordings/${id}/${session}/video.ivf`),
            env.BUCKET.head(`recordings/${id}/${session}/video.h264`),
            env.BUCKET.head(`recordings/${id}/${session}/frames.jsonl`),
          ]);
          if (!(av1 || h264) || !frames) return fail(409, "send the recording before its meta.json");
        }
      } else {
        // The first bytes say whether it's sealed; the stream goes on from them either way.
        const reader = request.body.getReader();
        const first = await reader.read();
        const whole = new ReadableStream({
          start(c) {
            if (first.value) c.enqueue(first.value);
            if (first.done) c.close();
          },
          async pull(c) {
            const { value, done } = await reader.read();
            if (done) c.close();
            else c.enqueue(value);
          },
          cancel: (r) => reader.cancel(r),
        });
        if (!first.value || !isSealed(first.value)) {
          await whole.cancel().catch(() => {});
          return fail(400, `${file} isn't sealed`);
        }
        let length;
        let from;
        try {
          const opened = await openStream(env, whole, size);
          from = opened.body;
          length = opened.size;
          openedSize = opened.size;
        } catch (e) {
          return fail(400, `couldn't open ${file}: ${e.message}`);
        }
        // Sealed again to the trainer as it flows; R2 stores a stream only when its length is known.
        if (to) {
          const sealed = await sealStream(to, from, length);
          from = sealed.body;
          length = sealed.size;
        }
        const fixed = new FixedLengthStream(length);
        opening = from.pipeTo(fixed.writable);
        body = fixed.readable;
      }
      await env.BUCKET.put(`usage/${id}/${today()}.json`, JSON.stringify({ bytes: sent + size }));
      if (meta) {
        // The recording is complete: junk is deleted now, the rest goes to the trainer.
        const why = junk(meta);
        if (why) {
          await deletePrefix(env, `recordings/${id}/${session}/`);
          return json({ stored: true, kept: false, reason: why });
        }
      }
      try {
        // A sealed file that doesn't open fully (changed or cut short) errors its stream, so the
        // put fails and nothing is stored.
        if (meta && to) body = await sealBytes(to, body);
        await Promise.all([
          env.BUCKET.put(`recordings/${id}/${session}/${file}`, body, {
            customMetadata: {
              country: where,
              ...(meta ? actors(meta) : {}),
              ...(to ? { sealed: to.id } : {}),
              ...(openedSize != null ? { opened_size: String(openedSize) } : {}),
            },
          }),
          opening,
        ]);
      } catch (e) {
        return fail(400, `couldn't open ${file}: ${e.message}`);
      }
      if (meta) {
        const entry = {
          tester: id,
          session,
          program: slug(meta.program),
          seconds: Number(meta.seconds_recorded) || 0,
          arrived: new Date().toISOString(),
          ...actors(meta),
        };
        await env.BUCKET.put(`inbox/${id}/${session}.json`, JSON.stringify(entry));
        await later(countForTrainer(env, meta));
      }
      return json({ stored: true, kept: true });
    }

    return fail(404, "not found");
  },
};
