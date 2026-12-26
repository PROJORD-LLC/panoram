#!/usr/bin/env node
// Checks that the legal pages this code asks people to agree to are live on projord.com, before a
// build is kept (release.yml runs it before each build's files are uploaded; it runs here too):
//
//   node scripts/check-legal-pages.mjs            each version's own page (/panoram/<page>/v<N>)
//   node scripts/check-legal-pages.mjs --release  also the plain addresses, for a version tag
//   ... --site http://127.0.0.1:8787              another copy of the site, such as a local one
//
// The versions come from the code: terms_version! in src/config.rs (Terms of Use and Privacy
// Policy) and training_terms_version! in src/tester/mod.rs (Training Terms), and the addresses from
// legal_page! in src/config.rs. A page counts as live when it loads and its header
// (class="legal-date") starts with "Version <N>", which is how the agreement service tells
// versions apart too. Exits 1, naming each page that's missing or shows another version.
// Needs Node 18 or later (fetch).

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const release = process.argv.includes("--release");
const siteAt = process.argv.indexOf("--site");
const site = siteAt > 0 ? process.argv[siteAt + 1]?.replace(/\/+$/, "") : null;

function fromCode(file, pattern, what) {
  const m = pattern.exec(readFileSync(join(ROOT, file), "utf8"));
  if (!m) {
    console.error(`check-legal-pages: couldn't find ${what} in ${file}. Update this script with the code.`);
    process.exit(2); // before any request, so exiting at once is safe
  }
  return m[1];
}

const versionIn = (file, name) => Number(fromCode(file, new RegExp(`macro_rules!\\s*${name}\\s*\\{\\s*\\(\\)\\s*=>\\s*\\{\\s*(\\d+)`), `${name}!`));
const codeBase = fromCode("src/config.rs", /macro_rules!\s*legal_page\s*\{[^}]*concat!\("(https:\/\/[^"]+)"/, "legal_page!'s address");
const base = site ? site + new URL(codeBase).pathname : codeBase;
const terms = versionIn("src/config.rs", "terms_version");
const training = versionIn("src/tester/mod.rs", "training_terms_version");

const pages = [
  ["Terms of Use", "terms", terms],
  ["Privacy Policy", "privacy", terms],
  ["Training Terms", "training-terms", training],
];

/** The version a page's header shows, or null. Same pattern as the agreement service's pageVersion. */
const pageVersion = (html) => {
  const m = /class="legal-date"[^>]*>\s*Version (\d+)\b/.exec(html);
  return m ? Number(m[1]) : null;
};

// projord.com's own Workers address: the same deployment, outside the zone's Bot Fight Mode, which
// answers cloud machines (GitHub's runners) with a challenge (HTTP 403) instead of the page.
const WORKER = "https://projord.jmiller-08c.workers.dev/";

async function check(name, url, version) {
  const problem = await checkAt(name, url, version);
  if (!problem?.includes("(HTTP 403)") || !url.startsWith("https://www.projord.com/")) return problem;
  return checkAt(name, WORKER + url.slice("https://www.projord.com/".length), version);
}

async function checkAt(name, url, version) {
  let res;
  for (let attempt = 1; ; attempt++) {
    try {
      res = await fetch(url, { headers: { "cache-control": "no-cache" }, redirect: "follow" });
      if (res.status < 500 || attempt === 3) break;
    } catch (e) {
      if (attempt === 3) return `${name} version ${version}: ${url} couldn't be reached (${e.cause?.code || e.message})`;
    }
    await new Promise((r) => setTimeout(r, 2000 * attempt));
  }
  if (!res.ok) return `${name} version ${version}: ${url} is missing (HTTP ${res.status}). Publish it on projord.com first.`;
  const seen = pageVersion(await res.text());
  if (seen !== version) return `${name}: ${url} shows ${seen == null ? "no version" : `version ${seen}`}, not version ${version}.`;
  return null;
}

const checks = [];
for (const [name, page, version] of pages) {
  checks.push([name, `${base}${page}/v${version}`, version]);
  if (release) checks.push([name, `${base}${page}`, version]);
}
const results = await Promise.all(checks.map(([n, u, v]) => check(n, u, v)));
for (let i = 0; i < checks.length; i++) console.log(`${results[i] ? "missing" : "ok     "} ${checks[i][1]}`);
const problems = results.filter(Boolean);
if (problems.length) {
  const msg = `This build asks people to agree to legal pages that aren't live on projord.com:\n${problems.map((p) => `  - ${p}`).join("\n")}\nBuild files aren't kept until they are (the projord repo: js/data/legal-versions.js says how to publish a version).`;
  console.error(msg);
  if (process.env.GITHUB_ACTIONS) console.log(`::error title=Legal pages not live::${problems.join(" ")}`);
  // exitCode, not exit(): Node on Windows can crash exiting with requests' handles still open.
  process.exitCode = 1;
} else {
  console.log(`Legal pages live: Terms of Use and Privacy Policy version ${terms}, Training Terms version ${training}${release ? ", at their own and the plain addresses" : ""}.`);
}
