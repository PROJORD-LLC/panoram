// What the agreement and Training Program services check for GET /health (shared/health.js): their
// keys by name, then their bucket (Cloudflare R2) and, for the agreement service, Supabase.

import { missingKey } from "./health.js";

/** Whether R2 answers: a head of a key that needn't exist. */
async function bucket(env) {
  try {
    await env.BUCKET.head("health/probe");
    return null;
  } catch (e) {
    return { ok: false, reason: "provider", provider: "Cloudflare R2", detail: `Cloudflare R2: ${e?.name || "Error"}` };
  }
}

/** Whether Supabase answers its health address with the key (a refusal says key, by name). */
async function supabase(env, fetcher) {
  if (!env.SUPABASE_URL) return null;
  try {
    const r = await fetcher(`${env.SUPABASE_URL}/auth/v1/health`, { headers: { apikey: env.SUPABASE_PUBLISHABLE_KEY || "" } });
    if (r.status === 401 || r.status === 403) return { ok: false, reason: "key", detail: `SUPABASE_PUBLISHABLE_KEY refused (${r.status})` };
    if (r.status === 429) return { ok: true, reason: "limit", detail: "Supabase is rate-limiting (429)" };
    if (r.status >= 500) return { ok: false, reason: "provider", provider: "Supabase", detail: `Supabase answered ${r.status}` };
    return null;
  } catch (e) {
    return { ok: false, reason: "provider", provider: "Supabase", detail: `Supabase couldn't be reached (${e?.name || "Error"})` };
  }
}

export const testerCheck = (env) => async () =>
  missingKey(env, [["PROJORD_TESTER_TOKEN_SECRET", "TOKEN_SECRET"], ["PROJORD_TRAINER_WRITE_SECRET", "TRAINER_WRITE_SECRET"],
    ["PROJORD_TRAINER_READ_SECRET", "TRAINER_READ_SECRET"]]) || (await bucket(env)) || { ok: true };

export const agreementCheck = (env, fetcher = fetch) => async () =>
  missingKey(env, [["PROJORD_AGREEMENT_RECEIPT_KEY", "RECEIPT_KEY"], "RECEIPT_KEY_ID"]) || (await bucket(env)) || (await supabase(env, fetcher)) || { ok: true };
