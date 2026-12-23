// Projord's one rule for consent records, for every product (owner, Dec 23, 2026): a record of
// each time someone agrees to terms or gives consent is kept while they use the product (for an
// account, while it exists) and for six years afterwards, sealed to Projord's key, in one locked
// folder of projord-legal: consents/<product>/. Every keep period and lock here comes from these
// constants; test.mjs fails if any product's differs.
//
// The bucket's lock rule on consents/ is LOCK_SECONDS (Age, from when an object is written): six
// years less a week, so it has always lifted by the time a record is due. Purges count from when a
// record was first kept (`kept_at` metadata for a copy, else its upload time), and from when an
// account was found deleted, so nothing is kept past KEEP_MS.

const DAY = 24 * 3600 * 1000;

/** How long after someone stops using a product (or deletes their account) their consent
 * records are kept: six years, leap days included. */
export const KEEP_MS = (6 * 365 + 2) * DAY;

/** The consents/ lock rule's Age, in seconds: six years less a week. */
export const LOCK_SECONDS = (6 * 365 - 7) * 24 * 3600;

/** The one folder for consent records; each product has its own folder in it. */
export const CONSENTS = "consents/";

/** What's rewritten (pins, purge progress, where copies got to): not locked. */
export const STATE = "state/";

/** The one sentence every product's privacy page uses for this rule, word for word. */
export const POLICY_SENTENCE =
  "We keep a record of each time you agree to our terms or give your consent (what you agreed to, which version, and when) while you use our products and for six years afterwards (for an account, six years after it's deleted), so we can show you agreed if that's ever disputed; it's stored encrypted so that only we can open it, and locked so it can't be changed or deleted early.";

/** When an object was first kept, in milliseconds. */
export const keptAt = (o) => Number(o.customMetadata?.kept_at) || new Date(o.uploaded).getTime();

/** projord-legal's lock rules, as set on the bucket (Cloudflare API PUT .../r2/buckets/projord-legal/lock).
 * Consent records: one rule. Public proof (pages agreed to, terms evidence): for good. The three
 * panoram/ rules cover the first copies made on Dec 23, 2026, until they're deleted. */
export const LOCK_RULES = [
  { id: "consents-6y", prefix: CONSENTS, enabled: true, condition: { type: "Age", maxAgeSeconds: LOCK_SECONDS } },
  { id: "panoram-versions-forever", prefix: "panoram/versions/", enabled: true, condition: { type: "Indefinite" } },
  { id: "projord-ai-evidence-forever", prefix: "projord-ai/evidence/", enabled: true, condition: { type: "Indefinite" } },
  { id: "panoram-agreements-6y", prefix: "panoram/agreements/", enabled: true, condition: { type: "Age", maxAgeSeconds: LOCK_SECONDS } },
  { id: "panoram-training-6y", prefix: "panoram/training/", enabled: true, condition: { type: "Age", maxAgeSeconds: LOCK_SECONDS } },
  { id: "panoram-connectors-6y", prefix: "panoram/connectors/", enabled: true, condition: { type: "Age", maxAgeSeconds: LOCK_SECONDS } },
];
