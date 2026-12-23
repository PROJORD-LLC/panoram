// Nightly locked copies of the consent records Projord's other products keep in their databases,
// into projord-legal under Projord's one rule for consent records (rule.js): one folder per
// account, consents/<product>/<account id>/, kept while the account exists and for six years
// after it's deleted, sealed to Projord's key, locked by the one consents/ lock rule. Runs from
// this Worker's daily cron, after the agreement purge (this Worker already has the bucket and a
// daily trigger).
//
// Each database hands its records over through legal_consent_rows(p_key, p_set, p_since, p_ids)
// (projord-accounts and panomus migrations named legal_consent_rows, branch legal-consent-rows),
// which checks the key's SHA-256 and returns { until, rows } for a set of records given after
// p_since (up to the database's clock), or for p_set 'present' { present } (which of p_ids are
// still accounts). Each run writes, per account with new rows, one file:
//
//   consents/<product>/<account id>/<YYYY-MM-DD>-<sha256 of the plain text>.jsonl.sealed
//
// one JSON row a line, sealed (the rows name accounts), written once. Each night it also asks
// which accounts with a folder are gone, and notes when it found out
// (state/consents/<product>/ended/<id>.json); KEEP_MS after that, the account's folder is
// deleted. Where each set got to is in state/consent-copy.json. All of state/ is rewritten, so
// not locked.
//
// A product copies only when it's named in CONSENT_COPY_SOURCES (comma-separated): switch one on
// only once its privacy page states the rule (rule.js POLICY_SENTENCE) and its notice period
// has passed.

import { publicKey, sealBytes } from "../../shared/lock.js";
import { envFirst } from "../../shared/env.js";
import { CONSENTS, KEEP_MS, STATE } from "./rule.js";

const STATE_FILE = `${STATE}consent-copy.json`;
const ACCOUNTS = "https://fbfcbgnetvnhifvrncbx.supabase.co";
const CALLSIES = "https://oznjqkjsghfzadepnpls.supabase.co";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

// Each product: its database, the sets of records it copies, and the field naming the account.
// No product has its own keep period: all follow rule.js.
export const SOURCES = {
  // Projord accounts: which terms and policy versions each account agreed to, and the "start
  // right away" acknowledgments and terms accepted at checkout.
  accounts: { url: ACCOUNTS, publishable: "ACCOUNTS_SUPABASE_PUBLISHABLE_KEY", secret: "PROJORD_ACCOUNTS_LEGAL_COPY_KEY", sets: ["agreements", "purchases"], id: "account_id" },
  // Callsies: terms, voice, interest and call recording consents.
  callsies: { url: CALLSIES, publishable: "CALLSIES_SUPABASE_PUBLISHABLE_KEY", secret: "PROJORD_CALLSIES_LEGAL_COPY_KEY", sets: ["consents"], id: "user_id" },
};

const folderOf = (name) => `${CONSENTS}${name}/`;
const endedOf = (name) => `${STATE}consents/${name}/ended/`;
const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
const sha256 = async (bytes) => hex(await crypto.subtle.digest("SHA-256", bytes));

/** The products this run copies: named in CONSENT_COPY_SOURCES and known. */
export function enabledSources(env) {
  return String(env.CONSENT_COPY_SOURCES || "")
    .split(",")
    .map((x) => x.trim())
    .filter((name) => SOURCES[name]);
}

async function call(env, s, body) {
  const key = envFirst(env, s.secret);
  if (!key || !env[s.publishable]) throw new Error(`${s.secret} or ${s.publishable} isn't set`);
  const res = await fetch(`${s.url}/rest/v1/rpc/legal_consent_rows`, {
    method: "POST",
    headers: { apikey: env[s.publishable], "content-type": "application/json" },
    body: JSON.stringify({ p_key: key, p_since: null, p_ids: null, ...body }),
  });
  if (!res.ok) throw new Error(`answered ${res.status}: ${(await res.text()).slice(0, 200)}`);
  return res.json();
}

