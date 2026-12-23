// Opening files Panoram sealed for Projord (Panoram's src/lock.rs, which describes the format):
// an ephemeral X25519 key, HKDF-SHA256, then AES-256-GCM in 64 KiB chunks. Shared by the tester and
// agreement services; each opens a file as it arrives, so what's stored is what Panoram recorded.
//
// The private keys are worker secrets, one per key id: PROJORD_LOCK_KEY_P1 for "p1" (base64, the 32-byte
// X25519 private key). Keep an old key while copies of Panoram that seal to it are still in use.
// Make a key pair with make-lock-key.mjs (next to this file).
//
//   isSealed(firstBytes)            true when the bytes start a file sealed for Projord
//   openBytes(env, bytes)           the opened bytes (small files, such as meta.json)
//   openStream(env, stream, size)   { body, size }: a stream of the opened bytes and its length,
//                                   for large files; it errors if anything was changed or cut short
//
// Each throws (or the stream errors) on a changed, cut-short or unknown file.
//
// Sealing again, to the trainer (Training Program files are stored sealed, so only Projord's trainer
// can open them, not the storage provider or this service): the same format, to a public key given
// as "<id>:<base64>" (the tester's PROJORD_TRAINER_LOCK_PUBLIC_KEY var). Its private half is only
// the trainer's (projord-ai/training/pano_train/lock.py opens it).
//
//   trainerKey(env)                 { id, pub } from PROJORD_TRAINER_LOCK_PUBLIC_KEY, or null unset
//   publicKey(env, name)            { id, pub } from the var `name`, or null unset
//   sealBytes(to, bytes)            the sealed bytes
//   sealStream(to, stream, size)    { body, size }: a stream of `size` opened bytes, sealed, and
//                                   the sealed length (so R2 can store it as it streams)
//   sealedSize(size, id)            the sealed length of `size` bytes

import { envFirst } from "./env.js";

const MAGIC = [0x50, 0x4c, 0x4b, 0x31]; // "PLK1"
const KIND_PROJORD = 1;
const CHUNK = 64 * 1024;
const TAG = 16;
const INFO = new TextEncoder().encode("panoram-lock-v1");
// A PKCS#8 wrapper for a raw X25519 private key.
const PKCS8_X25519 = Uint8Array.from([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x6e, 0x04, 0x22, 0x04, 0x20]);

const unb64 = (s) => Uint8Array.from(atob(String(s).trim()), (c) => c.charCodeAt(0));
const unb64url = (s) => unb64(s.replace(/-/g, "+").replace(/_/g, "/") + "===".slice((s.length + 3) % 4));
const concat = (...parts) => {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let i = 0;
  for (const p of parts) {
    out.set(p, i);
    i += p.length;
  }
  return out;
};

/** Whether these first bytes start a file sealed for Projord. */
export function isSealed(first) {
  const b = first instanceof Uint8Array ? first : new Uint8Array(first);
  return b.length >= 5 && MAGIC.every((m, i) => b[i] === m) && b[4] === KIND_PROJORD;
}

/** The header's length, if `b` holds all of it, else 0. */
function headerLength(b) {
  if (b.length < 6) return 0;
  const n = 6 + b[5] + 32 + 4;
  return b.length >= n ? n : 0;
}

/** The AES key for a sealed file, from its header. */
async function keyFor(env, header) {
  if (!isSealed(header)) throw new Error("not sealed for Projord");
  const idLen = header[5];
  const id = new TextDecoder().decode(header.slice(6, 6 + idLen));
  if (!/^[a-z0-9]{1,32}$/.test(id)) throw new Error("bad key id");
  const eph = header.slice(6 + idLen, 6 + idLen + 32);
  const chunk = new DataView(header.buffer, header.byteOffset + 6 + idLen + 32, 4).getUint32(0);
  if (chunk !== CHUNK) throw new Error("unknown chunk size");
  const secret = envFirst(env, `PROJORD_LOCK_KEY_${id.toUpperCase()}`, `LOCK_KEY_${id.toUpperCase()}`);
  if (!secret) throw new Error(`no private key for ${id}`);
  const raw = unb64(secret);
  if (raw.length !== 32) throw new Error(`PROJORD_LOCK_KEY_${id.toUpperCase()} isn't 32 bytes`);
  const priv = await crypto.subtle.importKey("pkcs8", concat(PKCS8_X25519, raw), { name: "X25519" }, true, ["deriveBits"]);
  const pub = unb64url((await crypto.subtle.exportKey("jwk", priv)).x);
  const ephKey = await crypto.subtle.importKey("raw", eph, { name: "X25519" }, false, []);
  const shared = new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: ephKey }, priv, 256));
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: concat(eph, pub), info: concat(INFO, header) },
    ikm,
    { name: "AES-GCM", length: 256 },
    false,
    ["decrypt"],
  );
}

