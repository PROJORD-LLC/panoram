// Checks the daily purge (node test.mjs).
import assert from "node:assert/strict";
import { purge, recordedAt, KEEP_MS, UNFINISHED_MS, AGREE_WITHIN_MS } from "./src/purge.js";
import worker, { actors, joiningReceiptOk, RECEIPT_KEYS, RECEIPT_FRESH_MS, trainerAccess, countForTrainer, deletedForTrainer, notifyTrainer, TRIGGER_UPLOADS } from "./src/index.js";
import { generateKeyPairSync, sign } from "node:crypto";

const DAY = 24 * 3600 * 1000;

/** An R2 bucket in memory, with the parts the purge uses. */
function bucket(objects) {
  const store = new Map(objects.map((o) => [o.key, o]));
  return {
    store,
    async list({ prefix, cursor, limit = 1000 }) {
      const keys = [...store.keys()].filter((k) => k.startsWith(prefix)).sort();
      const start = cursor ? Number(cursor) : 0;
      const page = keys.slice(start, start + limit).map((k) => store.get(k));
      const truncated = start + limit < keys.length;
      return { objects: page, truncated, cursor: truncated ? String(start + limit) : undefined };
    },
    async delete(keys) {
      for (const k of [].concat(keys)) store.delete(k);
    },
  };
}

const now = Date.UTC(2030, 5, 1);
const released = now - AGREE_WITHIN_MS - DAY;
const at = (ms) => new Date(ms).toISOString();
const session = (ms) => {
  const d = new Date(ms);
  const p = (n) => String(n).padStart(2, "0");
  return `${d.getUTCFullYear()}${p(d.getUTCMonth() + 1)}${p(d.getUTCDate())}-${p(d.getUTCHours())}${p(d.getUTCMinutes())}00-paint`;
};
const rec = (member, when, files = ["video.h264", "frames.jsonl", "meta.json"]) =>
  files.map((f) => ({ key: `recordings/${member}/${session(when)}/${f}`, uploaded: at(when) }));
const member = (id, terms) => ({ key: `testers/${id}.json`, uploaded: at(now - 900 * DAY), customMetadata: terms ? { terms: String(terms) } : undefined });

const b = bucket([
  member("agreed", 4),
  member("old", 0),
  ...rec("agreed", now - 2 * DAY), // kept
  ...rec("agreed", now - KEEP_MS - DAY), // over three years
  ...rec("agreed", now - UNFINISHED_MS - DAY, ["video.h264"]), // never finished
  ...rec("agreed", now - DAY, ["video.h264"]), // still arriving: kept
  ...rec("old", released - 10 * DAY), // made before version 4, never agreed: deleted
  ...rec("gone", now - DAY), // not a member
  { key: `inbox/old/${session(released - 10 * DAY)}.json`, uploaded: at(released) },
]);
const counts = await purge(b, { now, termsVersion: 4, released });
assert.deepEqual(counts, { unfinished: 1, three_years: 1, not_a_member: 1, not_agreed: 1, kept: 2 });
assert.ok(![...b.store.keys()].some((k) => k.startsWith("inbox/old/")));

// Before the release date is set, nobody's recordings go for not agreeing.
const c = bucket([member("old", 0), ...rec("old", now - 100 * DAY)]);
assert.equal((await purge(c, { now, termsVersion: 4, released: null })).kept, 1);
// Within the 30 days, they stay.
assert.equal((await purge(c, { now, termsVersion: 4, released: now - 5 * DAY })).kept, 1);

// The time in a recording's name counts, unless the computer's clock was far off.
const up = Date.UTC(2027, 0, 10);
assert.equal(recordedAt("20270109-120000-paint", up), Date.UTC(2027, 0, 9, 12));
assert.equal(recordedAt("20010109-120000-paint", up), up);
assert.equal(recordedAt("20990109-120000-paint", up), up);

