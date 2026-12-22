// Makes the local test's keys once (scripts/local-test.ps1), in the folder given:
//   accounts.dev.vars    accounts' token signing key (JWT_PRIVATE_JWK), merged into its .dev.vars
//   receipt.pub          the agreement service's public key, base64 (built into the test copy)
//   agreement.dev.vars   cloud/agreement's secrets for wrangler dev (RECEIPT_KEY, ADMIN_SECRET)
//   tester.dev.vars      cloud/tester's (TOKEN_SECRET, ADMIN_SECRET, RECEIPT_PUBLIC_KEY)
// Local test keys only: nothing here is used by, or sent to, the live services. Prints no secret.
// A file already there is kept.
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.argv[2];
if (!dir) throw new Error('usage: node make-keys.mjs <folder>');
mkdirSync(dir, { recursive: true });
const secret = () => Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString('base64url');

if (!existsSync(join(dir, 'accounts.dev.vars'))) {
  // As accounts' own scripts/make-signing-key.mjs --local makes it.
  const { privateKey } = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const k = await crypto.subtle.exportKey('jwk', privateKey);
  const kid = `local-${crypto.randomUUID().slice(0, 8)}`;
  writeFileSync(join(dir, 'accounts.dev.vars'), `JWT_PRIVATE_JWK='${JSON.stringify({ kty: k.kty, crv: k.crv, x: k.x, y: k.y, d: k.d, kid, alg: 'ES256' })}'\n`);
  console.log('accounts key made');
}

if (!existsSync(join(dir, 'receipt.pub'))) {
  const { privateKey, publicKey } = await crypto.subtle.generateKey({ name: 'Ed25519' }, true, ['sign', 'verify']);
  const jwk = await crypto.subtle.exportKey('jwk', privateKey);
  const pub = Buffer.from(await crypto.subtle.exportKey('raw', publicKey)).toString('base64');
  writeFileSync(join(dir, 'agreement.dev.vars'), `RECEIPT_KEY='${JSON.stringify({ kty: jwk.kty, crv: jwk.crv, x: jwk.x, d: jwk.d })}'\nADMIN_SECRET=${secret()}\n`);
  writeFileSync(join(dir, 'tester.dev.vars'), `TOKEN_SECRET=${secret()}\nADMIN_SECRET=${secret()}\nRECEIPT_PUBLIC_KEY=${pub}\n`);
  writeFileSync(join(dir, 'receipt.pub'), pub);
  console.log('receipt keys made');
}
