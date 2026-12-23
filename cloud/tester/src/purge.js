// The Training Program's daily purge (the Worker's cron trigger, wrangler.jsonc), and its report
// to Panoram's database for legal_checks() (supabase/migrations/20261221000000_panoram_retention.sql).
//
// It deletes, from the panoram-training bucket:
//   - uploads whose meta.json never arrived (the recording was never finished) after 7 days;
//   - recordings 1 year after they were made (the owner's decision of Dec 23, 2026; the Training
//     Terms' limit from version 5);
//   - recordings of someone who's no longer a member (left while an upload was still arriving);
//   - recordings made before the version 4 terms by a member who hasn't agreed to version 4, once
//     30 days have passed since version 4 was released (TERMS_RELEASED in wrangler.jsonc). Until
//     they agree, the trainer doesn't use them either (projord-ai/training/pano_train/loop.py).
// Each deletes the recording's inbox entry too.
//
// Then sealStored() seals, to the trainer's key, files stored before the service sealed what it
// stores (a few GB a day, so a large backlog takes several days). The original upload time goes
// with each in its metadata ("uploaded"), so sealing never makes a recording look newer.

import { envFirst } from "../../shared/env.js";
import { sealStream } from "../../shared/lock.js";

const DAY = 24 * 3600 * 1000;
export const UNFINISHED_MS = 7 * DAY;
export const KEEP_MS = 366 * DAY; // one year, a leap day included
export const AGREE_WITHIN_MS = 30 * DAY;

/** When a recording was made: its name starts with the computer's local time (20261220-143000),
 * trusted when it's within a year before the upload (a wrong clock can't make it look older);
 * otherwise when it was uploaded. */
export function recordedAt(session, firstUpload) {
  const m = /^(\d{4})(\d{2})(\d{2})-(\d{2})(\d{2})(\d{2})/.exec(session);
  if (m) {
    const t = Date.UTC(+m[1], +m[2] - 1, +m[3], +m[4], +m[5], +m[6]);
    if (t <= firstUpload + DAY && t >= firstUpload - 365 * DAY) return t;
  }
  return firstUpload;
}

