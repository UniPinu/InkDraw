// Budgets from the plan, checked in CI: the door (everything a first visit
// downloads, compressed, including WASM) must stay at or under 5 MB.
//   node scripts/budgets.mjs   (after `pnpm build`)
import { readdirSync, readFileSync, statSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { fileURLToPath } from "node:url";
import { dirname, join, relative } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dist = join(root, "apps/client/dist");
const DOOR_BUDGET = 5 * 1024 * 1024;

const files = [];
const walk = (d) => {
  for (const f of readdirSync(d)) {
    const p = join(d, f);
    if (statSync(p).isDirectory()) walk(p);
    else if (/\.(js|css|html|wasm)$/.test(f)) files.push(p);
  }
};
walk(dist);
let total = 0;
for (const f of files.sort()) {
  const gz = gzipSync(readFileSync(f), { level: 9 }).length;
  total += gz;
  console.log(`${(gz / 1024).toFixed(0).padStart(6)} KB  ${relative(dist, f)}`);
}
console.log(`${(total / 1024).toFixed(0).padStart(6)} KB  total door (budget ${(DOOR_BUDGET / 1024).toFixed(0)} KB)`);
if (total > DOOR_BUDGET) {
  console.error("BUDGET EXCEEDED: the door is over 5 MB compressed");
  process.exit(1);
}
