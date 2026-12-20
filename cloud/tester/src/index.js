// Panoram Training Program service: members join, upload recordings as soon as each is finished,
// and can delete one recording or leave (which deletes every recording they sent). Also serves
// trained skills for Panoram to download, and gives the trainer (training/) its work.
//
//   POST   /v1/join                      join -> { tester, token }
//   GET    /v1/me                        still allowed here? how much sent today
//   PUT    /v1/upload/<session>/<file>   one file of one recording (video.h264, detail.h264 if any, frames.jsonl, then meta.json)
//   DELETE /v1/recording/<session>       delete one recording the member sent
//   DELETE /v1/me                        leave: delete the member and every recording they sent
//   GET    /v1/skills/<program>          a trained skill, when there is one (HEAD to check for updates)
//
// When a recording's meta.json arrives the recording is complete: it's checked for quality (junk
// is deleted at once) and put in the trainer's inbox (inbox/<member>/<session>.json).
//
// Trainer only, with the ADMIN_SECRET as its bearer token:
//   GET    /v1/admin/list?prefix=&cursor=   list objects
//   GET    /v1/admin/object?key=            read one
//   PUT    /v1/admin/object?key=            write one (models/, skills/ and trainer/ only)
//   DELETE /v1/admin/object?key=            delete one (recordings/ and inbox/ only)
//
// Models (models/, skills/) are kept apart from recordings: deleting recordings never touches them.
// The bucket is private: nothing in it is reachable except through these routes, and members'
// recordings can only be written, never read back, through the member routes.

// EU, EEA, UK and Switzerland: their data rules would make the recordings worse, so testing isn't
// offered there. T1 is Tor and XX unknown: where the tester is can't be told.
const BLOCKED = new Set([
  "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU",
  "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "IS", "LI", "NO", "GB", "CH", "T1", "XX",
]);
const FILES = new Set(["video.h264", "detail.h264", "frames.jsonl", "meta.json"]);
const SESSION = /^\d{8}-\d{6}-[a-z0-9-]{1,48}$/;
const MAX_FILE = 64 * 1024 * 1024;
const MAX_DAY = 3 * 1024 * 1024 * 1024;
const TERMS_VERSION = 2;
// The agreement service's public key (RECEIPT_KEY in Panoram's agreement.rs): joining by voice
// comes with its signed receipt, checked here.
const RECEIPT_KEY = "NSsL6SPxyCwkUMBT1kejihaYdAoRSTgkTgHzXsYaiwE=";

/** Whether `r` is the agreement service's receipt for joining under the current terms. */
async function joiningReceiptOk(r) {
  if (!r || typeof r !== "object" || r.kind !== "training" || r.terms_version !== TERMS_VERSION) return false;
  const text = `panoram-training-v1|${r.record_id}|${r.install_id}|${r.terms_version}|${r.notice_version}|${r.audio_sha256}|${r.confirmed_at_ms}`;
  try {
    const raw = Uint8Array.from(atob(RECEIPT_KEY), (c) => c.charCodeAt(0));
    const sig = Uint8Array.from(atob(String(r.signature || "")), (c) => c.charCodeAt(0));
    const key = await crypto.subtle.importKey("raw", raw, { name: "Ed25519" }, false, ["verify"]);
    return await crypto.subtle.verify({ name: "Ed25519" }, key, sig, enc.encode(text));
  } catch {
    return false;
  }
}

const json = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const fail = (status, error) => json({ error }, status);

const enc = new TextEncoder();
const b64url = (buf) =>
  btoa(String.fromCharCode(...new Uint8Array(buf))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const unb64url = (s) => Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));

async function key(env) {
  return crypto.subtle.importKey("raw", enc.encode(env.TOKEN_SECRET), { name: "HMAC", hash: "SHA-256" }, false, [
    "sign",
    "verify",
  ]);
}

async function sign(env, id) {
  return `${id}.${b64url(await crypto.subtle.sign("HMAC", await key(env), enc.encode(id)))}`;
}

/** The tester id from a valid token, else null. */
async function tester(request, env) {
  const m = /^Bearer ([0-9a-f-]{36})\.([A-Za-z0-9_-]+)$/.exec(request.headers.get("authorization") || "");
  if (!m) return null;
  let sig;
  try {
    sig = unb64url(m[2]);
  } catch {
    return null;
  }
  const ok = await crypto.subtle.verify("HMAC", await key(env), sig, enc.encode(m[1]));
  if (!ok) return null;
  // Someone who left has no record any more: their old token is dead too.
  return (await env.BUCKET.head(`testers/${m[1]}.json`)) ? m[1] : null;
}