function nonce(counter, last) {
  const n = new Uint8Array(12);
  new DataView(n.buffer).setUint32(7, counter);
  n[11] = last ? 1 : 0;
  return n;
}

async function openChunk(key, counter, last, sealed) {
  try {
    return new Uint8Array(await crypto.subtle.decrypt({ name: "AES-GCM", iv: nonce(counter, last), tagLength: 128 }, key, sealed));
  } catch {
    throw new Error("sealed file changed, cut short or the wrong key");
  }
}

/** The opened length of a sealed file of `size` bytes whose header is `headerLen` long. */
export function openedSize(size, headerLen) {
  const body = size - headerLen;
  const chunks = Math.floor(body / (CHUNK + TAG)) + 1;
  const last = body - (chunks - 1) * (CHUNK + TAG);
  if (body < TAG || last < TAG) throw new Error("sealed file cut short");
  return body - chunks * TAG;
}

/** Opens a whole sealed file held in memory. */
export async function openBytes(env, bytes) {
  const b = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  const h = headerLength(b);
  if (!h) throw new Error("sealed file cut short");
  const key = await keyFor(env, b.slice(0, h));
  const out = new Uint8Array(openedSize(b.length, h));
  let at = h;
  let o = 0;
  for (let counter = 0; ; counter++) {
    const end = Math.min(at + CHUNK + TAG, b.length);
    const last = end - at < CHUNK + TAG;
    const plain = await openChunk(key, counter, last, b.slice(at, end));
    out.set(plain, o);
    o += plain.length;
    at = end;
    if (last) break;
  }
  return out;
}

/**
 * Opens a sealed file as it streams in. `size` is its length (the request's content-length):
 * the result's `size` is the opened length, so it can be stored as it streams. The stream errors on
 * any change, and when the file is shorter or longer than `size`.
 */
export async function openStream(env, stream, size) {
  const reader = stream.getReader();
  let buf = new Uint8Array(0);
  let ended = false;
  const fill = async (n) => {
    while (buf.length < n && !ended) {
      const { value, done } = await reader.read();
      if (done) ended = true;
      else buf = concat(buf, value instanceof Uint8Array ? value : new Uint8Array(value));
    }
  };
  await fill(6);
  if (buf.length >= 6) await fill(6 + buf[5] + 36);
  const h = headerLength(buf);
  if (!h) throw new Error("sealed file cut short");
  const key = await keyFor(env, buf.slice(0, h));
  const total = openedSize(size, h);
  buf = buf.slice(h);
  let counter = 0;
  let finished = false;
  const body = new ReadableStream({
    async pull(controller) {
      try {
        if (finished) return controller.close();
        await fill(CHUNK + TAG);
        const last = buf.length < CHUNK + TAG;
        const sealed = buf.slice(0, CHUNK + TAG);
        buf = buf.slice(sealed.length);
        const plain = await openChunk(key, counter++, last, sealed);
        if (plain.length) controller.enqueue(plain);
        if (last) {
          await fill(1);
          if (buf.length) throw new Error("sealed file has extra bytes");
          finished = true;
          controller.close();
        }
      } catch (e) {
        reader.cancel().catch(() => {});
        controller.error(e);
      }
    },
    cancel(reason) {
      return reader.cancel(reason);
    },
  });
  return { body, size: total };
}

// ── Sealing ────────────────────────────────────────────────────────────────

/** The trainer's public key from PROJORD_TRAINER_LOCK_PUBLIC_KEY ("<id>:<base64>"), or null when
 * it isn't set. Throws when it's set but malformed, so a typo never stores files unsealed. */
