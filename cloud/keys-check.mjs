// Checks the secret names this repo reads against projord-ops' keys.json (WRITING.md section 6),
// when projord-ops is in the folder beside this repo; skips quietly when it isn't (as on CI).
//   node cloud/keys-check.mjs
import { existsSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("..", import.meta.url));
const check = fileURLToPath(new URL("../../projord-ops/bin/check.js", import.meta.url));
if (!existsSync(check)) console.log("projord-ops not found, skipped");
else process.exit(spawnSync(process.execPath, [check, "--repo", "panoram", "--dir", repo], { stdio: "inherit" }).status ?? 1);