/** Every object under a prefix, page by page. */
export async function* listAll(bucket, prefix, include) {
  let cursor;
  do {
    const page = await bucket.list({ prefix, cursor, limit: 1000, ...(include ? { include } : {}) });
    yield* page.objects;
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
}

/** Members and the Training Terms version each has agreed to (testers/<id>.json; the version is
 * in its metadata, and records from before version 4 have none). */
export async function members(bucket) {
  const out = new Map();
  for await (const o of listAll(bucket, "testers/", ["customMetadata"])) {
    const id = o.key.slice("testers/".length, -".json".length);
    out.set(id, Number(o.customMetadata?.terms) || 0);
  }
  return out;
}

/**
 * Finds and deletes what's past its time. `termsVersion` is the current version (4 or later),
 * `released` when version 4 was released (ms, or null while it isn't). Returns counts by reason.
 */
export async function purge(bucket, { now = Date.now(), termsVersion, released = null } = {}) {
  const who = await members(bucket);
  const sessions = new Map();
  for await (const o of listAll(bucket, "recordings/", ["customMetadata"])) {
    const [, member, session] = o.key.split("/");
    const key = `${member}/${session}`;
    const s = sessions.get(key) || { member, session, keys: [], first: Infinity, last: 0, complete: false };
    // Sealed after it arrived: the time it first arrived is in its metadata.
    const at = Date.parse(o.customMetadata?.uploaded || "");
    const up = Number.isNaN(at) ? new Date(o.uploaded).getTime() : at;
    s.keys.push(o.key);
    s.first = Math.min(s.first, up);
    s.last = Math.max(s.last, up);
    s.complete ||= o.key.endsWith("/meta.json");
    sessions.set(key, s);
  }
  const deadline = released == null ? null : released + AGREE_WITHIN_MS;
  const counts = { unfinished: 0, one_year: 0, not_a_member: 0, not_agreed: 0, kept: 0 };
  for (const s of sessions.values()) {
    const terms = who.get(s.member);
    let why = null;
    if (terms === undefined) why = "not_a_member";
    else if (now - recordedAt(s.session, s.first) > KEEP_MS) why = "one_year";
    else if (!s.complete && now - s.last > UNFINISHED_MS) why = "unfinished";
    else if (deadline != null && now >= deadline && terms < termsVersion && s.first < released) why = "not_agreed";
    if (!why) {
      counts.kept++;
      continue;
    }
    for (let i = 0; i < s.keys.length; i += 1000) await bucket.delete(s.keys.slice(i, i + 1000));
    await bucket.delete(`inbox/${s.member}/${s.session}.json`);
    counts[why]++;
  }
  return counts;
}

// How much sealStored() seals in one daily run.
export const SEAL_MAX_BYTES = 4 * 1024 * 1024 * 1024;
export const SEAL_MAX_FILES = 5000;

/**
 * Seals every stored recording file that isn't sealed yet (no "sealed" in its metadata) to `to`
 * ({ id, pub }, lock.js trainerKey), up to the limits; the rest wait for the next run. Returns
 * { sealed, bytes, left } (left: whether some weren't reached).
 */
export async function sealStored(bucket, to, { maxBytes = SEAL_MAX_BYTES, maxFiles = SEAL_MAX_FILES } = {}) {
  const out = { sealed: 0, bytes: 0, left: false };
  for await (const o of listAll(bucket, "recordings/", ["customMetadata"])) {
    if (o.customMetadata?.sealed) continue;
    if (out.sealed >= maxFiles || out.bytes + o.size > maxBytes) {
      out.left = true;
      break;
    }
    const obj = await bucket.get(o.key);
    if (!obj) continue; // deleted meanwhile
    const sealed = await sealStream(to, obj.body, obj.size);
    const fixed = new FixedLengthStream(sealed.size);
    const piped = sealed.body.pipeTo(fixed.writable);
    piped.catch(() => {}); // a failure shows in the put
    const uploaded = obj.customMetadata?.uploaded || new Date(obj.uploaded).toISOString();
    // Only over the same file: one deleted meanwhile (the member deleted it or left) stays deleted.
    const done = await bucket.put(o.key, fixed.readable, {
      onlyIf: { etagMatches: obj.etag },
      httpMetadata: obj.httpMetadata,
      customMetadata: { ...(obj.customMetadata || {}), sealed: to.id, uploaded },
    });
    if (!done) {
      fixed.readable.cancel().catch(() => {});
      continue;
    }
    await piped;
    out.sealed++;
    out.bytes += o.size;
  }
  return out;
}

/** Reports a run to Panoram's database (panoram_job_report). Needs SUPABASE_URL,
 * SUPABASE_PUBLISHABLE_KEY and the PROJORD_TESTER_REPORT_KEY secret (old name: REPORT_KEY); does nothing without the key. */
export async function report(env, job, ok, detail, overdue = 0, ranAt = new Date()) {
  const key = envFirst(env, "PROJORD_TESTER_REPORT_KEY", "REPORT_KEY");
  if (!key || !env.SUPABASE_URL) return;
  const res = await fetch(`${env.SUPABASE_URL}/rest/v1/rpc/panoram_job_report`, {
    method: "POST",
    headers: { apikey: env.SUPABASE_PUBLISHABLE_KEY, "content-type": "application/json" },
    body: JSON.stringify({
      p_job: job,
      p_key: key,
      p_ok: ok,
      p_detail: String(detail).slice(0, 2000),
      p_overdue: overdue,
      p_ran_at: ranAt.toISOString(),
    }),
  });
  if (!res.ok) throw new Error(`report of ${job} answered ${res.status}: ${await res.text()}`);
}
