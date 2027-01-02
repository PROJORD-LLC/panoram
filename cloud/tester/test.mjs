// Checks the daily purge (node test.mjs).
import assert from "node:assert/strict";
import { purge, recordedAt, sealStored, KEEP_MS, UNFINISHED_MS, AGREE_WITHIN_MS } from "./src/purge.js";
import { openBytes } from "../shared/lock.js";
import worker, { LEGACY_JOINS_PER_DAY, accountKey, actors, joiningReceiptOk, RECEIPT_KEYS, RECEIPT_FRESH_MS, trainerAccess, countForTrainer, deletedForTrainer, notifyTrainer, TRIGGER_UPLOADS, TERMS_VERSION, KEEP_FROM, CONVERSATIONS_FROM, SIGNALS_FROM, PAUSES_FROM, replyKept, conversation, cleanSaid, pauses } from "./src/index.js";
import { generateKeyPairSync, sign } from "node:crypto";

const DAY = 24 * 3600 * 1000;

// The test key pair of ../shared/lock.test.mjs (it seals nothing real), and a mirror of Panoram's
// sealing (src/lock.rs), so uploads here can be sealed.
const TEST_PRIVATE = "6IGh2giBMr0/b421qTuTacPYu5NbeCfWSG6CiIAkVHc=";
const TEST_PUBLIC = "vP8CYwcv454uP6yHwuNbb5BZ3U1RrghhxbYK92/ZdiI=";
async function seal(plain, id = "t9") {
  const pub = new Uint8Array(Buffer.from(TEST_PUBLIC, "base64"));
  const eph = await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"]);
  const ephPub = new Uint8Array(await crypto.subtle.exportKey("raw", eph.publicKey));
  const header = new Uint8Array([0x50, 0x4c, 0x4b, 0x31, 1, id.length, ...new TextEncoder().encode(id), ...ephPub, 0, 1, 0, 0]);
  const peer = await crypto.subtle.importKey("raw", pub, { name: "X25519" }, false, []);
  const shared = await crypto.subtle.deriveBits({ name: "X25519", public: peer }, eph.privateKey, 256);
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: new Uint8Array([...ephPub, ...pub]), info: new Uint8Array([...new TextEncoder().encode("panoram-lock-v1"), ...header]) },
    ikm,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
  );
  const CHUNK = 64 * 1024;
  const parts = [header];
  for (let i = 0, c = 0; ; i += CHUNK, c++) {
    const piece = plain.slice(i, i + CHUNK);
    const last = piece.length < CHUNK;
    const iv = new Uint8Array(12);
    new DataView(iv.buffer).setUint32(7, c);
    iv[11] = last ? 1 : 0;
    parts.push(new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv }, key, piece)));
    if (last) break;
  }
  return new Uint8Array(Buffer.concat(parts));
}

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
  ...rec("agreed", now - KEEP_MS - DAY), // over a year
  ...rec("agreed", now - UNFINISHED_MS - DAY, ["video.h264"]), // never finished
  ...rec("agreed", now - DAY, ["video.h264"]), // still arriving: kept
  ...rec("old", released - 10 * DAY), // made before version 4, never agreed: deleted
  ...rec("gone", now - DAY), // not a member
  { key: `inbox/old/${session(released - 10 * DAY)}.json`, uploaded: at(released) },
]);
const counts = await purge(b, { now, termsVersion: 4, released });
assert.deepEqual(counts, { unfinished: 1, one_year: 1, not_a_member: 1, not_agreed: 1, kept: 2 });
// One year (and a leap day) is the limit: a recording 364 days old stays, one 367 days old goes.
assert.equal(KEEP_MS, 366 * DAY);
{
  const y = bucket([member("m", 5), ...rec("m", now - 364 * DAY), ...rec("m", now - 367 * DAY)]);
  assert.deepEqual(await purge(y, { now, termsVersion: 4, released: null }), { unfinished: 0, one_year: 1, not_a_member: 0, not_agreed: 0, kept: 1 });
}
// A file sealed after it arrived keeps its first upload time: sealing never makes it look newer.
{
  const old = rec("m", now - 367 * DAY).map((o) => ({ ...o, uploaded: at(now), customMetadata: { sealed: "t9", uploaded: o.uploaded } }));
  const z = bucket([member("m", 5), ...old.map((o) => ({ ...o, key: o.key.replace(/\/\d{8}-\d{6}-/, "/x-") }))]);
  assert.equal((await purge(z, { now, termsVersion: 4, released: null })).one_year, 1);
}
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

// Replies kept only from models that may teach (Panoram's said::reply_kept).
for (const a of ["pano:projord:projord-auto", "pano:local:open-4b", "pano:rule"]) assert.ok(replyKept(a), a);
for (const a of ["pano:anthropic:claude-x", "pano:openai:gpt-6-luna", "pano:google:gemini", "pano:projord:claude-x", "pano:local:gpt-oss", "unknown", "mixed", ""])
  assert.ok(!replyKept(a), a);
