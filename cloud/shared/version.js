// Refuses copies of Panoram too old for a Projord server. Every request Panoram sends to Projord's
// servers says its version (`User-Agent: Panoram/<version>`, src/net.rs). Below the server's
// minimum, the answer is 426 (Upgrade Required) with { "update": true }, and Panoram checks for
// an update at once. A request that names no version (a browser, another service, a copy of
// Panoram from before every request said it) is let through.
//
// Each server passes its own minimum: the oldest Panoram whose requests its code still answers
// correctly. Raise it in the same deploy that drops what older copies need.
//
// Word-for-word copies: panoram-server cloud/shared/version.js and projord-accounts
// worker/version.js; in Python, projord-ai cloud/projord-model/panoram_version.py.

const VERSION = /^Panoram\/(\d+)\.(\d+)\.(\d+)(?:[-+.\s]|$)/;

/** The Panoram version a User-Agent names, as [major, minor, patch], or null when it names none. */
export function panoramVersion(userAgent) {
  const m = VERSION.exec(String(userAgent ?? "").trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

/** Whether version `a` ([major, minor, patch]) is older than "x.y.z" `b`. */
function older(a, b) {
  const want = String(b).split(".").map((n) => Number(n) || 0);
  for (let i = 0; i < 3; i++) {
    if (a[i] !== (want[i] ?? 0)) return a[i] < (want[i] ?? 0);
  }
  return false;
}

/** The 426 answer for a request from a Panoram older than `minimum` ("x.y.z"), else null. */
export function tooOld(request, minimum) {
  const v = panoramVersion(request.headers.get("user-agent"));
  if (!v || !minimum || !older(v, minimum)) return null;
  return new Response(JSON.stringify({ update: true }), {
    status: 426,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
}
