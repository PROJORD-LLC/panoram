// Checks the local servers end to end, as Panoram and a person would use them, with no voice:
//   1. device sign-in: start (as Panoram), then sign in and approve on the local accounts site in a
//      headless browser (as the person), then collect it (as Panoram), agreeing first if asked;
//   2. /api/me and /api/usage with the access token;
//   3. one AI relay call per company: an answer with the relay's key, or a plain error without;
//   4. signs out.
// Panoram's own code is checked by `cargo test ... local_round_trip` (src/local_servers.rs).
//   node prove.mjs [accounts address] [path to playwright]
// Run by scripts/local-test.ps1 prove. Prints no token or key.
import { createRequire } from 'node:module';

const ACCOUNTS = process.argv[2] || 'http://127.0.0.1:8811';
const PLAYWRIGHT = process.argv[3] || 'C:/laragon/www/panomus/node_modules/playwright';
const EMAIL = process.env.PANORAM_LOCAL_EMAIL || 'local-test@example.com';
const PASSWORD = process.env.PANORAM_LOCAL_PASSWORD || 'Panoram-Local-Test-2026';
const { chromium } = createRequire(import.meta.url)(PLAYWRIGHT);

let failed = 0;
const ok = (what, detail = '') => console.log(`ok    ${what}${detail ? `: ${detail}` : ''}`);
const bad = (what, detail = '') => { failed++; console.log(`FAIL  ${what}${detail ? `: ${detail}` : ''}`); };
async function call(path, body, token) {
  const res = await fetch(`${ACCOUNTS}${path}`, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'content-type': 'application/json', ...(token ? { authorization: `Bearer ${token}` } : {}) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let json = null;
  try { json = JSON.parse(text); } catch {}
  return { status: res.status, json, text };
}

// 1. Device sign-in.
const start = await call('/api/device/start', { product: 'panoram' });
if (start.status !== 200 || !start.json.verify_url?.startsWith(`${ACCOUNTS}/device?code=`)) {
  bad('device start', `${start.status} ${start.text.slice(0, 200)}`);
  process.exit(1);
}
ok('device start', `code ${start.json.user_code}, page ${start.json.verify_url}`);

const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  await page.goto(start.json.verify_url);
  await page.waitForURL('**/sign-in', { timeout: 15000 });
  await page.fill('input[name=email]', EMAIL);
  await page.fill('input[name=password]', PASSWORD);
  await page.locator('form button[type=submit]').first().click();
  // Updated terms in force: the site asks first.
  const agree = page.getByRole('button', { name: 'I Agree' });
  await Promise.race([agree.waitFor({ timeout: 15000 }), page.getByText(start.json.user_code).waitFor({ timeout: 15000 })]);
  if (await agree.isVisible()) {
    await agree.click();
    ok('agreed to the updated terms on the site');
  }
  await page.getByText(start.json.user_code).waitFor({ timeout: 15000 });
  ok('the page shows the same code after signing in');
  await page.getByRole('button', { name: 'Approve' }).click();
  await page.getByText("You're signed in").waitFor({ timeout: 15000 });
  ok('approved on the page');
} catch (e) {
  bad('signing in and approving in the browser', e.message.split('\n')[0]);
} finally {
  await browser.close();
}

let session = null;
for (let i = 0; i < 10 && !session; i++) {
  const r = await call('/api/device/token', { device_code: start.json.device_code, product: 'panoram' });
  if (r.status === 200) session = r.json;
  else if (r.json?.error?.code === 'agreement_needed') {
    const docs = r.json.error.agreement?.documents ?? r.json.agreement?.documents ?? [];
    const versions = Object.fromEntries(docs.map((d) => [d.id, d.version]));
    const a = await call('/api/agreements/accept', { device_code: start.json.device_code, product: 'panoram', versions });
    if (a.status === 200) ok('agreed to the updated terms', Object.entries(versions).map(([k, v]) => `${k} v${v}`).join(', '));
    else { bad('agreement accept', `${a.status} ${a.text.slice(0, 200)}`); break; }
  } else if (['authorization_pending', 'slow_down'].includes(r.json?.error?.code)) await new Promise((s) => setTimeout(s, 5000));
  else { bad('device token', `${r.status} ${r.text.slice(0, 200)}`); break; }
}
if (!session) process.exit(1);
ok('device token', `signed in as ${session.user?.email}`);
const token = session.access_token;

// 2. The account and its usage.
const me = await call('/api/me', undefined, token);
me.status === 200 && me.json.email === EMAIL ? ok('/api/me', me.json.email) : bad('/api/me', `${me.status} ${me.text.slice(0, 200)}`);
const usage = await call('/api/usage', undefined, token);
usage.status === 200 ? ok('/api/usage', usage.text.slice(0, 160)) : bad('/api/usage', `${usage.status} ${usage.text.slice(0, 200)}`);

// 3. The AI relay, one small request per company.
const relays = [
  ['gemini', '/api/ai/gemini/gemini-3.8-flash:generateContent', { contents: [{ role: 'user', parts: [{ text: 'Say hi in two words.' }] }] }],
  ['anthropic', '/api/ai/anthropic/v1/messages', { model: 'claude-haiku-5-5', max_tokens: 20, messages: [{ role: 'user', content: 'Say hi in two words.' }] }],
  ['openai', '/api/ai/openai/v1/responses', { model: 'gpt-6-luna', input: 'Say hi in two words.', max_output_tokens: 20 }],
];
for (const [name, path, body] of relays) {
  const r = await call(path, body, token);
  if (r.status === 200) ok(`relay ${name}`, 'answered');
  else if (r.status >= 400 && r.json?.error) ok(`relay ${name} fails plainly`, `${r.status} ${JSON.stringify(r.json.error).slice(0, 160)}`);
  else bad(`relay ${name}`, `${r.status} ${r.text.slice(0, 200)}`);
}

// 4. Sign out, so the test leaves no session behind.
const out = await call('/api/sign-out', { refresh_token: session.refresh_token }, token);
out.status < 300 ? ok('signed out') : console.log(`note  sign-out answered ${out.status}`);

console.log(failed ? `${failed} check(s) failed` : 'all checks passed');
process.exit(failed ? 1 : 0);
