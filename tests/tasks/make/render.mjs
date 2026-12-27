// Renders every screen in scenes.mjs to tests/tasks/shots/<name>.png at 1366x768 and writes
// tests/tasks/boxes.json: for each screen, the [x0, y0, x1, y1] box of every data-t element.
//
// Needs puppeteer-core (not a dependency of Panoram) and an installed Chrome or Edge:
//   npm i --prefix <some temp dir> puppeteer-core
//   NODE_PATH=<that dir>/node_modules node tests/tasks/make/render.mjs
// Set CHROME to the browser's path if it isn't in the usual place.

import { createRequire } from "node:module";
import { writeFileSync, readFileSync, mkdirSync, existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import SCREENS from "./scenes.mjs";

const require = createRequire(join(process.env.NODE_PATH || ".", "x.js"));
const puppeteer = require("puppeteer-core");
const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, "..");
const shots = join(root, "shots");
mkdirSync(shots, { recursive: true });

const candidates = [process.env.CHROME, "C:/Program Files/Google/Chrome/Application/chrome.exe", "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe", "/usr/bin/google-chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"];
const executablePath = candidates.find((p) => p && existsSync(p));
const browser = await puppeteer.launch({ executablePath, headless: true, args: ["--force-device-scale-factor=1", "--font-render-hinting=none"] });
const tab = await browser.newPage();
await tab.setViewport({ width: 1366, height: 768, deviceScaleFactor: 1 });
const boxes = {};
const only = process.argv[2];
for (const [name, html] of Object.entries(SCREENS)) {
  if (only && name !== only) continue;
  await tab.setContent(html, { waitUntil: "load" });
  boxes[name] = await tab.evaluate(() => {
    const out = {};
    for (const el of document.querySelectorAll("[data-t]")) {
      const r = el.getBoundingClientRect();
      out[el.dataset.t] = [Math.round(r.left), Math.round(r.top), Math.round(r.right), Math.round(r.bottom)];
    }
    return out;
  });
  await tab.screenshot({ path: join(shots, `${name}.png`) });
}
await browser.close();
// One screen rendered: only its entry in boxes.json changes.
const all = only ? { ...JSON.parse(readFileSync(join(root, "boxes.json"), "utf-8")), ...boxes } : boxes;
writeFileSync(join(root, "boxes.json"), JSON.stringify(all, null, 0).replace(/\],"/g, '],\n"'));
console.log(`rendered ${Object.keys(boxes).length} screens`);
