// Nightly locked copies of Projord's other consent records, in projord-legal (Projord's one bucket
// for legal proof), from the databases that hold them. Runs from this Worker's daily cron, after
// the agreement purge, because this Worker already has the bucket and a daily trigger.
//
// Each source is a set of rows a database hands over through its own function,
// legal_consent_rows(p_key, p_set, p_since) (migrations: projord-accounts
// 20261223173456_legal_consent_rows.sql, branch legal-consent-rows, applied; panomus
// 20261223180000_legal_consent_rows.sql, branch legal-consent-rows, not applied), which
// checks the key's SHA-256 and returns { until, rows }: the rows given or changed after p_since,
// up to the database's own clock. Each run that finds rows writes one file:
//
//   <folder><YYYY-MM-DD>-<sha256 of the plain text>.jsonl.sealed
//
// one JSON row a line, sealed to Projord's key (PROJORD_LOCK_PUBLIC_KEY; the rows name accounts),
// written once and never overwritten; the folder's lock rule keeps it from being changed or deleted.
// Where each source got to (`until`) is kept in state/consent-copy.json, which is rewritten and
// so not locked. Each file is deleted `keepDays` after it's written: no later than the source's
// privacy policy keeps the records, and the folder is locked for a week less.
//
// A source copies only when it's named in CONSENT_COPY_SOURCES (comma-separated) and its keepDays
// is set: a source whose privacy policy deletes the records with the account (keepDays null)
// can't be kept in a locked copy until that policy says how long the copy is kept.

import { publicKey, sealBytes } from "../../shared/lock.js";
import { envFirst } from "../../shared/env.js";

const DAY = 24 * 3600 * 1000;
const STATE = "state/consent-copy.json";
const ACCOUNTS = "https://fbfcbgnetvnhifvrncbx.supabase.co";
const CALLSIES = "https://oznjqkjsghfzadepnpls.supabase.co";

export const SOURCES = {
  // Projord accounts: the "start right away" acknowledgments and checkout terms consents. The
  // privacy policy keeps them with the purchase history for 7 years after the account is deleted,
  // so a copy deleted 7 years after it's written is never kept longer than that.
  "accounts-purchases": { url: ACCOUNTS, publishable: "ACCOUNTS_SUPABASE_PUBLISHABLE_KEY", secret: "PROJORD_ACCOUNTS_LEGAL_COPY_KEY", set: "purchases", folder: "accounts/purchase-consents/", keepDays: 7 * 365 + 2 },
  // Which versions of Projord's terms and policy each account agreed to. The policy keeps them
  // "for as long as your account exists": waits for the owner to say how long a copy is kept.
  "accounts-agreements": { url: ACCOUNTS, publishable: "ACCOUNTS_SUPABASE_PUBLISHABLE_KEY", secret: "PROJORD_ACCOUNTS_LEGAL_COPY_KEY", set: "agreements", folder: "accounts/agreements/", keepDays: null },
  // Callsies: terms, voice, interest and call recording consents. Its policy deletes them with the
  // account: waits for the owner, as above.
  callsies: { url: CALLSIES, publishable: "CALLSIES_SUPABASE_PUBLISHABLE_KEY", secret: "PROJORD_CALLSIES_LEGAL_COPY_KEY", set: "consents", folder: "callsies/consents/", keepDays: null },
};

const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
const sha256 = async (bytes) => hex(await crypto.subtle.digest("SHA-256", bytes));

/** The sources this run copies: named in CONSENT_COPY_SOURCES, known, with a retention. */
export function enabledSources(env) {
  return String(env.CONSENT_COPY_SOURCES || "")
    .split(",")
    .map((x) => x.trim())
    .filter((name) => SOURCES[name] && SOURCES[name].keepDays);
}

/** Copies each enabled source's new rows. Returns { <source>: { rows, key } or { error } }. */
export async function copyConsents(env, { now = Date.now() } = {}) {
  const names = enabledSources(env);
  const out = {};
  if (!names.length) return out;
  const to = publicKey(env, "PROJORD_LOCK_PUBLIC_KEY");
  if (!to) throw new Error("PROJORD_LOCK_PUBLIC_KEY isn't set: consent copies are never kept unsealed");
  const saved = await env.BUCKET.get(STATE);
  const state = saved ? await saved.json() : {};
  for (const name of names) {
    const s = SOURCES[name];
    try {
      const key = envFirst(env, s.secret);
      if (!key || !env[s.publishable]) throw new Error(`${s.secret} or ${s.publishable} isn't set`);
      const since = state[name]?.until || "1970-01-01T00:00:00Z";
      const res = await fetch(`${s.url}/rest/v1/rpc/legal_consent_rows`, {
        method: "POST",
        headers: { apikey: env[s.publishable], "content-type": "application/json" },
        body: JSON.stringify({ p_key: key, p_set: s.set, p_since: since }),
      });
      if (!res.ok) throw new Error(`answered ${res.status}: ${(await res.text()).slice(0, 200)}`);
      const { until, rows } = await res.json();
      if (typeof until !== "string" || !Array.isArray(rows)) throw new Error("not { until, rows }");
      let file = null;
      if (rows.length) {
        const plain = new TextEncoder().encode(rows.map((r) => JSON.stringify(r)).join("\n") + "\n");
        const sha = await sha256(plain);
        file = `${s.folder}${new Date(now).toISOString().slice(0, 10)}-${sha}.jsonl.sealed`;
        if (!(await env.BUCKET.head(file)))
          await env.BUCKET.put(file, await sealBytes(to, plain), {
            httpMetadata: { contentType: "application/octet-stream" },
            customMetadata: { rows: String(rows.length), since, until, sha256: sha, key_id: to.id },
          });
      }
      state[name] = { until, at: new Date(now).toISOString() };
      out[name] = { rows: rows.length, file };
    } catch (e) {
      out[name] = { error: e.message };
    }
  }
  await env.BUCKET.put(STATE, JSON.stringify(state), { httpMetadata: { contentType: "application/json" } });
  return out;
}

/** Deletes each source's files once they're `keepDays` old (sources switched off too). */
export async function purgeConsents(bucket, { now = Date.now() } = {}) {
  let deleted = 0;
  for (const s of Object.values(SOURCES)) {
    if (!s.keepDays) continue;
    let cursor;
    do {
      const page = await bucket.list({ prefix: s.folder, cursor, limit: 1000 });
      const old = page.objects.filter((o) => now - new Date(o.uploaded).getTime() > s.keepDays * DAY).map((o) => o.key);
      if (old.length) await bucket.delete(old);
      deleted += old.length;
      cursor = page.truncated ? page.cursor : undefined;
    } while (cursor);
  }
  return deleted;
}
