#!/usr/bin/env node
// Writes THIRD-PARTY-NOTICES.txt: the copyright notice and licence of everything in Panoram made by
// others. Every copy of Panoram carries it (built into the program by build.rs and written to its
// data folder at start, notices.rs; in Panoram.app's Contents/Resources and beside the program in
// the Linux download, release.yml).
//
//   node scripts/third-party-notices.mjs           writes the file
//   node scripts/third-party-notices.mjs --check   exits 1 if the file isn't what it would write
//                                                  (release.yml runs this before building)
//
// Two parts:
// - Models, data, fonts and ported code: notices/components.json, with each licence's text from
//   the file it names (from the original project, word for word).
// - Rust crates: every crate built into Panoram or its in-game overlay for Windows, macOS or
//   Linux (`cargo metadata`, normal dependencies only: build scripts' and tests' crates don't
//   ship). Each crate's licence is read from the crate's own files. Where a crate offers a choice
//   ("MIT OR Apache-2.0"), the one listed first in PREFERENCE that the crate has a file for is
//   used. A crate with no file for its licence gets the standard text from notices/licenses/.
//
// Each licence text is printed once, at the end, and each entry names the text it's under; the
// copyright lines are taken out of the texts and printed with each entry, so the same licence with
// different holders is printed once. Needs cargo and Node 18 or later.

import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(ROOT, "THIRD-PARTY-NOTICES.txt");
const TARGETS = [
  ["x86_64-pc-windows-msvc", "Windows"],
  ["aarch64-apple-darwin", "macOS"],
  ["x86_64-apple-darwin", "macOS"],
  ["x86_64-unknown-linux-gnu", "Linux"],
];
const SYSTEMS = ["Windows", "macOS", "Linux"];

// Which licence of a choice is used: earlier is preferred. The ones that ask for no notice come
// after MIT so that each crate's own copyright line is still printed.
const PREFERENCE = [
  "MIT", "ISC", "BSD-2-Clause", "BSD-3-Clause", "Zlib", "BSL-1.0", "MIT-0", "0BSD", "Unlicense", "CC0-1.0",
  "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "Unicode-3.0", "Unicode-DFS-2016", "CDLA-Permissive-2.0", "MPL-2.0",
];

const read = (p) => readFileSync(p, "utf8").replace(/^\uFEFF/, "").replace(/\r\n?/g, "\n");

// ---- Crates ----

