// node cloud/shared/version.test.mjs: a Panoram older than a server's minimum gets 426 with
// { update: true }; a newer one, or a request that names no version, is let through.
import assert from "node:assert/strict";
import { panoramVersion, tooOld } from "./version.js";

const ask = (ua) => new Request("https://x/v1/me", { headers: ua == null ? {} : { "user-agent": ua } });

assert.deepEqual(panoramVersion("Panoram/0.5.11"), [0, 5, 11]);
assert.deepEqual(panoramVersion("Panoram/1.2.3-beta"), [1, 2, 3]);
for (const none of [null, "", "Panoram", "Panoram-models", "Mozilla/5.0", "Panoram/1.2", "NotPanoram/1.2.3", "Panoram/1.2.3x"]) {
  assert.equal(panoramVersion(none), null, String(none));
}

const old = tooOld(ask("Panoram/0.5.9"), "0.5.10");
assert.equal(old.status, 426);
assert.deepEqual(await old.json(), { update: true });
assert.equal(tooOld(ask("Panoram/0.5.10"), "0.5.10"), null, "the minimum itself is let through");
assert.equal(tooOld(ask("Panoram/0.6.0"), "0.5.10"), null);
assert.equal(tooOld(ask("Panoram/0.4.99"), "0.5.0").status, 426, "compared as numbers, not text");
assert.equal(tooOld(ask("Panoram/0.5.2"), "0.5.10").status, 426, "compared as numbers, not text");
assert.equal(tooOld(ask(null), "9.9.9"), null, "no version: let through");
assert.equal(tooOld(ask("Panoram"), "9.9.9"), null, "no version: let through");
assert.equal(tooOld(ask("Panoram/0.1.0"), ""), null, "no minimum: nothing refused");
console.log("version: ok");
