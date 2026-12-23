// GET /health for Projord's Workers: whether the service is working and, for Gate's page only,
// why not (projord-ai cloud/gate src/reasons.js reads it). Each Worker passes a check that
// returns { ok, reason, detail, since, provider }:
//
//   reason   one of REASONS: budget (a cap reached: which, and when it resets), provider (an AI
//            or other company failing or rate-limiting: name it and its code), key (a key refused,
//            expired or missing: its NAME, never its value), limit (our own rate limit tripping),
//            error (our code throwing: its class and how often), deploy, attack, maintenance
//   detail   a short plain line, no addresses and no secret values
//
// The reason, detail and since go only to a caller with PROJORD_HEALTH_SECRET (Gate's Worker;
// projord-ops keys.json `projord-health`); anyone else gets { ok } alone, so details never go
// public. Compared in constant time. The check's own failure answers not ok, with its error class.

import { envFirst } from "./env.js";

export const REASONS = ["budget", "provider", "key", "limit", "error", "deploy", "attack", "maintenance"];
const enc = new TextEncoder();

/** Whether `given` is `secret`, in time that doesn't depend on where they differ. */
export function sameSecret(secret, given) {
  if (!secret || !given) return false;
  const a = enc.encode(String(secret)), b = enc.encode(String(given));
  let d = a.length ^ b.length;
  for (let i = 0; i < Math.max(a.length, b.length); i++) d |= (a[i] ?? 0) ^ (b[i] ?? 0);
  return d === 0;
}

// IPv4, and IPv6 (two or more colons with a hex letter or "::", so a time like 12:30:45 stays).
const IP = /\b\d{1,3}(?:\.\d{1,3}){3}\b|(?=[0-9a-f:]*(?:[a-f]|::))(?<![0-9a-f:])(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?![0-9a-f:])/gi;
const clean = (s, n) => String(s ?? "").replace(IP, "[address]").replace(/\s+/g, " ").trim().slice(0, n);

/**
 * The first key in `names` the Worker doesn't have, as a not-ok answer naming it, or null. Each
 * entry is a name, or [new name, old name] while a key is renamed (env.js envFirst).
 */
export function missingKey(env, names) {
  for (const n of names) {
    const [name, old] = Array.isArray(n) ? n : [n];
    const v = old ? envFirst(env, name, old) : env?.[name];
    if (v === undefined || v === null || v === "") return { ok: false, reason: "key", detail: `${name} is missing` };
  }
  return null;
}

/** The /health answer for `request`, from `check()`. */
export async function healthAnswer(request, env, check) {
  let r;
  try {
    r = (await check()) || { ok: false };
  } catch (e) {
    r = { ok: false, reason: "error", detail: `${e?.name || "Error"} in the health check` };
  }
  const auth = request.headers.get("authorization") || "";
  const full = sameSecret(env?.PROJORD_HEALTH_SECRET, auth.startsWith("Bearer ") ? auth.slice(7) : "");
  const reason = REASONS.includes(r.reason) ? r.reason : null;
  const body = !full ? { ok: !!r.ok }
    : { ok: !!r.ok, reason, detail: reason ? clean(r.detail, 160) : "", since: Number.isFinite(r.since) ? r.since : null,
        ...(reason === "provider" && r.provider ? { provider: clean(r.provider, 40) } : {}) };
  return new Response(JSON.stringify(body), { headers: { "content-type": "application/json", "cache-control": "no-store" } });
}