function metadata(target) {
  const args = ["metadata", "--format-version", "1", "--locked", "--filter-platform", target];
  try {
    return JSON.parse(execFileSync("cargo", [...args, "--offline"], { cwd: ROOT, maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "ignore"] }));
  } catch {
    return JSON.parse(execFileSync("cargo", args, { cwd: ROOT, maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"] }));
  }
}

/** Every crate built into the workspace's programs for these targets, with the systems it's on. */
function shippedCrates() {
  const crates = new Map();
  for (const [target, system] of TARGETS) {
    const m = metadata(target);
    const packages = new Map(m.packages.map((p) => [p.id, p]));
    const nodes = new Map(m.resolve.nodes.map((n) => [n.id, n]));
    const members = new Set(m.workspace_members);
    const seen = new Set();
    const stack = [...members];
    while (stack.length) {
      const id = stack.pop();
      if (seen.has(id)) continue;
      seen.add(id);
      for (const d of nodes.get(id).deps) {
        if (d.dep_kinds.some((k) => k.kind === null)) stack.push(d.pkg);
      }
    }
    for (const id of seen) {
      if (members.has(id)) continue;
      const p = packages.get(id);
      const key = `${p.name} ${p.version}`;
      if (!crates.has(key)) crates.set(key, { p, systems: new Set() });
      crates.get(key).systems.add(system);
    }
  }
  return [...crates.values()].sort((a, b) => a.p.name.localeCompare(b.p.name) || cmpVersion(a.p.version, b.p.version));
}

function cmpVersion(a, b) {
  const pa = a.split(/[.+-]/).map((x) => (isNaN(x) ? x : Number(x)));
  const pb = b.split(/[.+-]/).map((x) => (isNaN(x) ? x : Number(x)));
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    if (pa[i] === pb[i]) continue;
    if (pa[i] === undefined) return -1;
    if (pb[i] === undefined) return 1;
    return typeof pa[i] === "number" && typeof pb[i] === "number" ? pa[i] - pb[i] : String(pa[i]).localeCompare(String(pb[i]));
  }
  return 0;
}

/** What licence a file's text is, by its wording. */
function classify(text) {
  const t = text.replace(/\s+/g, " ");
  const found = [];
  if (/UNICODE LICENSE V3|Unicode Data Files include|UNICODE, INC\. LICENSE AGREEMENT/i.test(t)) found.push("Unicode-3.0");
  if (/Apache License,? Version 2\.0|Apache License Version 2\.0/i.test(t)) found.push(/LLVM Exceptions/i.test(t) ? "Apache-2.0 WITH LLVM-exception" : "Apache-2.0");
  if (/Permission is hereby granted, free of charge, to any person obtaining a copy of this software/i.test(t))
    found.push(/above copyright notice and this permission notice shall be included/i.test(t) ? "MIT" : "MIT-0");
  if (/Redistribution and use in source and binary forms/i.test(t)) found.push(/endorse or promote|Neither the name/i.test(t) ? "BSD-3-Clause" : "BSD-2-Clause");
  if (/Permission to use, copy, modify, and\/?or distribute this software for any purpose/i.test(t))
    found.push(/provided that the above copyright notice/i.test(t) ? "ISC" : "0BSD");
  if (/This software is provided 'as-is'/i.test(t)) found.push("Zlib");
  if (/Boost Software License/i.test(t)) found.push("BSL-1.0");
  if (/Mozilla Public License,? (Version|v\.) ?2\.0/i.test(t)) found.push("MPL-2.0");
  if (/free and unencumbered software released into the public domain/i.test(t)) found.push("Unlicense");
  if (/Community Data License Agreement/i.test(t)) found.push("CDLA-Permissive-2.0");
  if (/CC0 1\.0 Universal|Creative Commons Legal Code CC0/i.test(t)) found.push("CC0-1.0");
  return found;
}

/** The crate's licence files, each with the licences its wording shows. */
function licenceFiles(p) {
  const dir = dirname(p.manifest_path);
  const files = [];
  const look = (d, prefix) => {
    if (!existsSync(d)) return;
    for (const name of readdirSync(d).sort()) {
      const path = join(d, name);
      if (statSync(path).isDirectory()) {
        if (!prefix && /^licen[cs]es?$/i.test(name)) look(path, name + "/");
        continue;
      }
      if (!prefix && !/^(licen[cs]e|copying|copyright|notice|unlicense)/i.test(name)) continue;
      if (/\.(rs|toml|json|py|sh|html|yml|yaml)$/i.test(name)) continue;
      const text = read(path);
      const notice = /^notice/i.test(name);
      files.push({ name: prefix + name, text, ids: notice ? ["NOTICE"] : classify(text) });
    }
  };
  look(dir, "");
  if (p.license_file) {
    const path = join(dir, p.license_file);
    if (existsSync(path) && !files.some((f) => join(dir, f.name) === path)) files.push({ name: p.license_file, text: read(path), ids: classify(read(path)) });
  }
  return files;
}

/** Splits an SPDX expression into a tree. "/" is an old way to write OR. */
function parseSpdx(expr) {
  const tokens = expr.replace(/\//g, " OR ").replace(/\(/g, " ( ").replace(/\)/g, " ) ").trim().split(/\s+/);
  let i = 0;
  const atom = () => {
    if (tokens[i] === "(") {
      i++;
      const e = or();
      i++; // ")"
      return e;
    }
    let id = tokens[i++];
    if (tokens[i] === "WITH") {
      id += " WITH " + tokens[i + 1];
      i += 2;
    }
    return { id };
  };
  const and = () => {
    const parts = [atom()];
    while (tokens[i] === "AND") i++, parts.push(atom());
    return parts.length === 1 ? parts[0] : { and: parts };
  };
  const or = () => {
    const parts = [and()];
    while (tokens[i] === "OR") i++, parts.push(and());
    return parts.length === 1 ? parts[0] : { or: parts };
  };
  return or();
}

/** The licences used from a choice: the cheapest way through it, preferring ones with a file. */
function choose(tree, haveFile) {
  const cost = (id) => {
    const rank = PREFERENCE.indexOf(id);
    return (rank < 0 ? 50 : rank) + (haveFile(id) ? 0 : 100);
  };
  const walk = (n) => {
    if (n.id) return { ids: [n.id], cost: cost(n.id) };
    if (n.and) {
      const parts = n.and.map(walk);
      return { ids: parts.flatMap((p) => p.ids), cost: parts.reduce((s, p) => s + p.cost, 0) };
    }
    return n.or.map(walk).reduce((best, p) => (p.cost < best.cost ? p : best));
  };
  return [...new Set(walk(tree).ids)];
}

// ---- Texts ----

const COPYRIGHT = /^\s*(copyright\b|©|\(c\)\s*\d)/i;
const PLACEHOLDER = /<owner>|\[yyyy\]|\{yyyy\}|<year>|\[year\]|\[fullname\]|<copyright holders>|<owner>|\[name of copyright owner\]|\{name of copyright owner\}/i;

/** A text's copyright lines, and the text without them. */
function split(text) {
  const lines = text.split("\n");
  const copyright = [];
  const rest = [];
  for (const [i, line] of lines.entries()) {
    // A notice starts its own paragraph or follows another notice: a "Copyright" that only wraps
    // onto a new line inside a sentence, or the licence's own wording about copyright, isn't one.
    const prev = i > 0 ? lines[i - 1].trim() : "";
    const starts = !prev || COPYRIGHT.test(prev) || (prev.length <= 40 && !/[,;]$/.test(prev)) /* a title such as "MIT License" */;
    if (starts && COPYRIGHT.test(line) && !/copyright (license|notice|owner|holder|and|law)/i.test(line) && line.trim().length < 200) {
      if (!PLACEHOLDER.test(line)) copyright.push(line.trim());
      else rest.push(line);
      continue;
    }
    rest.push(line);
  }
  const body = rest.join("\n").replace(/[ \t]+$/gm, "").replace(/^\n+/, "").replace(/\n{3,}/g, "\n\n").trimEnd();
  return { copyright, body };
}

const texts = []; // { key, body }
function textLabel(body) {
  const key = body.replace(/\s+/g, " ").trim();
  let i = texts.findIndex((t) => t.key === key);
  if (i < 0) i = texts.push({ key, body }) - 1;
  return `[T${i + 1}]`;
}

function standardText(id) {
  const path = join(ROOT, "notices", "licenses", `${id.replace(/ /g, "_")}.txt`);
  if (!existsSync(path)) return null;
  // Without the template's own "Copyright (c) <year> <owner>" line.
  return read(path).split("\n").filter((l) => !(COPYRIGHT.test(l) && PLACEHOLDER.test(l))).join("\n");
}

// ---- Writing ----

function wrapLine(label, value) {
  const width = 100;
  const lead = `  ${label}: `;
  const pad = " ".repeat(lead.length);
  const words = value.split(/\s+/);
  const out = [];
  let line = lead;
  for (const w of words) {
    if (line.length + w.length + 1 > width && line.trim().length > label.length + 1) {
      out.push(line.trimEnd());
      line = pad;
    }
    line += (line.endsWith(" ") ? "" : " ") + w;
  }
  out.push(line.trimEnd());
  return out.join("\n");
}

function components() {
  const data = JSON.parse(read(join(ROOT, "notices", "components.json")));
  const out = [];
  for (const c of data.components) {
    const copyright = [];
    const labels = [];
    for (const f of c.texts ?? []) {
      const s = split(read(join(ROOT, f)));
      copyright.push(...s.copyright);
      labels.push(textLabel(s.body));
    }
    const lines = [c.name];
    lines.push(wrapLine("Used for", c.what));
    lines.push(wrapLine("By", c.by));
    lines.push(wrapLine("Source", c.source));
    lines.push(wrapLine("Licence", c.licence));
    for (const l of [...new Set(copyright)]) lines.push(`  ${l}`);
    if (c.changes) lines.push(wrapLine("Changes", c.changes));
    if (c.attribution) lines.push(wrapLine("Attribution", c.attribution));
    const link = /CC-BY-4\.0/.test(c.licence) ? ["https://creativecommons.org/licenses/by/4.0/legalcode"] : [];
    if (!labels.length && !link.length) throw new Error(`notices/components.json: ${c.name} names no licence text`);
    lines.push(wrapLine("Licence text", [...labels, ...link].join(", ")));
    out.push(lines.join("\n"));
  }
  return out;
}


function crates(problems) {
  const out = [];
  for (const { p, systems } of shippedCrates()) {
    const files = licenceFiles(p);
    const expr = p.license ?? (files.length ? files.flatMap((f) => f.ids).filter((x) => x !== "NOTICE").join(" AND ") : "");
    if (!expr) {
      problems.push(`${p.name} ${p.version}: no licence in Cargo.toml and no licence file`);
      continue;
    }
    const chosen = choose(parseSpdx(expr), (id) => files.some((f) => f.ids.includes(id)));
    const copyright = [];
    const labels = [];
    let standard = false;
    for (const id of chosen) {
      const mine = files.filter((f) => f.ids.includes(id));
      if (mine.length) {
        for (const f of mine) {
          const s = split(f.text);
          copyright.push(...s.copyright);
          labels.push(textLabel(s.body));
        }
        continue;
      }
      const std = standardText(id);
      if (!std) {
        problems.push(`${p.name} ${p.version}: no file for ${id} in the crate and no notices/licenses/${id.replace(/ /g, "_")}.txt`);
        continue;
      }
      standard = true;
      labels.push(textLabel(split(std).body));
    }
    for (const f of files.filter((f) => f.ids.includes("NOTICE"))) {
      const s = split(f.text);
      copyright.push(...s.copyright);
      labels.push(textLabel(s.body));
    }
    const lines = [`${p.name} ${p.version}`];
    lines.push(wrapLine("Licence", expr + (chosen.join(" AND ") !== expr ? ` (used under ${chosen.join(" AND ")})` : "")));
    const holders = [...new Set(copyright)];
    if (holders.length) for (const l of holders) lines.push(`  ${l}`);
    else if (p.authors?.length) lines.push(wrapLine("Authors", p.authors.join(", ")));
    lines.push(wrapLine("Source", p.repository || `https://crates.io/crates/${p.name}/${p.version}`));
    if (systems.size < SYSTEMS.length) lines.push(wrapLine("Used on", SYSTEMS.filter((s) => systems.has(s)).join(", ")));
    if (standard) lines.push("  The crate carries no copy of its licence; the standard text is used.");
    lines.push(wrapLine("Licence text", [...new Set(labels)].join(", ")));
    out.push(lines.join("\n"));
  }
  return out;
}

function build() {
  const problems = [];
  const parts = components();
  const crateParts = crates(problems);
  if (problems.length) {
    console.error("third-party-notices: these crates' licences couldn't be found:\n  " + problems.join("\n  "));
    process.exit(1);
  }
  const rule = "=".repeat(100);
  const head = [
    "THIRD-PARTY NOTICES",
    "",
    "Panoram is made by PROJORD LLC and released under the MIT License (https://github.com/PROJORD-LLC/panoram).",
    "It includes, or downloads when it needs them, the works of others listed below, each under its own",
    "licence. Each entry gives the work's copyright notice and names its licence text, printed in full",
    "once in part 3.",
    "",
    "This file is made by scripts/third-party-notices.mjs in Panoram's repository.",
  ].join("\n");
  const sections = [
    head,
    `${rule}\nPART 1. MODELS, DATA, FONTS AND PORTED CODE\n${rule}`,
    parts.join("\n\n"),
    `${rule}\nPART 2. RUST CRATES (${crateParts.length})\n${rule}`,
    crateParts.join("\n\n"),
    `${rule}\nPART 3. LICENCE TEXTS\n${rule}`,
    texts.map((t, i) => `----- [T${i + 1}] ${"-".repeat(88)}\n\n${t.body}`).join("\n\n\n"),
  ];
  return sections.join("\n\n\n") + "\n";
}

const text = build();
if (process.argv.includes("--check")) {
  const now = existsSync(OUT) ? read(OUT) : "";
  if (now !== text) {
    console.error("third-party-notices: THIRD-PARTY-NOTICES.txt is out of date. Run: node scripts/third-party-notices.mjs");
    process.exit(1);
  }
  console.log("third-party-notices: THIRD-PARTY-NOTICES.txt is current.");
} else {
  writeFileSync(OUT, text);
  console.log(`third-party-notices: wrote THIRD-PARTY-NOTICES.txt (${text.length} bytes, ${texts.length} licence texts).`);
}
