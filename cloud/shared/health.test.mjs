// node cloud/shared/health.test.mjs: /health's answer, and that only the shared secret sees why.
import assert from "node:assert/strict";
import { healthAnswer, missingKey, sameSecret } from "./health.js";

const env = { PROJORD_HEALTH_SECRET: "s3cret-value", A: "x" };
const ask = (auth) => new Request("https://x/health", { headers: auth ? { authorization: auth } : {} });
const read = async (auth, check, e = env) => (await healthAnswer(ask(auth), e, check)).json();

const broken = async () => ({ ok: false, reason: "key", detail: "PROJORD_X is missing", since: 5 });
// Without the secret, or with a wrong one, only whether it works.
assert.deepEqual(await read(null, broken), { ok: false });
assert.deepEqual(await read("Bearer wrong", broken), { ok: false });
assert.deepEqual(await read("Bearer s3cret-valu", broken), { ok: false });
assert.deepEqual(await read("s3cret-value", broken), { ok: false }, "only as a Bearer token");
assert.deepEqual(await read("Bearer s3cret-value", broken, {}), { ok: false }, "a Worker without the secret tells no one");
// With it, why.
assert.deepEqual(await read("Bearer s3cret-value", broken), { ok: false, reason: "key", detail: "PROJORD_X is missing", since: 5 });

// A reason off the list is dropped; addresses never leave; a provider is named only for provider.
const odd = async () => ({ ok: false, reason: "gremlins", detail: "x" });
assert.deepEqual(await read("Bearer s3cret-value", odd), { ok: false, reason: null, detail: "", since: null });
const ip = async () => ({ ok: false, reason: "limit", detail: "blocked 203.0.113.7 and 2001:db8::1 for 1 min", provider: "OpenAI" });
const said = await read("Bearer s3cret-value", ip);
assert.equal(said.detail, "blocked [address] and [address] for 1 min");
assert.equal(said.provider, undefined);
const prov = async () => ({ ok: false, reason: "provider", detail: "OpenAI answered 503", provider: "OpenAI" });
assert.equal((await read("Bearer s3cret-value", prov)).provider, "OpenAI");

// A check that throws is not ok, with its class only.
const throws = async () => { throw new TypeError("secret stuff in the message"); };
assert.deepEqual(await read("Bearer s3cret-value", throws), { ok: false, reason: "error", detail: "TypeError in the health check", since: null });
assert.deepEqual(await read(null, async () => ({ ok: true })), { ok: true });

// Keys by name, old names while renamed; never the value.
assert.equal(missingKey(env, ["A"]), null);
assert.deepEqual(missingKey(env, ["A", ["NEW_B", "OLD_B"]]), { ok: false, reason: "key", detail: "NEW_B is missing" });
assert.equal(missingKey({ OLD_B: "v" }, [["NEW_B", "OLD_B"]]), null);

assert.equal(sameSecret("abc", "abc"), true);
assert.equal(sameSecret("abc", "abcd"), false);
assert.equal(sameSecret("", ""), false);
console.log("health: all checks passed");

// The two services' checks, with made-up bindings.
const { testerCheck, agreementCheck } = await import("./health-checks.js");
const bucketOk = { head: async () => null }, bucketDown = { head: async () => { throw new TypeError("x"); } };
const keys = { PROJORD_TESTER_TOKEN_SECRET: "a", PROJORD_TRAINER_WRITE_SECRET: "b", PROJORD_TRAINER_READ_SECRET: "c" };
assert.deepEqual(await testerCheck({ ...keys, BUCKET: bucketOk })(), { ok: true });
assert.equal((await testerCheck({ ...keys, PROJORD_TRAINER_READ_SECRET: "", BUCKET: bucketOk })()).detail, "PROJORD_TRAINER_READ_SECRET is missing");
assert.equal((await testerCheck({ ...keys, BUCKET: bucketDown })()).provider, "Cloudflare R2");
const ag = { PROJORD_AGREEMENT_RECEIPT_KEY: "{}", RECEIPT_KEY_ID: "k1", BUCKET: bucketOk, SUPABASE_URL: "https://db.example", SUPABASE_PUBLISHABLE_KEY: "p" };
const answering = (status) => async () => new Response("", { status });
assert.deepEqual(await agreementCheck(ag, answering(200))(), { ok: true });
assert.equal((await agreementCheck(ag, answering(401))()).reason, "key");
assert.equal((await agreementCheck(ag, answering(503))()).detail, "Supabase answered 503");
assert.equal((await agreementCheck(ag, answering(429))()).reason, "limit");
console.log("health checks: all passed");