assert.equal(conversation({ program: "Panoram", said: [{ text: "hi", decided_by: "pano:rule" }] }, 100), null);
// Pause clips: each clip inside pauses.pcm, with an outcome and situation Panoram writes.
{
  const clip = { at: 0, n: 100, pause_at: 60, silence_ms: 400, kept_silence_ms: 400, chance: 0.3, cell: "talk-long", carried_on: true, how: "resumed", words: "open the" };
  const m = { program: "Panoram", pauses_version: 1, rate: 16000, pauses: [clip], pause_counts: { cells: [] } };
  assert.equal(pauses(m, 100, 200), null);
  assert.match(pauses(m, 100, 150), /isn't in pauses.pcm/);
  assert.match(pauses({ ...m, pauses: [{ ...clip, how: "guess" }] }, 100, 200), /what came after/);
  assert.match(pauses({ ...m, pauses: [{ ...clip, cell: "x" }] }, 100, 200), /situation/);
  assert.match(pauses({ ...m, rate: 8000 }, 100, 200), /version/);
  assert.equal(PAUSES_FROM, 8);
}
assert.match(conversation({ program: "Panoram", said: [{ text: null, decided_by: "pano:rule" }] }, 100), /doesn't say why/);
assert.match(conversation({ program: "Panoram", said: new Array(501).fill({ text: "a", decided_by: "pano:rule" }) }, 100), /too many/);
assert.match(conversation({ program: "Panoram", said: [] }, 5 * 1024 * 1024), /too large/);
assert.deepEqual(cleanSaid({ said: [{ hidden: "mail", text: "secret", heard: "secret", reply: "x", reply_by: "pano:rule" }] }).said, [{ hidden: "mail", reply_by: "pano:rule" }]);
// Signals: only Panoram's fields and values, and kept only under Training Terms that list them.
const signals = { voice: true, other_recent: false, computer_sound: true, since_pano: "30", loudness: "low" };
assert.equal(conversation({ program: "Panoram", said: [{ text: "hi", decided_by: "pano:rule", signals }] }, 100), null);
assert.match(conversation({ program: "Panoram", said: [{ text: "hi", decided_by: "pano:rule", signals: { pitch: 3 } }] }, 100), /signals/);
assert.match(conversation({ program: "Panoram", said: [{ text: "hi", decided_by: "pano:rule", signals: { loudness: -42.5 } }] }, 100), /signals/);
assert.deepEqual(cleanSaid({ said: [{ text: "hi", signals }] }, SIGNALS_FROM - 1).said, [{ text: "hi" }]);
assert.deepEqual(cleanSaid({ said: [{ text: "hi", signals }] }).said, [{ text: "hi" }]);
assert.deepEqual(cleanSaid({ said: [{ text: "hi", signals }] }, SIGNALS_FROM).said, [{ text: "hi", signals }]);
assert.deepEqual(cleanSaid({ said: [{ hidden: "voiceprint", signals }] }, SIGNALS_FROM).said, [{ hidden: "voiceprint" }]);
assert.ok(SIGNALS_FROM > CONVERSATIONS_FROM);
assert.deepEqual(actors({ kind: "conversation", actor_version: 1, said: [{}, {}] }), { actor_version: "1", kind: "conversation", said: "2" });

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
      install_id: "00000000-0000-4000-8000-0000000000a1", terms_version: TERMS_VERSION, notice_version: 3, audio_sha256: "a".repeat(64),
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
    async put(key, body, opts = {}) {
      // A stream is read to its end, as R2 does.
      if (body && typeof body.getReader === "function") body = Buffer.from(await new Response(body).arrayBuffer());
      store.set(key, { body, meta: opts.customMetadata });
    },
    async delete(keys) { for (const key of [].concat(keys)) store.delete(key); },
    async list({ prefix }) { return { objects: [...store.keys()].filter((key) => key.startsWith(prefix)).map((key) => ({ key })), truncated: false }; },
  };
  const calls = new Map();
  const env = {
    BUCKET, PROJORD_TESTER_TOKEN_SECRET: "t".repeat(40), PROJORD_LOCK_KEY_T9: TEST_PRIVATE,
    JOIN_LIMIT: { async limit({ key }) { calls.set(key, (calls.get(key) || 0) + 1); return { success: calls.get(key) <= 4 }; } },
  };
  const req = (path, method, body, token) =>
    worker.fetch(Object.assign(new Request(`https://x${path}`, { method, body: body == null ? undefined : typeof body === "string" ? body : JSON.stringify(body), headers: token ? { authorization: `Bearer ${token}` } : {} }), { cf: { country: "US" } }), env);
  const join = (agreement, ip) =>
    worker.fetch(Object.assign(new Request("https://x/v1/join", { method: "POST", body: JSON.stringify({ terms: TERMS_VERSION, agreement }), headers: { "cf-connecting-ip": ip || "1.1.1.1" } }), { cf: { country: "US" } }), env);

  assert.equal((await join(undefined, "2.2.2.2")).status, 403, "no receipt");
  const first = receipt();
  const ok = await join(first, "2.2.2.2");
  assert.equal(ok.status, 200);
  const { token, tester: firstMember } = await ok.json();
  const member1 = () => firstMember;
  assert.equal((await join(first, "3.3.3.3")).status, 409, "a receipt joins once");
  // One member per copy: a new receipt from the same copy (its token was lost) gets the same
  // member and token back, with the receipt kept on the member.
  {
    const again = receipt();
    const res = await join(again, "3.3.3.3");
    assert.equal(res.status, 200, "the same copy, agreeing again");
    const body = await res.json();
    assert.deepEqual([body.tester, body.token, body.rejoined], [firstMember, token, true]);
    assert.ok(JSON.parse(store.get(`testers/${firstMember}.json`).body).receipts.includes(again.record_id));
    assert.equal((await join(again, "3.3.3.3")).status, 409, "that receipt joins once too");
  }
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
  let r = await put("video.ivf", new Uint8Array(100).fill(1));
  assert.equal(r.status, 400);
  assert.match((await r.json()).error, /isn't sealed/);
  r = await put("meta.json", new TextEncoder().encode("{}"));
  assert.equal(r.status, 400, "an unsealed meta.json");
  r = await put("meta.json", await seal(new TextEncoder().encode(JSON.stringify({ program: "Paint", seconds_recorded: 60 }))));
  assert.equal(r.status, 409, "meta.json before the recording");

  // A conversation recording: its sealed meta.json alone, sentences checked, replies only from
  // models that may teach, deleted with the member.
  const talk = "20270101-120500-panoram-conversation";
  const putTalk = async (meta, session = talk) => {
    const bytes = await seal(new TextEncoder().encode(JSON.stringify(meta)));
    return worker.fetch(Object.assign(new Request(`https://x/v1/upload/${session}/meta.json`, { method: "PUT", body: bytes, headers: { authorization: `Bearer ${token}`, "content-length": String(bytes.length) }, duplex: "half" }), { cf: { country: "US" } }), env);
  };
  const said = [
    { id: 1, text: "open the downloads folder", decided_by: "pano:projord:projord-auto", answer: "task", outcome: "done", replied: true, reply_by: "pano:projord:projord-auto", reply: "Opened Downloads." },
    { id: 2, text: "what's the weather", decided_by: "pano:anthropic:claude-haiku-5-5", answer: "answered", replied: true, reply_by: "pano:anthropic:claude-haiku-5-5", reply: "Sunny." },
    { id: 3, text: null, hidden: "chat", decided_by: "pano:rule", answer: "task", decision: { intent: "command", request: "type see you" } },
  ];
  const talkMeta = { kind: "conversation", program: "Panoram", actor_version: 1, said_version: 1, said };
  r = await putTalk(talkMeta);
  assert.equal(r.status, 200);
  assert.deepEqual(await r.json(), { stored: true, kept: true });
  const kept = JSON.parse(store.get(`recordings/${member1()}/${talk}/meta.json`).body);
  assert.equal(kept.said[0].reply, "Opened Downloads.");
  assert.equal(kept.said[1].reply, undefined, "Anthropic's reply isn't kept");
  assert.equal(kept.said[1].text, "what's the weather", "the member's own words are");
  assert.equal(kept.said[2].decision.request, undefined);
  const inbox = JSON.parse(store.get(`inbox/${member1()}/${talk}.json`).body);
  assert.equal(inbox.kind, "conversation");
  assert.equal(inbox.said, "3");
  assert.equal((await putTalk({ ...talkMeta, said: [] }, "20270101-121000-panoram-conversation")).status, 200);
  assert.ok(!store.has(`inbox/${member1()}/20270101-121000-panoram-conversation.json`), "nothing said: not kept");
  assert.equal((await putTalk({ ...talkMeta, said: [{ id: 1, text: "x".repeat(3000), decided_by: "pano:rule" }] }, "20270101-121500-panoram-conversation")).status, 400);
  assert.equal((await putTalk({ ...talkMeta, program: "Paint" }, "20270101-122000-panoram-conversation")).status, 400);
  // Deleting it deletes it from storage and the trainer's inbox.
  assert.equal((await req(`/v1/recording/${talk}`, "DELETE", null, token)).status, 200);
  assert.ok(![...store.keys()].some((k) => k.includes(talk)));
  assert.equal((await putTalk(talkMeta)).status, 200);

  // Renewing: a fresh receipt from the same copy, once.
  const renew = receipt();
  assert.equal((await req("/v1/terms", "POST", { terms: TERMS_VERSION, agreement: receipt({ install_id: "00000000-0000-4000-8000-0000000000d1" }) }, token)).status, 403, "another copy's");
  assert.equal((await req("/v1/terms", "POST", { terms: TERMS_VERSION, agreement: renew }, token)).status, 200);
  assert.equal((await req("/v1/terms", "POST", { terms: TERMS_VERSION, agreement: renew }, token)).status, 409);

  // Leaving frees the copy to join again, with a new receipt.
  assert.ok(store.has(`receipts/${first.record_id}.json`) && store.has(`receipts/${renew.record_id}.json`));
  assert.equal((await req("/v1/me", "DELETE", null, token)).status, 200);
  assert.ok(![...store.keys()].some((k) => k.includes(firstMember)), "leaving deletes every recording, conversations too");
  assert.ok(![...store.keys()].some((k) => k === `receipts/${first.record_id}.json` || k === `receipts/${renew.record_id}.json` || k === `installs/${first.install_id}.json`), "nothing about the member stays");
  assert.equal((await join(receipt(), "5.5.5.5")).status, 200);

  // Projord's accounts service: a member whose Projord account is set to be deleted is paused
  // (uploads refused with 423, so Panoram keeps them; "paused" in the record's metadata for the
  // trainer), resumed exactly as before when the account is kept, and leaves when it's deleted.
  {
    globalThis.FixedLengthStream ??= class { constructor() { const t = new TransformStream(); this.readable = t.readable; this.writable = t.writable; } };
    const { timingSafeEqual } = await import("node:crypto");
    crypto.subtle.timingSafeEqual ??= (a, b) => timingSafeEqual(Buffer.from(a), Buffer.from(b));
    env.PROJORD_TESTER_DELETION_KEY = "d".repeat(40);
    const account = (body, key = env.PROJORD_TESTER_DELETION_KEY) =>
      worker.fetch(new Request("https://x/v1/account", { method: "POST", body: JSON.stringify(body), headers: { authorization: `Bearer ${key}` } }), env);
    const joined = receipt({ install_id: "00000000-0000-4000-8000-0000000000e1" });
    const { token: tp, tester: mp } = await (await join(joined, "8.8.8.1")).json();
    const renewed = receipt({ install_id: "00000000-0000-4000-8000-0000000000e1" });
    assert.equal((await req("/v1/terms", "POST", { terms: TERMS_VERSION, agreement: renewed }, tp)).status, 200);
    assert.equal(JSON.parse(store.get(`receipts/${renewed.record_id}.json`).body).member, mp, "the mark names the member");
    const other = receipt({ install_id: "00000000-0000-4000-8000-0000000000e2" });
    const { token: to, tester: mo } = await (await join(other, "8.8.8.2")).json();
    const upTo = async (session, file, plain, token) => {
      const bytes = await seal(plain);
      return worker.fetch(Object.assign(new Request(`https://x/v1/upload/${session}/${file}`, { method: "PUT", body: bytes, headers: { authorization: `Bearer ${token}`, "content-length": String(bytes.length) }, duplex: "half" }), { cf: { country: "US" } }), env);
    };
    const sent = "20270104-090000-paint";
    assert.equal((await upTo(sent, "video.h264", new Uint8Array(3000).fill(5), tp)).status, 200);
    const reqA = "00000000-0000-4000-8000-00000000aaa1";
    const reqB = "00000000-0000-4000-8000-00000000bbb1";

    assert.equal((await account({ action: "pause", request_id: reqA, agreements: [joined.record_id] }, "x".repeat(40))).status, 404, "another key");
    assert.equal((await account({ action: "stop", request_id: reqA, agreements: [] })).status, 400);
    assert.equal((await account({ action: "pause", request_id: reqA, agreements: ["nope"] })).status, 400);
    // An old mark, from before marks named the member, is found through the member records.
    store.set(`receipts/${joined.record_id}.json`, { body: JSON.stringify({ at: "2026-12-24T00:00:00Z" }) });
    let r = await account({ action: "pause", request_id: reqA, agreements: [joined.record_id, renewed.record_id, "00000000-0000-4000-8000-0000000000ff"] });
    assert.deepEqual(await r.json(), { done: true, members: 1 });
    assert.equal(JSON.parse(store.get(`receipts/${joined.record_id}.json`).body).member, mp, "and then names it");
    assert.equal(store.get(`testers/${mp}.json`).meta.paused, "1");
    assert.equal(store.get(`testers/${mo}.json`).meta.paused, undefined, "other members aren't touched");
    r = await upTo("20270104-100000-paint", "video.h264", new Uint8Array(3000).fill(6), tp);
    assert.equal(r.status, 423, "paused: not taken, so Panoram keeps it and tries later");
    assert.equal((await r.json()).paused, true);
    assert.ok(![...store.keys()].some((k) => k.includes("20270104-100000-paint")));
    assert.equal((await (await req("/v1/me", "GET", null, tp)).json()).paused, true);
    assert.equal((await (await req("/v1/me", "GET", null, to)).json()).paused, false);
    assert.equal((await upTo("20270104-100000-paint", "video.h264", new Uint8Array(3000).fill(6), to)).status, 200, "other members send as before");
    // What was sent stays while paused; agreeing again keeps the pause.
    assert.ok(store.has(`recordings/${mp}/${sent}/video.h264`));
    assert.equal((await req("/v1/terms", "POST", { terms: TERMS_VERSION, agreement: receipt({ install_id: "00000000-0000-4000-8000-0000000000e1" }) }, tp)).status, 200);
    assert.equal(store.get(`testers/${mp}.json`).meta.paused, "1");
    // Repeating is harmless; a resume by another request leaves this pause.
    assert.deepEqual(await (await account({ action: "pause", request_id: reqA, agreements: [joined.record_id] })).json(), { done: true, members: 1 });
    await account({ action: "resume", request_id: reqB, agreements: [joined.record_id] });
    assert.equal(store.get(`testers/${mp}.json`).meta.paused, "1", "only the request that paused resumes");
    // Kept: exactly as before, no new agreement.
    const before = JSON.parse(store.get(`testers/${mp}.json`).body);
    assert.deepEqual(await (await account({ action: "resume", request_id: reqA, agreements: [joined.record_id] })).json(), { done: true, members: 1 });
    const after = JSON.parse(store.get(`testers/${mp}.json`).body);
    assert.equal(store.get(`testers/${mp}.json`).meta.paused, undefined);
    assert.equal(after.paused, undefined);
    assert.deepEqual({ ...after }, (({ paused, ...rest }) => rest)(before));
    assert.equal((await upTo("20270104-100000-paint", "video.h264", new Uint8Array(3000).fill(6), tp)).status, 200, "sending goes on");
    // Deleted: the member leaves, as with DELETE /v1/me.
    await account({ action: "pause", request_id: reqB, agreements: [renewed.record_id] });
    r = await account({ action: "end", request_id: reqB, agreements: [renewed.record_id] });
    assert.deepEqual(await r.json(), { done: true, members: 1 });
    assert.ok(![...store.keys()].some((k) => k.includes(mp)), "every recording and record goes");
    assert.ok(!store.has(`receipts/${joined.record_id}.json`) && !store.has("installs/00000000-0000-4000-8000-0000000000e1.json"));
    assert.equal((await req("/v1/me", "GET", null, tp)).status, 401);
    assert.deepEqual(await (await account({ action: "end", request_id: reqB, agreements: [renewed.record_id] })).json(), { done: true, members: 0 }, "again: nothing left, done");
    assert.ok(store.has(`testers/${mo}.json`));
    delete env.PROJORD_TESTER_DELETION_KEY;
    assert.equal((await account({ action: "pause", request_id: reqA, agreements: [other.record_id] }, "")).status, 404, "unset: refused");
  }

  // Several versions at once: copies showing version 4 (released before version 5) join, agree and
  // send screen recordings as before; conversation recordings come only from members on version 5
  // or later (version 6 adds launch events, which are in meta.json and need nothing here; version 7 changes no recording; version 8 adds signals and pause clips; version 9 adds take-overs of the game model, version 10 membership per account and version 11 no change in meaning, none a new recording).
  {
    assert.equal(TERMS_VERSION, 11);
    assert.equal(KEEP_FROM, 4);
    assert.equal(CONVERSATIONS_FROM, 5);
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 4 }), nowMs), "a version 4 receipt");
    assert.ok(!(await joiningReceiptOk(receipt({ terms_version: 3 }), nowMs)), "older than accepted");
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 6 }), nowMs), "a version 6 receipt");
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 7 }), nowMs), "a version 7 receipt");
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 8 }), nowMs), "a version 8 receipt");
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 9 }), nowMs), "a version 9 receipt");
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 10 }), nowMs), "a version 10 receipt");
    assert.ok(await joiningReceiptOk(receipt({ terms_version: 11 }), nowMs), "a version 11 receipt");
    assert.ok(!(await joiningReceiptOk(receipt({ terms_version: 12 }), nowMs)), "newer than current");
    const joinAs = (terms, agreement, ip) =>
      worker.fetch(Object.assign(new Request("https://x/v1/join", { method: "POST", body: JSON.stringify({ terms, agreement }), headers: { "cf-connecting-ip": ip } }), { cf: { country: "US" } }), env);
    const copy4 = "00000000-0000-4000-8000-0000000004a1";
    assert.equal((await joinAs(3, receipt({ install_id: copy4, terms_version: 4 }), "6.6.6.1")).status, 409, "a version 3 copy updates first");
    assert.equal((await joinAs(4, receipt({ install_id: copy4, terms_version: 5 }), "6.6.6.1")).status, 403, "the receipt is for the version the copy sent");
    let r = await joinAs(4, receipt({ install_id: copy4, terms_version: 4 }), "6.6.6.2");
    assert.equal(r.status, 200);
    const { token: t4, tester: m4 } = await r.json();
    assert.equal(JSON.parse(store.get(`testers/${m4}.json`).body).terms, 4);
    assert.equal(store.get(`testers/${m4}.json`).meta.terms, "4");
    const up = async (session, file, plain, token = t4) => {
      const bytes = await seal(plain);
      return worker.fetch(Object.assign(new Request(`https://x/v1/upload/${session}/${file}`, { method: "PUT", body: bytes, headers: { authorization: `Bearer ${token}`, "content-length": String(bytes.length) }, duplex: "half" }), { cf: { country: "US" } }), env);
    };
    const json = (o) => new TextEncoder().encode(JSON.stringify(o));
    // Cloudflare's FixedLengthStream; a pass-through stands in.
    globalThis.FixedLengthStream ??= class { constructor() { const t = new TransformStream(); this.readable = t.readable; this.writable = t.writable; } };
    // A version 4 member's screen recording: stored and sent to the trainer, as before.
    const screen = "20270102-090000-paint";
    assert.equal((await up(screen, "video.ivf", new Uint8Array(5000).fill(3))).status, 200);
    assert.equal((await up(screen, "frames.jsonl", new TextEncoder().encode('{"t":0}\n'))).status, 200);
    r = await up(screen, "meta.json", json({ program: "Paint", seconds_recorded: 60 }));
    assert.deepEqual(await r.json(), { stored: true, kept: true });
    assert.ok(store.has(`inbox/${m4}/${screen}.json`));
    // Their conversation recording: answered as not kept (so Panoram drops it and goes on), nothing
    // stored or counted.
    const usage = () => [...store.keys()].filter((k) => k.startsWith(`usage/${m4}/`)).map((k) => store.get(k).body).join();
    const before = usage();
    const talk4 = "20270102-091000-panoram-conversation";
    const talkMeta = { kind: "conversation", program: "Panoram", actor_version: 1, said_version: 1, said: [{ id: 1, text: "open my mail", decided_by: "pano:rule", answer: "task" }] };
    r = await up(talk4, "meta.json", json(talkMeta));
    assert.equal(r.status, 200);
    const refused = await r.json();
    assert.equal(refused.kept, false);
    assert.equal(refused.stored, false);
    assert.match(refused.reason, /version 5 of the Training Terms/);
    assert.ok(![...store.keys()].some((k) => k.includes(talk4)), "nothing of it is stored");
    assert.equal(usage(), before, "not counted against the day");
    // Their other uploads go on.
    const screen2 = "20270102-092000-paint";
    assert.equal((await up(screen2, "video.h264", new Uint8Array(5000).fill(4))).status, 200);
    assert.equal((await up(screen2, "frames.jsonl", new TextEncoder().encode('{"t":0}\n'))).status, 200);
    assert.deepEqual(await (await up(screen2, "meta.json", json({ program: "Paint", seconds_recorded: 60 }))).json(), { stored: true, kept: true });
    // A version 4 copy agreeing again (for example after updating from version 3) is accepted.
    r = await req("/v1/terms", "POST", { terms: 4, agreement: receipt({ install_id: copy4, terms_version: 4 }) }, t4);
    assert.equal(r.status, 200);
    assert.deepEqual(await r.json(), { terms: 4 });
    assert.equal((await req("/v1/terms", "POST", { terms: 5, agreement: receipt({ install_id: copy4, terms_version: 4 }) }, t4)).status, 403, "the receipt is for the version sent");
    assert.equal((await req("/v1/terms", "POST", { terms: 3, agreement: receipt({ install_id: copy4, terms_version: 3 }) }, t4)).status, 409);
    // Pause clips: refused below version 8 before anything is stored; from version 8, the sound
    // first, then its meta.json, each clip checked against the sound's length.
    const clips = "20270102-093000-panoram-pauses";
    const pcm = new Uint8Array(400).fill(1);
    const clip = { at: 0, n: 100, pause_at: 60, silence_ms: 400, kept_silence_ms: 400, chance: 0.3, cell: "talk-long", carried_on: true, how: "resumed", words: "open the" };
    const pauseMeta = { kind: "pauses", program: "Panoram", pauses_version: 1, rate: 16000, pauses: [clip, { ...clip, at: 100, how: "quiet", carried_on: false }], pause_counts: { cells: [] } };
    let pr = await (await up(clips, "pauses.pcm", pcm)).json();
    assert.equal(pr.kept, false);
    assert.match(pr.reason, /version 8 of the Training Terms/);
    assert.ok(![...store.keys()].some((k) => k.includes(clips)), "nothing of it is stored");
    // After updating to a version 5 copy and agreeing to version 5, conversations are kept.
    r = await req("/v1/terms", "POST", { terms: 5, agreement: receipt({ install_id: copy4, terms_version: 5 }) }, t4);
    assert.deepEqual(await r.json(), { terms: 5 });
    assert.deepEqual(JSON.parse(store.get(`testers/${m4}.json`).body).agreed.map((a) => a.terms), [4, 5]);
    assert.deepEqual(await (await up(talk4, "meta.json", json(talkMeta))).json(), { stored: true, kept: true });
    assert.ok(store.has(`inbox/${m4}/${talk4}.json`));
    // Going back to a version 4 copy and agreeing there doesn't undo the version 5 agreement.
    r = await req("/v1/terms", "POST", { terms: 4, agreement: receipt({ install_id: copy4, terms_version: 4 }) }, t4);
    assert.deepEqual(await r.json(), { terms: 5 });
    assert.equal(store.get(`testers/${m4}.json`).meta.terms, "5");
    // A version 5 copy joins directly, and its conversations are kept.
    r = await joinAs(5, receipt({ install_id: "00000000-0000-4000-8000-0000000005a1", terms_version: 5 }), "6.6.6.3");
    assert.equal(r.status, 200);
    const { token: t5, tester: m5 } = await r.json();
    assert.equal(JSON.parse(store.get(`testers/${m5}.json`).body).terms, 5);
    assert.deepEqual(await (await up("20270102-093000-panoram-conversation", "meta.json", json(talkMeta), t5)).json(), { stored: true, kept: true });
    // A member below version 4 sends nothing.
    store.get(`testers/${m5}.json`).meta.terms = "3";
    assert.equal((await up("20270102-094000-paint", "video.h264", new Uint8Array(10), t5)).status, 409);
    // Agreeing to version 8, pause clips are kept.
    store.get(`testers/${m5}.json`).meta.terms = "5";
    assert.equal((await req("/v1/terms", "POST", { terms: 8, agreement: receipt({ install_id: copy4, terms_version: 8 }) }, t4)).status, 200);
    assert.equal((await up(clips, "meta.json", json(pauseMeta))).status, 409, "the sound comes first");
    assert.equal((await up(clips, "pauses.pcm", pcm)).status, 200);
    assert.deepEqual(await (await up(clips, "meta.json", json(pauseMeta))).json(), { stored: true, kept: true });
    assert.ok(store.has(`inbox/${m4}/${clips}.json`));
    const bad = "20270102-093500-panoram-pauses";
    assert.equal((await up(bad, "pauses.pcm", new Uint8Array(100))).status, 200);
    assert.equal((await up(bad, "meta.json", json(pauseMeta))).status, 400, "clips past the sound's end");
    assert.ok(![...store.keys()].some((k) => k.includes(bad)), "a bad one is deleted");
  }

  // With the trainer's key set, what's stored is sealed to it: this service can't open it, the
  // trainer's key can, and the object says which key in its metadata.
  {
    const kp = await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"]);
    const pkcs8 = new Uint8Array(await crypto.subtle.exportKey("pkcs8", kp.privateKey));
    const trainerPrivate = Buffer.from(pkcs8.slice(pkcs8.length - 32)).toString("base64");
    const trainerPublic = Buffer.from(await crypto.subtle.exportKey("raw", kp.publicKey)).toString("base64");
    const trainerEnv = { PROJORD_LOCK_KEY_TR9: trainerPrivate };
    env.PROJORD_TRAINER_LOCK_PUBLIC_KEY = `tr9:${trainerPublic}`;
    const r = await join(receipt({ install_id: "00000000-0000-4000-8000-0000000009a1" }), "7.7.7.7");
    const { token: ts, tester: ms } = await r.json();
    const up = async (session, file, plain) => {
      const bytes = await seal(plain);
      return worker.fetch(Object.assign(new Request(`https://x/v1/upload/${session}/${file}`, { method: "PUT", body: bytes, headers: { authorization: `Bearer ${ts}`, "content-length": String(bytes.length) }, duplex: "half" }), { cf: { country: "US" } }), env);
    };
    const screen = "20270103-090000-paint";
    const video = new Uint8Array(200_000).map((_, i) => i % 251);
    assert.equal((await up(screen, "video.h264", video)).status, 200);
    assert.equal((await up(screen, "frames.jsonl", new TextEncoder().encode('{"t":0}\n'))).status, 200);
    const metaPlain = { program: "Paint", seconds_recorded: 60, windows: ["Untitled - Paint"] };
    assert.deepEqual(await (await up(screen, "meta.json", new TextEncoder().encode(JSON.stringify(metaPlain)))).json(), { stored: true, kept: true });
    for (const f of ["video.h264", "frames.jsonl", "meta.json"]) {
      const o = store.get(`recordings/${ms}/${screen}/${f}`);
      assert.equal(o.meta.sealed, "tr9", `${f} says it's sealed`);
      const bytes = new Uint8Array(typeof o.body === "string" ? Buffer.from(o.body) : o.body);
      assert.deepEqual([...bytes.slice(0, 4)], [0x50, 0x4c, 0x4b, 0x31], `${f} is stored sealed`);
      await assert.rejects(openBytes(env, bytes), `${f}: this service's own key doesn't open it`);
    }
    const stored = (f) => new Uint8Array(store.get(`recordings/${ms}/${screen}/${f}`).body);
    assert.deepEqual(await openBytes(trainerEnv, stored("video.h264")), video);
    assert.deepEqual(JSON.parse(new TextDecoder().decode(await openBytes(trainerEnv, stored("meta.json")))), metaPlain);
    // The inbox entry and the object's numbers stay readable, for the trainer's lists.
    assert.equal(JSON.parse(store.get(`inbox/${ms}/${screen}.json`).body).program, "paint");
    // A malformed key refuses uploads rather than storing them opened.
    env.PROJORD_TRAINER_LOCK_PUBLIC_KEY = "tr9:short";
    assert.equal((await up("20270103-091000-paint", "video.h264", video)).status, 503);
    delete env.PROJORD_TRAINER_LOCK_PUBLIC_KEY;

    // Files stored before sealing began are sealed by the daily run, keeping their upload time and
    // metadata; a file deleted meanwhile stays deleted; the limits leave the rest for the next run.
    const objs = new Map();
    let etag = 0;
    const put = (key, bytes, meta, uploaded = "2027-01-01T00:00:00.000Z") => objs.set(key, { bytes, meta, uploaded, etag: String(++etag) });
    put("recordings/a/s1/video.h264", video, { country: "US" });
    put("recordings/a/s1/meta.json", new TextEncoder().encode('{"program":"Paint"}'), { country: "US", actor_version: "1" });
    put("recordings/a/s2/video.h264", video, { country: "US" });
    put("recordings/a/s3/video.h264", new Uint8Array(10), { sealed: "tr9" });
    const ob = {
      async list({ prefix }) {
        return { objects: [...objs.keys()].filter((k) => k.startsWith(prefix)).sort().map((k) => ({ key: k, size: objs.get(k).bytes.length, customMetadata: objs.get(k).meta })), truncated: false };
      },
      async get(key) {
        const o = objs.get(key);
        if (!o) return null;
        if (key.endsWith("s2/video.h264")) objs.delete(key); // deleted while being sealed
        return { body: new Blob([o.bytes]).stream(), size: o.bytes.length, etag: o.etag, uploaded: new Date(o.uploaded), customMetadata: o.meta, httpMetadata: {} };
      },
      async put(key, body, opts) {
        const was = objs.get(key);
        if (opts.onlyIf && (!was || was.etag !== opts.onlyIf.etagMatches)) return null;
        objs.set(key, { bytes: new Uint8Array(await new Response(body).arrayBuffer()), meta: opts.customMetadata, uploaded: "2030-01-01T00:00:00.000Z", etag: String(++etag) });
        return {};
      },
    };
    const to = { id: "tr9", pub: new Uint8Array(Buffer.from(trainerPublic, "base64")) };
    assert.deepEqual(await sealStored(ob, to, { maxFiles: 1 }), { sealed: 1, bytes: 19, left: true });
    const res = await sealStored(ob, to);
    assert.equal(res.sealed, 1);
    assert.equal(res.left, false);
    assert.ok(!objs.has("recordings/a/s2/video.h264"), "a file deleted meanwhile stays deleted");
    const v = objs.get("recordings/a/s1/video.h264");
    assert.deepEqual(v.meta, { country: "US", sealed: "tr9", uploaded: "2027-01-01T00:00:00.000Z" });
    assert.deepEqual(await openBytes(trainerEnv, v.bytes), video);
    assert.equal(objs.get("recordings/a/s1/meta.json").meta.actor_version, "1");
    assert.deepEqual((await sealStored(ob, to)), { sealed: 0, bytes: 0, left: false }, "nothing twice");
  }

  // Skills aren't served here (Panoram's update path carries them): the old address is a member route.
  store.set("skills/paint/model.bin", { body: "MODEL" });
  r = await req("/v1/skills/paint", "GET");
  assert.equal(r.headers.get("x-panoram-skill-signature"), null);
  assert.notEqual(r.status, 200);
  // Every Panoram this service answers today passes its version check (../shared/version.js).
  const aged = await worker.fetch(Object.assign(new Request("https://x/v1/me", { headers: { "user-agent": "Panoram/0.0.1" } }), { cf: { country: "US" } }), env);
  assert.notEqual(aged.status, 426);

  // The trainer's two tokens: reading takes one, writing the other. (timingSafeEqual is
  // Cloudflare's; Node's stands in.)
  const { timingSafeEqual } = await import("node:crypto");
  crypto.subtle.timingSafeEqual ??= (a, b) => timingSafeEqual(Buffer.from(a), Buffer.from(b));
  const tenv = { PROJORD_TRAINER_READ_SECRET: "r".repeat(40), PROJORD_TRAINER_WRITE_SECRET: "w".repeat(40) };
  const as = (method, t) => new Request("https://x/v1/admin/object?key=skills/a", { method, headers: { authorization: `Bearer ${t}` } });
  assert.equal(await trainerAccess(as("GET", "r".repeat(40)), tenv), "read");
  assert.equal(await trainerAccess(as("PUT", "r".repeat(40)), tenv), null);
  assert.equal(await trainerAccess(as("PUT", "w".repeat(40)), tenv), "write");
  assert.equal(await trainerAccess(as("GET", "w".repeat(40)), tenv), null);
  assert.equal(await trainerAccess(as("GET", ""), { PROJORD_TRAINER_READ_SECRET: "" }), null, "an unset token opens nothing");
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
  assert.equal(await countForTrainer(env, { kind: "conversation", said: [{ answer: "ignored" }] }), false, "nothing for Pano: not counted");
  const before = JSON.parse(store.get("trainer/projord-ai-pending.json") || "{}").uploads || 0;
  assert.equal(await countForTrainer(env, { kind: "conversation", said: [{ answer: "task" }] }), false);
  assert.equal(JSON.parse(store.get("trainer/projord-ai-pending.json")).uploads, before + 1, "something for Pano: counted");
  store.delete("trainer/projord-ai-pending.json");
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

