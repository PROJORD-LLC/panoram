// Opening data Panoram locked to Projord's public key (src/lock.rs in the panoram repo): a
// one-time X25519 key agreed with Projord's, HKDF-SHA256 (salt = one-time public key || Projord's
// public key, info = "projord-lock-v1|<key id>"), then AES-256-GCM with the caller's associated
// data. Locked: base64 of one-time public key (32 bytes) || nonce (12) || ciphertext and tag.
//
// Keys: the secret AUDIO_KEYS, JSON mapping each key id to its X25519 private key as JWK
// ({"kty":"OKP","crv":"X25519","d":...,"x":...}). Keep a retired key there while copies of Panoram
// that lock to it may still send.
//
// Making Projord's key at launch (the owner, once, on a trusted computer):
//   node -e 'const c=require("crypto");const k=c.generateKeyPairSync("x25519").privateKey.export({format:"jwk"});
//            console.log(JSON.stringify({p1:k}));console.log("public:",Buffer.from(k.x,"base64url").toString("base64"))'
//   Put the JSON line in each service that opens locked data: npx wrangler secret put AUDIO_KEYS
//   (paste it; never save it in a file in the repo). Put the public line in src/lock.rs
//   PUBLIC_KEYS as "p1", set KEY_ID to "p1", and remove "dev-1".

const fromB64 = (s) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));
const B64 = /^[A-Za-z0-9+/]*={0,2}$/;
const enc = new TextEncoder();

/** The key ids `keysJson` (the AUDIO_KEYS secret) can open. */
export function keyIds(keysJson) {
  try {
    return Object.keys(JSON.parse(keysJson || "{}"));
  } catch {
    return [];
  }
}

/**
 * Opens `locked` (base64) with key `kid` from `keysJson`, checking it against `aad` (a string).
 * Returns the plain bytes, or null if the key id is unknown, the data is malformed, or it was
 * changed or locked to another key or context. `maxPlain` caps the size before any work.
 */
export async function open(locked, kid, aad, keysJson, maxPlain) {
  if (typeof locked !== "string" || typeof kid !== "string" || !B64.test(locked) || locked.length % 4 !== 0) return null;
  if (locked.length > Math.ceil((maxPlain + 60) / 3) * 4) return null;
  let jwk;
  try {
    jwk = JSON.parse(keysJson || "{}")[kid];
  } catch {
    return null;
  }
  if (!jwk || typeof jwk !== "object" || !Object.hasOwn(JSON.parse(keysJson), kid)) return null;
  let bytes;
  try {
    bytes = fromB64(locked);
  } catch {
    return null;
  }
  if (bytes.length <= 32 + 12 + 16) return null;
  try {
    const priv = await crypto.subtle.importKey("jwk", jwk, { name: "X25519" }, false, ["deriveBits"]);
    const mine = bytes.slice(0, 32);
    const theirs = await crypto.subtle.importKey("raw", mine, { name: "X25519" }, true, []);
    const shared = await crypto.subtle.deriveBits({ name: "X25519", public: theirs }, priv, 256);
    const projordPub = Uint8Array.from(atob(jwk.x.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (jwk.x.length % 4)) % 4)), (c) => c.charCodeAt(0));
    const salt = new Uint8Array(64);
    salt.set(mine, 0);
    salt.set(projordPub, 32);
    const ikm = await crypto.subtle.importKey("raw", shared, "HKDF", false, ["deriveKey"]);
    const key = await crypto.subtle.deriveKey(
      { name: "HKDF", hash: "SHA-256", salt, info: enc.encode(`projord-lock-v1|${kid}`) },
      ikm,
      { name: "AES-GCM", length: 256 },
      false,
      ["decrypt"],
    );
    const plain = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: bytes.slice(32, 44), additionalData: enc.encode(aad) },
      key,
      bytes.slice(44),
    );
    return new Uint8Array(plain);
  } catch {
    return null;
  }
}