const country = (request) => (request.cf && request.cf.country) || "XX";
const today = () => new Date().toISOString().slice(0, 10);

async function sentToday(env, id) {
  const o = await env.BUCKET.get(`usage/${id}/${today()}.json`);
  return o ? (await o.json()).bytes || 0 : 0;
}

async function deletePrefix(env, prefix) {
  let cursor;
  do {
    const list = await env.BUCKET.list({ prefix, cursor });
    const keys = list.objects.map((o) => o.key);
    if (keys.length) await env.BUCKET.delete(keys);
    cursor = list.truncated ? list.cursor : undefined;
  } while (cursor);
}

/** A folder- and URL-safe name, the same as Panoram's. */
const slug = (s) =>
  String(s || "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 40)
    .replace(/-+$/, "") || "app";

/**
 * Why a finished recording can't teach anything, or null if it's worth keeping. Uses the numbers
 * Panoram measured while recording (meta.quality); older recordings without them are kept.
 */
function junk(meta) {
  const q = meta.quality || {};
  const n = (v) => (typeof v === "number" && Number.isFinite(v) ? v : null);
  if ((n(meta.seconds_recorded) ?? 0) < 20) return "shorter than 20 seconds";
  if ((n(meta.fps_kept) ?? 20) < 4) return "fewer than 4 frames a second";
  if ((n(q.input_share) ?? 1) < 0.03) return "almost no keys or mouse";
  if ((n(q.changing_share) ?? 1) < 0.03) return "the picture hardly changes";
  return null;
}

/** The trainer's bearer token is right (compared in constant time). */
async function admin(request, env) {
  if (!env.ADMIN_SECRET) return false;
  const got = enc.encode((request.headers.get("authorization") || "").replace(/^Bearer /, ""));
  const want = enc.encode(env.ADMIN_SECRET);
  const a = await crypto.subtle.digest("SHA-256", got);
  const b = await crypto.subtle.digest("SHA-256", want);
  return crypto.subtle.timingSafeEqual(a, b);
}

async function adminRoute(request, env, url, op) {
  const key = url.searchParams.get("key") || "";
  if (key.includes("..") || key.startsWith("/")) return fail(400, "bad key");
  if (op === "list" && request.method === "GET") {
    const list = await env.BUCKET.list({
      prefix: url.searchParams.get("prefix") || "",
      cursor: url.searchParams.get("cursor") || undefined,
      limit: 1000,
    });
    return json({
      objects: list.objects.map((o) => ({ key: o.key, size: o.size, uploaded: o.uploaded })),
      cursor: list.truncated ? list.cursor : null,
    });
  }
  if (op !== "object" || !key) return fail(404, "not found");
  if (request.method === "GET") {
    const o = await env.BUCKET.get(key);
    return o ? new Response(o.body, { headers: { "content-length": String(o.size) } }) : fail(404, "no such object");
  }
  if (request.method === "PUT") {
    if (!/^(models|skills|trainer)\//.test(key)) return fail(403, "the trainer only writes models, skills and its own state");
    await env.BUCKET.put(key, request.body);
    return json({ stored: true });
  }
  if (request.method === "DELETE") {
    if (!/^(recordings|inbox)\//.test(key)) return fail(403, "the trainer only deletes recordings");
    await env.BUCKET.delete(key);
    return json({ deleted: true });
  }
  return fail(404, "not found");
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const parts = url.pathname.split("/").filter(Boolean);
    if (parts[0] !== "v1") return fail(404, "not found");
    const where = country(request);

    if (parts[1] === "admin" && parts.length === 3) {
      if (!(await admin(request, env))) return fail(404, "not found");
      return adminRoute(request, env, url, parts[2]);
    }

    if (parts[1] === "join" && request.method === "POST" && parts.length === 2) {
      let body;
      try {
        body = await request.json();
      } catch {
        return fail(400, "bad request");
      }
      if (body.adult !== true) return fail(403, "Testers must be 18 or older.");
      if (body.region_ok !== true || BLOCKED.has(where))
        return fail(451, "Testing isn't offered in the EU, UK or Switzerland, or when your location can't be told (Tor).");
      if (body.terms !== TERMS_VERSION) return fail(409, "Please update Panoram to accept the current tester terms.");
      // Joined by voice: the receipt must check out. (Older copies join from the window without
      // one; once they're gone, require it.)
      const agreed = body.agreement != null;
      if (agreed && !(await joiningReceiptOk(body.agreement)))
        return fail(403, "Projord couldn't confirm your agreement to the Training Program Terms.");
      const id = crypto.randomUUID();
      const record = {
        joined: new Date().toISOString(),
        country: where,
        terms: TERMS_VERSION,
        app_version: String(body.app_version || "").slice(0, 32),
        ...(agreed ? { agreement: { record_id: body.agreement.record_id, install_id: body.agreement.install_id } } : {}),
      };
      await env.BUCKET.put(`testers/${id}.json`, JSON.stringify(record), {
        httpMetadata: { contentType: "application/json" },
      });
      return json({ tester: id, token: await sign(env, id) });
    }

    if (parts[1] === "skills" && parts.length === 3 && (request.method === "GET" || request.method === "HEAD")) {
      if (!/^[a-z0-9-]{1,64}$/.test(parts[2])) return fail(404, "no skill");
      const k = `skills/${parts[2]}/model.bin`;
      const etag = request.headers.get("if-none-match");
      const o = request.method === "HEAD" ? await env.BUCKET.head(k) : await env.BUCKET.get(k);
      if (!o) return fail(404, "no skill");
      const headers = { etag: o.httpEtag, "content-length": String(o.size), "cache-control": "no-cache" };
      if (etag && etag === o.httpEtag) return new Response(null, { status: 304, headers });
      return new Response(request.method === "HEAD" ? null : o.body, { headers });
    }

    const id = await tester(request, env);
    if (!id) return fail(401, "Not a tester (or you left).");

    if (parts[1] === "me" && parts.length === 2) {
      if (request.method === "GET")
        return json({ allowed_here: !BLOCKED.has(where), sent_today: await sentToday(env, id), max_day: MAX_DAY });
      if (request.method === "DELETE") {
        await deletePrefix(env, `recordings/${id}/`);
        await deletePrefix(env, `inbox/${id}/`);
        await deletePrefix(env, `usage/${id}/`);
        await env.BUCKET.delete(`testers/${id}.json`);
        return json({ deleted: true });
      }
    }

    if (parts[1] === "recording" && request.method === "DELETE" && parts.length === 3) {
      const session = parts[2];
      if (!SESSION.test(session)) return fail(400, "bad name");
      await deletePrefix(env, `recordings/${id}/${session}/`);
      await env.BUCKET.delete(`inbox/${id}/${session}.json`);
      return json({ deleted: true });
    }

    if (parts[1] === "upload" && request.method === "PUT" && parts.length === 4) {
      const [, , session, file] = parts;
      if (!SESSION.test(session) || !FILES.has(file)) return fail(400, "bad name");
      if (BLOCKED.has(where)) return fail(451, "Uploads aren't accepted from the EU, UK or Switzerland.");
      const size = Number(request.headers.get("content-length"));
      if (!Number.isFinite(size) || size <= 0) return fail(411, "size needed");
      if (size > MAX_FILE) return fail(413, "file too large");
      const sent = await sentToday(env, id);
      if (sent + size > MAX_DAY) return fail(429, "Today's upload limit is reached; the rest goes tomorrow.");
      let body = request.body;
      let meta = null;
      if (file === "meta.json") {
        const text = await request.text();
        try {
          meta = JSON.parse(text);
        } catch {
          return fail(400, "meta.json isn't JSON");
        }
        body = text;
      }
      await env.BUCKET.put(`usage/${id}/${today()}.json`, JSON.stringify({ bytes: sent + size }));
      if (meta) {
        // The recording is complete: junk is deleted now, the rest goes to the trainer.
        const why = junk(meta);
        if (why) {
          await deletePrefix(env, `recordings/${id}/${session}/`);
          return json({ stored: true, kept: false, reason: why });
        }
      }
      await env.BUCKET.put(`recordings/${id}/${session}/${file}`, body, {
        customMetadata: { country: where },
      });
      if (meta) {
        const entry = {
          tester: id,
          session,
          program: slug(meta.program),
          seconds: Number(meta.seconds_recorded) || 0,
          arrived: new Date().toISOString(),
        };
        await env.BUCKET.put(`inbox/${id}/${session}.json`, JSON.stringify(entry));
      }
      return json({ stored: true, kept: true });
    }

    return fail(404, "not found");
  },
};