// --- Accounts: each Projord account is one member; banned members can't come back -------------
{
  const k = generateKeyPairSync("ed25519");
  RECEIPT_KEYS.t2 = Buffer.from(k.publicKey.export({ format: "jwk" }).x, "base64url").toString("base64");
  let n = 0;
  const receipt = (install) => {
    n++;
    const r = {
      kind: "training", key_id: "t2", record_id: `00000000-0000-4000-9000-${String(n).padStart(12, "0")}`,
      install_id: install, terms_version: TERMS_VERSION, notice_version: 3, audio_sha256: "b".repeat(64), confirmed_at_ms: Date.now(),
    };
    const text = `panoram-training-v2|${r.key_id}|${r.record_id}|${r.install_id}|${r.terms_version}|${r.notice_version}|${r.audio_sha256}|${r.confirmed_at_ms}`;
    r.signature = sign(null, Buffer.from(text), k.privateKey).toString("base64");
    return r;
  };
  const copy = (i) => `00000000-0000-4000-9000-${String(i).padStart(12, "0")}`.replace("9000-0", "9000-a");
  const store = new Map();
  const BUCKET = {
    async head(key) { return store.has(key) ? { customMetadata: store.get(key).meta } : null; },
    async get(key) { const o = store.get(key); return o ? { json: async () => JSON.parse(o.body) } : null; },
    async put(key, body, opts = {}) { store.set(key, { body, meta: opts.customMetadata }); },
    async delete(keys) { for (const key of [].concat(keys)) store.delete(key); },
    async list({ prefix }) { return { objects: [...store.keys()].filter((key) => key.startsWith(prefix)).map((key) => ({ key })), truncated: false }; },
  };
  // The accounts service: two good tokens and one bound to a session key, anything else refused.
  const CAROL_PROOF = "v1.1700000000000.AAAAAAAAAAAAAAAAAAAAAA.carolkey.carolsig";
  const ACCOUNTS = {
    seen: [],
    async fetch(req) {
      this.seen.push(new URL(req.url).pathname);
      const token = (req.headers.get("authorization") || "").slice(7);
      // Carol's token is bound to her computer's session key: it needs that key's proof, as there.
      if (token === "token-of-carol-bound-000000")
        return req.headers.get("projord-proof") === CAROL_PROOF
          ? Response.json({ id: "33333333-3333-4333-8333-333333333333", email: "x@example.com" })
          : Response.json({ error: "proof_needed" }, { status: 401 });
      const id = { "token-of-alice-0000000000": "11111111-1111-4111-8111-111111111111", "token-of-bob-00000000000000": "22222222-2222-4222-8222-222222222222" }[token];
      return id ? Response.json({ id, email: "x@example.com" }) : Response.json({ error: "signed_out" }, { status: 401 });
    },
  };
  const env = { BUCKET, ACCOUNTS, PROJORD_TESTER_TOKEN_SECRET: "t".repeat(40), PROJORD_TRAINER_WRITE_SECRET: "w".repeat(40), JOIN_LIMIT: { async limit() { return { success: true }; } } };
  const join = (agreement, account_token, account_proof) =>
    worker.fetch(Object.assign(new Request("https://x/v1/join", { method: "POST", body: JSON.stringify({ terms: TERMS_VERSION, agreement, ...(account_token !== undefined ? { account_token } : {}), ...(account_proof !== undefined ? { account_proof } : {}) }) }), { cf: { country: "US" } }), env);

  let r = await join(receipt(copy(1)), "token-of-alice-0000000000");
  assert.equal(r.status, 200);
  const alice = await r.json();
  assert.deepEqual(ACCOUNTS.seen, ["/api/me"], "the account is asked of the accounts service");
  const aliceKey = await accountKey("11111111-1111-4111-8111-111111111111");
  assert.equal(JSON.parse(store.get(`testers/${alice.tester}.json`).body).account, aliceKey);
  assert.ok(![...store.values()].some((o) => String(o.body).includes("11111111-1111")), "only the account's hash is stored");
  // The same account from another copy (or a script making copies) is the same member.
  r = await join(receipt(copy(2)), "token-of-alice-0000000000");
  assert.deepEqual([(await r.json()).tester, r.status], [alice.tester, 200]);
  assert.ok(!store.has(`installs/${copy(1)}.json`) && store.has(`installs/${copy(2)}.json`), "the account's one copy is the last that joined");
  // A token the accounts service doesn't accept is refused, not taken as the legacy path.
  assert.equal((await join(receipt(copy(3)), "forged-token-0000000000000")).status, 403);
  assert.equal((await join(receipt(copy(3)), 42)).status, 403);
  // A token bound to a session key joins only with that key's proof, which goes to the accounts service.
  assert.equal((await join(receipt(copy(7)), "token-of-carol-bound-000000")).status, 403, "a copied bound token, no proof");
  assert.equal((await join(receipt(copy(7)), "token-of-carol-bound-000000", "v1.1700000000000.AAAAAAAAAAAAAAAAAAAAAA.carolkey.forged")).status, 403, "a wrong proof");
  assert.equal((await join(receipt(copy(7)), "token-of-carol-bound-000000", "v1.1.x.y.z\nhost: evil")).status, 403, "a malformed proof isn't sent on");
  assert.equal((await join(receipt(copy(7)), "token-of-carol-bound-000000", CAROL_PROOF)).status, 200, "with its proof");
  // Another account on a copy that was Alice's is a new member.
  r = await join(receipt(copy(2)), "token-of-bob-00000000000000");
  const bob = await r.json();
  assert.ok(r.status === 200 && bob.tester !== alice.tester);

  // A legacy member is tied to the account when it agrees to new terms with one.
  r = await join(receipt(copy(4)));
  const old = await r.json();
  assert.equal(JSON.parse(store.get(`testers/${old.tester}.json`).body).account, undefined);
  const terms = (token, agreement, account_token) =>
    worker.fetch(Object.assign(new Request("https://x/v1/terms", { method: "POST", body: JSON.stringify({ terms: TERMS_VERSION, agreement, account_token }), headers: { authorization: `Bearer ${token}` } }), { cf: { country: "US" } }), env);
  assert.equal((await terms(old.token, receipt(copy(4)), "token-of-alice-0000000000")).status, 200, "Alice has a member: not tied, still agreed");
  assert.equal(JSON.parse(store.get(`testers/${old.tester}.json`).body).account, undefined);
  // Bob's member agreeing from Alice's account is refused.
  assert.equal((await terms(bob.token, receipt(copy(2)), "token-of-alice-0000000000")).status, 403);

  // Banning: only with the trainer's write token; the member leaves and can't join again.
  const ban = (body, token = "w".repeat(40)) =>
    worker.fetch(new Request("https://x/v1/admin/ban", { method: "POST", body: JSON.stringify(body), headers: { authorization: `Bearer ${token}` } }), env);
  store.set(`recordings/${alice.tester}/20261230-120000-paint/meta.json`, { body: "{}" });
  assert.equal((await ban({ member: alice.tester, reason: "x" }, "r".repeat(40))).status, 404);
  assert.equal((await ban({ member: alice.tester })).status, 400, "a reason is needed");
  r = await ban({ member: alice.tester, reason: "forged recordings" });
  assert.deepEqual(await r.json(), { banned: true, account: true });
  assert.ok(!store.has(`testers/${alice.tester}.json`) && ![...store.keys()].some((k) => k.startsWith(`recordings/${alice.tester}/`)));
  assert.ok(!store.has(`accounts/${aliceKey}.json`) && store.has(`banned/accounts/${aliceKey}.json`));
  assert.equal((await join(receipt(copy(5)), "token-of-alice-0000000000")).status, 403, "the account");
  assert.equal((await join(receipt(copy(2)))).status, 403, "the copy, on the legacy path");

  // The legacy path makes at most LEGACY_JOINS_PER_DAY new members a day; accounts aren't held to it.
  const day = new Date().toISOString().slice(0, 10);
  store.set(`joins/legacy-${day}.json`, { body: JSON.stringify({ joins: LEGACY_JOINS_PER_DAY }) });
  assert.equal((await join(receipt(copy(6)))).status, 429);
  assert.equal((await join(receipt(copy(6)), "token-of-bob-00000000000000")).status, 200);
}

console.log("tester checks pass");