// Who did each step is kept with the recording; older recordings have none (the trainer leaves them out).
assert.deepEqual(actors({ program: "paint" }), {});
assert.deepEqual(
  actors({
    actor_version: 1,
    actor_frames: { person: 900, "pano:openai:gpt-6-luna": 120, "bad name!": 5 },
    restricted_frames: 120,
    correction_frames: 30,
    tasks: [{ request: "close the tabs" }],
  }),
  { actor_version: "1", restricted_frames: "120", correction_frames: "30", tasks: "1", actor_frames: "person=900;pano:openai:gpt-6-luna=120" },
);

// --- Joining: Projord's receipt, once, one member per copy ---------------------------------------
{
  const k = generateKeyPairSync("ed25519");
  RECEIPT_KEYS.t1 = Buffer.from(k.publicKey.export({ format: "jwk" }).x, "base64url").toString("base64");
  const nowMs = Date.now();
  let n = 0;
  const receipt = (patch = {}) => {
    n++;
    const r = {
      kind: "training", key_id: "t1", record_id: `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`,
      install_id: "00000000-0000-4000-8000-0000000000a1", terms_version: 4, notice_version: 3, audio_sha256: "a".repeat(64),
      confirmed_at_ms: nowMs, ...patch,
    };
    const text = `panoram-training-v2|${r.key_id}|${r.record_id}|${r.install_id}|${r.terms_version}|${r.notice_version}|${r.audio_sha256}|${r.confirmed_at_ms}`;
    r.signature = sign(null, Buffer.from(text), k.privateKey).toString("base64");
    return r;
  };
  assert.ok(await joiningReceiptOk(receipt(), nowMs));
  assert.ok(!(await joiningReceiptOk({ ...receipt(), install_id: "00000000-0000-4000-8000-0000000000a2" }, nowMs)), "changed");
  assert.ok(!(await joiningReceiptOk(receipt({ key_id: "zz" }), nowMs)), "unknown key id");
  assert.ok(!(await joiningReceiptOk({ ...receipt(), key_id: "r1" }, nowMs)), "another key's id");
  assert.ok(!(await joiningReceiptOk(receipt({ confirmed_at_ms: nowMs - RECEIPT_FRESH_MS - 1 }), nowMs)), "stale");
  assert.ok(!(await joiningReceiptOk(receipt({ kind: "" }), nowMs)), "a terms receipt");
  assert.ok(!(await joiningReceiptOk(receipt({ key_id: "__proto__" }), nowMs)));

  const store = new Map();
  const BUCKET = {
    async head(key) { return store.has(key) ? { customMetadata: store.get(key).meta } : null; },
    async get(key) { const o = store.get(key); return o ? { json: async () => JSON.parse(o.body), text: async () => String(o.body) } : null; },
    async put(key, body, opts = {}) { store.set(key, { body, meta: opts.customMetadata }); },
    async delete(keys) { for (const key of [].concat(keys)) store.delete(key); },
    async list({ prefix }) { return { objects: [...store.keys()].filter((key) => key.startsWith(prefix)).map((key) => ({ key })), truncated: false }; },
  };
  const calls = new Map();
  const env = {
    BUCKET, TOKEN_SECRET: "t".repeat(40),
    JOIN_LIMIT: { async limit({ key }) { calls.set(key, (calls.get(key) || 0) + 1); return { success: calls.get(key) <= 4 }; } },
  };
  const req = (path, method, body, token) =>
    worker.fetch(Object.assign(new Request(`https://x${path}`, { method, body: body == null ? undefined : typeof body === "string" ? body : JSON.stringify(body), headers: token ? { authorization: `Bearer ${token}` } : {} }), { cf: { country: "US" } }), env);
  const join = (agreement, ip) =>
    worker.fetch(Object.assign(new Request("https://x/v1/join", { method: "POST", body: JSON.stringify({ terms: 4, agreement }), headers: { "cf-connecting-ip": ip || "1.1.1.1" } }), { cf: { country: "US" } }), env);

  assert.equal((await join(undefined, "2.2.2.2")).status, 403, "no receipt");
  const first = receipt();
  const ok = await join(first, "2.2.2.2");
  assert.equal(ok.status, 200);
  const { token } = await ok.json();
  assert.equal((await join(first, "3.3.3.3")).status, 409, "a receipt joins once");
  assert.equal((await join(receipt(), "3.3.3.3")).status, 409, "one member per copy");
  assert.equal((await join(receipt({ install_id: "00000000-0000-4000-8000-0000000000b1" }), "4.4.4.4")).status, 200);
  // Per IP: the fifth try in a minute is refused before anything is read.
  for (let i = 0; i < 2; i++) await join(undefined, "2.2.2.2");
  assert.equal((await join(receipt({ install_id: "00000000-0000-4000-8000-0000000000c1" }), "2.2.2.2")).status, 429);
  const noLimit = { ...env };
  delete noLimit.JOIN_LIMIT;
  assert.equal((await worker.fetch(new Request("https://x/v1/join", { method: "POST", body: "{}" }), noLimit)).status, 429);

  // Uploads: sealed only, and the recording before its description.
  const put = (file, bytes) =>
    worker.fetch(Object.assign(new Request(`https://x/v1/upload/20270101-120000-paint/${file}`, { method: "PUT", body: bytes, headers: { authorization: `Bearer ${token}`, "content-length": String(bytes.length) }, duplex: "half" }), { cf: { country: "US" } }), env);
  let r = await put("video.h264", new Uint8Array(100).fill(1));
  assert.equal(r.status, 400);
  assert.match((await r.json()).error, /isn't sealed/);
  r = await put("meta.json", new TextEncoder().encode("{}"));
  assert.equal(r.status, 409, "meta.json before the recording");

  // Renewing: a fresh receipt from the same copy, once.
  const renew = receipt();
  assert.equal((await req("/v1/terms", "POST", { terms: 4, agreement: receipt({ install_id: "00000000-0000-4000-8000-0000000000d1" }) }, token)).status, 403, "another copy's");
  assert.equal((await req("/v1/terms", "POST", { terms: 4, agreement: renew }, token)).status, 200);
  assert.equal((await req("/v1/terms", "POST", { terms: 4, agreement: renew }, token)).status, 409);

  // Leaving frees the copy to join again, with a new receipt.
  assert.ok(store.has(`receipts/${first.record_id}.json`) && store.has(`receipts/${renew.record_id}.json`));
  assert.equal((await req("/v1/me", "DELETE", null, token)).status, 200);
  assert.ok(![...store.keys()].some((k) => k === `receipts/${first.record_id}.json` || k === `receipts/${renew.record_id}.json` || k === `installs/${first.install_id}.json`), "nothing about the member stays");
  assert.equal((await join(receipt(), "5.5.5.5")).status, 200);

  // Skills carry Projord's offline signature when there is one.
  store.set("skills/paint/model.bin", { body: "MODEL" });
  const sig = `s1:${"A".repeat(86)}==`;
  store.set("skills/paint/model.sig", { body: sig });
  BUCKET.get = ((get) => async (key) => {
    const o = await get(key);
    return o && key.endsWith("model.bin") ? { ...o, body: "MODEL", size: 5, httpEtag: '"e"' } : o;
  })(BUCKET.get);
  r = await req("/v1/skills/paint", "GET");
  assert.equal(r.headers.get("x-panoram-skill-signature"), sig);

  // The trainer's two tokens: reading takes one, writing the other. (timingSafeEqual is
  // Cloudflare's; Node's stands in.)
  const { timingSafeEqual } = await import("node:crypto");
  crypto.subtle.timingSafeEqual ??= (a, b) => timingSafeEqual(Buffer.from(a), Buffer.from(b));
  const tenv = { TRAINER_READ_SECRET: "r".repeat(40), TRAINER_WRITE_SECRET: "w".repeat(40) };
  const as = (method, t) => new Request("https://x/v1/admin/object?key=skills/a", { method, headers: { authorization: `Bearer ${t}` } });
  assert.equal(await trainerAccess(as("GET", "r".repeat(40)), tenv), "read");
  assert.equal(await trainerAccess(as("PUT", "r".repeat(40)), tenv), null);
  assert.equal(await trainerAccess(as("PUT", "w".repeat(40)), tenv), "write");
  assert.equal(await trainerAccess(as("GET", "w".repeat(40)), tenv), null);
  assert.equal(await trainerAccess(as("GET", ""), { TRAINER_READ_SECRET: "" }), null, "an unset token opens nothing");
  // The new names first; the old ones still work until they're retired.
  const nenv = { PROJORD_TRAINER_READ_SECRET: "n".repeat(40), TRAINER_READ_SECRET: "r".repeat(40), PROJORD_TRAINER_WRITE_SECRET: "m".repeat(40) };
  assert.equal(await trainerAccess(as("GET", "n".repeat(40)), nenv), "read");
  assert.equal(await trainerAccess(as("GET", "r".repeat(40)), nenv), null, "the old name is only a fallback");
  assert.equal(await trainerAccess(as("PUT", "m".repeat(40)), nenv), "write");
  delete RECEIPT_KEYS.t1;
}

// Projord AI's loop is called every TRIGGER_UPLOADS usable recordings, with its secret; a failed
// call is tried again at the next upload; unset, nothing is called.
{
  const store = new Map();
  const BUCKET = {
    async get(key) { const o = store.get(key); return o ? { json: async () => JSON.parse(o) } : null; },
    async put(key, body) { store.set(key, body); },
  };
  const sent = [];
  let up = false;
  globalThis.fetch = async (url, init) => { sent.push({ url, auth: init.headers.authorization, body: JSON.parse(init.body) }); return { ok: up }; };
  const env = { BUCKET, PROJORD_AI_TRIGGER_URL: "https://loop.example/trigger", PROJORD_AI_TRIGGER_SECRET: "k".repeat(40) };
  const usable = { tasks: [{ request: "save the file" }] };
  assert.equal(await countForTrainer(env, { tasks: [{ request: " " }] }), false, "no request: not counted");
  for (let i = 1; i < TRIGGER_UPLOADS; i++) assert.equal(await countForTrainer(env, usable), false);
  assert.equal(sent.length, 0);
  assert.equal(await countForTrainer(env, usable), false, "the service didn't answer: kept for next time");
  assert.equal(sent.length, 1);
  assert.deepEqual(sent[0], { url: "https://loop.example/trigger", auth: `Bearer ${"k".repeat(40)}`, body: { reason: "uploads" } });
  up = true;
  assert.equal(await countForTrainer(env, usable), true);
  assert.equal(JSON.parse(store.get("trainer/projord-ai-pending.json")).uploads, 0);
  assert.equal(await notifyTrainer({ BUCKET }, "deleted"), false, "unset: nothing called");
  assert.equal(sent.length, 2);
  // A deletion whose call fails is kept for the daily purge to send again; the count is untouched.
  up = false;
  assert.equal(await deletedForTrainer(env), false);
  assert.deepEqual(sent.at(-1).body, { reason: "deleted" });
  let p = JSON.parse(store.get("trainer/projord-ai-pending.json"));
  assert.equal(p.deleted, true);
  assert.equal(p.uploads, 0);
  await countForTrainer(env, usable);
  assert.equal(JSON.parse(store.get("trainer/projord-ai-pending.json")).deleted, true, "an upload keeps the deletion waiting");
  up = true;
  assert.equal(await deletedForTrainer(env), true);
  p = JSON.parse(store.get("trainer/projord-ai-pending.json"));
  assert.equal(p.deleted, undefined);
  assert.equal(p.uploads, 1);
}

console.log("tester checks pass");
