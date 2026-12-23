// Agreement records are kept while someone uses Panoram and for six years afterwards (Projord's one
// rule for consent records, rule.js; the Privacy Policy and the Training Terms). A copy of Panoram that's still used agrees again each
// time the terms change, so its newest record says when it was last known to be in use: once
// that's six years old, every record from that copy goes (in projord-legal, under
// consents/panoram/: agreements/<install_id>/, training/<install_id>/, connectors/<install_id>/,
// and the copy's own files in state/panoram/copies/<install_id>/, each on its own; and the first
// copies written under panoram/ on Dec 23, 2026, which stay locked where they are). Runs daily from the Worker's cron trigger, and
// reports to Panoram's database for legal_checks().
//
// An object's time is when it was first kept (rule.js keptAt): `kept_at` for a copy, else when it
// was written. The bucket's lock rules keep each record from being deleted for six years less a
// week after it's written (copies were made within days of the original), so the lock has always
// lifted by the time a record is due.
//
// R2 lists keys in order, so one copy's records come together. A pass that runs out of its
// budget saves where it got to (state/panoram/purge.json, with the copy it was reading) and the
// next run carries on from there.

import { envFirst } from "../../shared/env.js";
import { CONSENTS, KEEP_MS, LOCK_SECONDS, STATE as STATE_DIR, keptAt } from "./rule.js";

export { KEEP_MS, LOCK_SECONDS };
const PREFIXES = [
  `${CONSENTS}panoram/agreements/`,
  `${CONSENTS}panoram/training/`,
  `${CONSENTS}panoram/connectors/`,
  `${STATE_DIR}panoram/copies/`,
  // The first copies, Dec 23, 2026 (see above).
  "panoram/agreements/",
  "panoram/training/",
  "panoram/connectors/",
  "panoram/copies/",
];
const STATE = `${STATE_DIR}panoram/purge.json`;

/**
 * One run: lists up to `pages` pages from where the last run stopped, deleting each copy's
 * records whose newest is over six years old. Returns { deleted, copies, done } where `done` is
 * true when the run finished a whole pass.
 */
export async function purge(bucket, { now = Date.now(), pages = 500 } = {}) {
  const saved = await bucket.get(STATE);
  let { prefix = PREFIXES[0], after, group = null } = saved ? await saved.json() : {};
  let deleted = 0;
  let copies = 0;
  // The copy being read: { id, keys, newest }.
  const finish = async () => {
    if (group && now - group.newest > KEEP_MS) {
      for (let i = 0; i < group.keys.length; i += 1000) await bucket.delete(group.keys.slice(i, i + 1000));
      deleted += group.keys.length;
      copies++;
    }
    group = null;
  };
  for (let n = 0; n < pages; n++) {
    const page = await bucket.list({ prefix, startAfter: after, limit: 1000, include: ["customMetadata"] });
    for (const o of page.objects) {
      const id = o.key.slice(prefix.length).split("/")[0];
      if (group && group.id !== id) await finish();
      group ||= { id, keys: [], newest: 0 };
      group.keys.push(o.key);
      group.newest = Math.max(group.newest, keptAt(o));
      after = o.key;
    }
    if (!page.truncated) {
      await finish();
      after = undefined;
      const next = PREFIXES.indexOf(prefix) + 1;
      if (next === PREFIXES.length) {
        await bucket.put(STATE, JSON.stringify({ prefix: PREFIXES[0] }));
        return { deleted, copies, done: true };
      }
      prefix = PREFIXES[next];
      continue;
    }
  }
  // Out of budget: next time starts after the last key read, with the copy it was in.
  await bucket.put(STATE, JSON.stringify({ prefix, after, group }));
  return { deleted, copies, done: false };
}

/** Reports a run to Panoram's database (panoram_job_report). Needs SUPABASE_URL,
 * SUPABASE_PUBLISHABLE_KEY and the PROJORD_AGREEMENT_REPORT_KEY secret (old name: REPORT_KEY); does nothing without the key. */
export async function report(env, job, ok, detail, overdue = 0) {
  const key = envFirst(env, "PROJORD_AGREEMENT_REPORT_KEY", "REPORT_KEY");
  if (!key || !env.SUPABASE_URL) return;
  const res = await fetch(`${env.SUPABASE_URL}/rest/v1/rpc/panoram_job_report`, {
    method: "POST",
    headers: { apikey: env.SUPABASE_PUBLISHABLE_KEY, "content-type": "application/json" },
    body: JSON.stringify({ p_job: job, p_key: key, p_ok: ok, p_detail: String(detail).slice(0, 2000), p_overdue: overdue }),
  });
  if (!res.ok) throw new Error(`report of ${job} answered ${res.status}: ${await res.text()}`);
}