export function trainerKey(env) {
  return publicKey(env, "PROJORD_TRAINER_LOCK_PUBLIC_KEY");
}

/** A public key to seal to, from the var `name` ("<id>:<base64>"), or null when it isn't set.
 * Throws when it's set but malformed, so a typo never stores files unsealed. */
export function publicKey(env, name) {
  const v = String(env?.[name] || "").trim();
  if (!v) return null;
  const m = /^([a-z0-9]{1,32}):([A-Za-z0-9+/=]{43,44})$/.exec(v);
  if (!m) throw new Error(`${name} isn't <id>:<base64>`);
  const pub = unb64(m[2]);
  if (pub.length !== 32) throw new Error(`${name} isn't 32 bytes`);
  return { id: m[1], pub };
}

/** The sealed length of `size` opened bytes under key id `id`. */
export function sealedSize(size, id) {
  const chunks = Math.floor(size / CHUNK) + 1; // the last chunk is always shorter than a full one
  return 6 + new TextEncoder().encode(id).length + 32 + 4 + size + chunks * TAG;
}

/** A new header and its AES key, for sealing to `to` ({ id, pub }). */
async function sealKey(to) {
  const idBytes = new TextEncoder().encode(to.id);
  const eph = await crypto.subtle.generateKey({ name: "X25519" }, true, ["deriveBits"]);
  const ephPub = new Uint8Array(await crypto.subtle.exportKey("raw", eph.publicKey));
  const size = new Uint8Array(4);
  new DataView(size.buffer).setUint32(0, CHUNK);
  const header = concat(Uint8Array.from(MAGIC), Uint8Array.of(KIND_PROJORD, idBytes.length), idBytes, ephPub, size);
  const peer = await crypto.subtle.importKey("raw", to.pub, { name: "X25519" }, false, []);
  const shared = new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: peer }, eph.privateKey, 256));
  const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: concat(ephPub, to.pub), info: concat(INFO, header) },
    ikm,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt"],
  );
  return { header, key };
}

const sealChunk = async (key, counter, last, plain) =>
  new Uint8Array(await crypto.subtle.encrypt({ name: "AES-GCM", iv: nonce(counter, last), tagLength: 128 }, key, plain));

/** Seals bytes held in memory to `to` ({ id, pub }). */
export async function sealBytes(to, bytes) {
  const b = bytes instanceof Uint8Array ? bytes : typeof bytes === "string" ? new TextEncoder().encode(bytes) : new Uint8Array(bytes);
  const { header, key } = await sealKey(to);
  const parts = [header];
  for (let at = 0, counter = 0; ; at += CHUNK, counter++) {
    const piece = b.slice(at, at + CHUNK);
    const last = piece.length < CHUNK;
    parts.push(await sealChunk(key, counter, last, piece));
    if (last) break;
  }
  return concat(...parts);
}

/** Seals a stream of exactly `size` bytes to `to` as it flows. The result's stream errors if the
 * input is shorter or longer than `size`. */
export async function sealStream(to, stream, size) {
  const { header, key } = await sealKey(to);
  const reader = stream.getReader();
  let buf = new Uint8Array(0);
  let seen = 0;
  let ended = false;
  let counter = 0;
  let started = false;
  const fill = async (n) => {
    while (buf.length < n && !ended) {
      const { value, done } = await reader.read();
      if (done) ended = true;
      else {
        const v = value instanceof Uint8Array ? value : new Uint8Array(value);
        seen += v.length;
        buf = concat(buf, v);
      }
    }
  };
  const body = new ReadableStream({
    async pull(controller) {
      try {
        if (!started) {
          started = true;
          controller.enqueue(header);
        }
        await fill(CHUNK);
        if (seen > size) throw new Error("longer than its size");
        const last = buf.length < CHUNK;
        if (last && seen !== size) throw new Error("shorter than its size");
        const piece = buf.slice(0, CHUNK);
        buf = buf.slice(piece.length);
        controller.enqueue(await sealChunk(key, counter++, last, piece));
        if (last) controller.close();
      } catch (e) {
        reader.cancel().catch(() => {});
        controller.error(e);
      }
    },
    cancel(reason) {
      return reader.cancel(reason);
    },
  });
  return { body, size: sealedSize(size, to.id) };
}
