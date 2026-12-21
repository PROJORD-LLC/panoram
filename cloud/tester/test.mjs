// Checks the daily purge (node test.mjs).
import assert from "node:assert/strict";
import { purge, recordedAt, KEEP_MS, UNFINISHED_MS, AGREE_WITHIN_MS } from "./src/purge.js";
import { actors } from "./src/index.js";

const DAY = 24 * 3600 * 1000;

/** An R2 bucket in memory, with the parts the purge uses. */
function bucket(objects) {
  const store = new Map(objects.map((o) => [o.key, o]));
  return {
    store,
    async list({ prefix, cursor, limit = 1000 }) {
      const keys = [...store.keys()].filter((k) => k.startsWith(prefix)).sort();
      const start = cursor ? Number(cursor) : 0;
      const page = keys.slice(start, start + limit).map((k) => store.get(k));
      const truncated = start + limit < keys.length;
      return { objects: page, truncated, cursor: truncated ? String(start + limit) : undefined };
    },
    async delete(keys) {
      for (const k of [].concat(keys)) store.delete(k);
    },
  };
}

const now = Date.UTC(2030, 5, 1);
const released = now - AGREE_WITHIN_MS - DAY;
const at = (ms) => new Date(ms).toISOString();
const session = (ms) => {
  const d = new Date(ms);
  const p = (n) => String(n).padStart(2, "0");
  return `${d.getUTCFullYear()}${p(d.getUTCMonth() + 1)}${p(d.getUTCDate())}-${p(d.getUTCHours())}${p(d.getUTCMinutes())}00-paint`;
};
const rec = (member, when, files = ["video.h264", "frames.jsonl", "meta.json"]) =>
  files.map((f) => ({ key: `recordings/${member}/${session(when)}/${f}`, uploaded: at(when) }));
const member = (id, terms) => ({ key: `testers/${id}.json`, uploaded: at(now - 900 * DAY), customMetadata: terms ? { terms: String(terms) } : undefined });

const b = bucket([
  member("agreed", 4),
  member("old", 0),
  ...rec("agreed", now - 2 * DAY), // kept
  ...rec("agreed", now - KEEP_MS - DAY), // over three years
  ...rec("agreed", now - UNFINISHED_MS - DAY, ["video.h264"]), // never finished
  ...rec("agreed", now - DAY, ["video.h264"]), // still arriving: kept
  ...rec("old", released - 10 * DAY), // made before version 4, never agreed: deleted
  ...rec("gone", now - DAY), // not a member
  { key: `inbox/old/${session(released - 10 * DAY)}.json`, uploaded: at(released) },
]);
const counts = await purge(b, { now, termsVersion: 4, released });
assert.deepEqual(counts, { unfinished: 1, three_years: 1, not_a_member: 1, not_agreed: 1, kept: 2 });
assert.ok(![...b.store.keys()].some((k) => k.startsWith("inbox/old/")));

// Before the release date is set, nobody's recordings go for not agreeing.
const c = bucket([member("old", 0), ...rec("old", now - 100 * DAY)]);
assert.equal((await purge(c, { now, termsVersion: 4, released: null })).kept, 1);
// Within the 30 days, they stay.
assert.equal((await purge(c, { now, termsVersion: 4, released: now - 5 * DAY })).kept, 1);

// The time in a recording's name counts, unless the computer's clock was far off.
const up = Date.UTC(2027, 0, 10);
assert.equal(recordedAt("20270109-120000-paint", up), Date.UTC(2027, 0, 9, 12));
assert.equal(recordedAt("20010109-120000-paint", up), up);
assert.equal(recordedAt("20990109-120000-paint", up), up);

// Who did each step is kept with the recording; older recordings have none (the trainer leaves them out).
assert.deepEqual(actors({ program: "paint" }), {});
assert.deepEqual(
  actors({
    actor_version: 1,
    actor_frames: { person: 900, "pano:openai:gpt-6-luna": 120, "bad name!": 5 },
    restricted_frames: 120,
    correction_frames: 30,
    tasks: [{ request: "close the tabs" }],
  }),
  { actor_version: "1", restricted_frames: "120", correction_frames: "30", tasks: "1", actor_frames: "person=900;pano:openai:gpt-6-luna=120" },
);

console.log("tester checks pass");