/** Every key under `prefix`, page by page. */
async function* keys(bucket, prefix, delimiter) {
  let cursor;
  do {
    const page = await bucket.list({ prefix, cursor, delimiter, limit: 1000 });
    if (delimiter) for (const p of page.delimitedPrefixes || []) yield p;
    else for (const o of page.objects) yield o;
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
}

/** Copies each enabled product's new rows, then notes accounts that are gone. Returns
 * { <product>: { rows, files, ended } or { error } }. */
export async function copyConsents(env, { now = Date.now() } = {}) {
  const names = enabledSources(env);
  const out = {};
  if (!names.length) return out;
  const to = publicKey(env, "PROJORD_LOCK_PUBLIC_KEY");
  if (!to) throw new Error("PROJORD_LOCK_PUBLIC_KEY isn't set: consent copies are never kept unsealed");
  const saved = await env.BUCKET.get(STATE_FILE);
  const state = saved ? await saved.json() : {};
  const day = new Date(now).toISOString().slice(0, 10);
  for (const name of names) {
    const s = SOURCES[name];
    const result = { rows: 0, files: 0, ended: 0 };
    try {
      for (const set of s.sets) {
        const at = `${name}/${set}`;
        const since = state[at]?.until || "1970-01-01T00:00:00Z";
        const { until, rows } = await call(env, s, { p_set: set, p_since: since });
        if (typeof until !== "string" || !Array.isArray(rows)) throw new Error("not { until, rows }");
        // One file per account.
        const byAccount = new Map();
        for (const r of rows) {
          const id = String(r[s.id] || "");
          if (!UUID.test(id)) throw new Error(`a row without a valid ${s.id}`);
          if (!byAccount.has(id)) byAccount.set(id, []);
          byAccount.get(id).push(r);
        }
        for (const [id, list] of byAccount) {
          const plain = new TextEncoder().encode(list.map((r) => JSON.stringify(r)).join("\n") + "\n");
          const sha = await sha256(plain);
          const file = `${folderOf(name)}${id}/${day}-${sha}.jsonl.sealed`;
          if (await env.BUCKET.head(file)) continue;
          await env.BUCKET.put(file, await sealBytes(to, plain), {
            httpMetadata: { contentType: "application/octet-stream" },
            customMetadata: { set, rows: String(list.length), since, until, sha256: sha, key_id: to.id },
          });
          result.files++;
        }
        result.rows += rows.length;
        state[at] = { until, at: new Date(now).toISOString() };
      }
      result.ended = await noteEnded(env, name, s, now);
      out[name] = result;
    } catch (e) {
      out[name] = { error: e.message };
    }
  }
  await env.BUCKET.put(STATE_FILE, JSON.stringify(state), { httpMetadata: { contentType: "application/json" } });
  return out;
}

/** Notes when each account with a folder was found gone. Returns how many were new. */
async function noteEnded(env, name, s, now) {
  const ended = new Set();
  for await (const o of keys(env.BUCKET, endedOf(name))) ended.add(o.key.slice(endedOf(name).length).replace(/\.json$/, ""));
  const ids = [];
  for await (const p of keys(env.BUCKET, folderOf(name), "/")) {
    const id = p.slice(folderOf(name).length).replace(/\/$/, "");
    if (UUID.test(id) && !ended.has(id)) ids.push(id);
  }
  let n = 0;
  for (let i = 0; i < ids.length; i += 500) {
    const batch = ids.slice(i, i + 500);
    const { present } = await call(env, s, { p_set: "present", p_ids: batch });
    if (!Array.isArray(present)) throw new Error("not { present }");
    const still = new Set(present.map(String));
    for (const id of batch)
      if (!still.has(id)) {
        await env.BUCKET.put(`${endedOf(name)}${id}.json`, JSON.stringify({ ended_at: now }), { httpMetadata: { contentType: "application/json" } });
        n++;
      }
  }
  return n;
}

/** Deletes each account's folder KEEP_MS after it was found gone, products switched off too. */
export async function purgeConsents(bucket, { now = Date.now() } = {}) {
  let deleted = 0;
  for (const name of Object.keys(SOURCES)) {
    for await (const marker of keys(bucket, endedOf(name))) {
      const got = await bucket.get(marker.key);
      const endedAt = got ? Number((await got.json()).ended_at) : NaN;
      if (!(now - endedAt > KEEP_MS)) continue;
      const id = marker.key.slice(endedOf(name).length).replace(/\.json$/, "");
      const files = [];
      for await (const o of keys(bucket, `${folderOf(name)}${id}/`)) files.push(o.key);
      for (let i = 0; i < files.length; i += 1000) await bucket.delete(files.slice(i, i + 1000));
      await bucket.delete(marker.key);
      deleted += files.length;
    }
  }
  return deleted;
}
