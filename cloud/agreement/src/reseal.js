// One-off, Dec 23, 2026: seals the Panoram agreement records and receipts kept plain before
// records were sealed (owner, Dec 23). Admin only (index.js), in three steps:
//
//   POST /v1/admin/reseal?step=prepare   reads every plain .json under consents/panoram/, seals
//       each to Projord's key and checks it opens back to the same bytes, writes nothing else,
//       and keeps a manifest once (MANIFEST: key, sha256 and size of the plain bytes, kept_at),
//       sealed, since its keys name installs.
//   POST /v1/admin/reseal?step=write     writes each sealed twin (<key>.sealed, the same kept_at)
//       and checks it opens to the manifest's hash. New keys: allowed while consents/ is locked.
//   POST /v1/admin/reseal?step=delete    deletes each plain original whose sealed twin opens to
//       the manifest's hash (needs the consents/ lock rule off for the moment), then keeps a
//       second manifest once (DONE) with when each was sealed and deleted.
//
// Each step can run again: what's done is skipped. Remove this file once it has run.

import { CONSENTS, keptAt } from "./rule.js";
import { isSealed, openBytes, publicKey, sealBytes } from "../../shared/lock.js";

const REC = `${CONSENTS}panoram/`;
export const MANIFEST = `${CONSENTS}manifests/panoram-reseal-2026-12-23.json.sealed`;
export const DONE = `${CONSENTS}manifests/panoram-reseal-2026-12-23-done.json.sealed`;

const hex = (b) => [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, "0")).join("");
const sha256 = async (bytes) => hex(await crypto.subtle.digest("SHA-256", bytes));
const enc = new TextEncoder();
const dec = new TextDecoder();

async function bytesOf(bucket, key) {
  const o = await bucket.get(key);
  return o ? new Uint8Array(await o.arrayBuffer()) : null;
}

async function plainRecords(bucket) {
  const out = [];
  let cursor;
  do {
    const page = await bucket.list({ prefix: REC, cursor, include: ["customMetadata"] });
    out.push(...page.objects.filter((o) => o.key.endsWith(".json")));
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
  return out;
}

async function sealOpened(env, to, plain) {
  const body = await sealBytes(to, plain);
  if ((await sha256(await openBytes(env, body))) !== (await sha256(plain))) throw new Error("didn't open back");
  return body;
}

async function sealedJson(env, to, value) {
  return sealOpened(env, to, enc.encode(JSON.stringify(value, null, 2)));
}

async function manifest(env) {
  const b = await bytesOf(env.BUCKET, MANIFEST);
  return b ? JSON.parse(dec.decode(await openBytes(env, b))) : null;
}

/** Whether `key`'s sealed twin is kept and opens to `sha`. */
async function twinHolds(env, key, sha) {
  const b = await bytesOf(env.BUCKET, `${key}.sealed`);
  return !!b && isSealed(b) && (await sha256(await openBytes(env, b))) === sha;
}

export async function reseal(env, url) {
  const step = url.searchParams.get("step");
  const to = publicKey(env, "PROJORD_LOCK_PUBLIC_KEY");
  if (!to) return { error: "PROJORD_LOCK_PUBLIC_KEY isn't set" };

  if (step === "prepare") {
    const have = await manifest(env);
    if (have) return { already: true, manifest: have };
    const records = [];
    for (const o of await plainRecords(env.BUCKET)) {
      const plain = await bytesOf(env.BUCKET, o.key);
      await sealOpened(env, to, plain); // checked now; sealed again when written
      records.push({ key: o.key, sha256: await sha256(plain), size: plain.length, kept_at: keptAt(o) });
    }
    const m = { made_at: new Date().toISOString(), key_id: to.id, records };
    await env.BUCKET.put(MANIFEST, await sealedJson(env, to, m), {
      httpMetadata: { contentType: "application/octet-stream" },
      customMetadata: { key_id: to.id },
    });
    return { manifest: m };
  }

  const m = await manifest(env);
  if (!m) return { error: "no manifest: run step=prepare first" };

  if (step === "write") {
    const out = { written: 0, already: 0, bad: [] };
    for (const r of m.records) {
      if (await twinHolds(env, r.key, r.sha256)) {
        out.already++;
        continue;
      }
      if (await env.BUCKET.head(`${r.key}.sealed`)) {
        out.bad.push({ key: r.key, why: "a sealed twin that doesn't open to the manifest" });
        continue;
      }
      const plain = await bytesOf(env.BUCKET, r.key);
      if (!plain || (await sha256(plain)) !== r.sha256) {
        out.bad.push({ key: r.key, why: "the plain record isn't the manifest's" });
        continue;
      }
      await env.BUCKET.put(`${r.key}.sealed`, await sealOpened(env, to, plain), {
        httpMetadata: { contentType: "application/octet-stream" },
        customMetadata: { key_id: to.id, kept_at: String(r.kept_at) },
      });
      if (await twinHolds(env, r.key, r.sha256)) out.written++;
      else out.bad.push({ key: r.key, why: "written but doesn't open" });
    }
    return out;
  }

  if (step === "delete") {
    const out = { started: new Date().toISOString(), deleted: 0, gone: 0, refused: [], done: [] };
    for (const r of m.records) {
      if (!(await twinHolds(env, r.key, r.sha256))) {
        out.refused.push({ key: r.key, why: "no sealed twin that opens to the manifest" });
        continue;
      }
      if (!(await env.BUCKET.head(r.key))) {
        out.gone++;
        continue;
      }
      try {
        await env.BUCKET.delete(r.key);
      } catch (e) {
        out.refused.push({ key: r.key, why: String(e.message || e) });
        continue;
      }
      if (await env.BUCKET.head(r.key)) out.refused.push({ key: r.key, why: "still there (locked?)" });
      else {
        out.deleted++;
        out.done.push({ key: r.key, sealed_as: `${r.key}.sealed`, deleted_at: new Date().toISOString() });
      }
    }
    out.ended = new Date().toISOString();
    if (!out.refused.length && !(await env.BUCKET.head(DONE)))
      await env.BUCKET.put(DONE, await sealedJson(env, to, { manifest: MANIFEST, ...out }), {
        httpMetadata: { contentType: "application/octet-stream" },
        customMetadata: { key_id: to.id },
      });
    return out;
  }
  return { error: "step must be prepare, write or delete" };
}
