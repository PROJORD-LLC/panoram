// The agreement service for Panoram's local test (scripts/local-test.ps1, wrangler.local.jsonc):
// the same service, with one stand-in. Workers AI (Projord's own hearing of "I agree") can't run
// on this computer, so here it "hears" what Panoram heard (the record's transcript). Everything
// else is checked as on the live service. Never deployed.
import service from "./src/index.js";

export default {
  async fetch(request, env, ctx) {
    if (request.method !== "POST" || new URL(request.url).pathname !== "/v1/agreement") return service.fetch(request, env, ctx);
    const text = await request.text();
    let transcript = "";
    try {
      transcript = String(JSON.parse(text).transcript || "");
    } catch {}
    const AI = { run: async () => ({ text: transcript }) };
    return service.fetch(new Request(request, { body: text }), { ...env, AI }, ctx);
  },
};
