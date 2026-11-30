// Copies the WASM core into the client and records the native golden hash so
// the client can prove, in the browser, that its build matches native.
import { copyFileSync, mkdirSync, statSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "target/wasm32-unknown-unknown/release/ink_wasm.wasm");
const outDir = join(root, "apps/client/src/wasm");
mkdirSync(outDir, { recursive: true });
copyFileSync(src, join(outDir, "ink_core.wasm"));
const ticks = 3600;
const hash = execFileSync("cargo", ["run", "--release", "-q", "-p", "ink-sim", "--", "golden", String(ticks)], { cwd: root, encoding: "utf8" }).trim();
writeFileSync(join(outDir, "golden.json"), JSON.stringify({ ticks, hash, platform: `${process.platform}-${process.arch}` }, null, 2) + "\n");
console.log(`ink_core.wasm ${(statSync(src).size / 1024).toFixed(0)} KB, native golden ${hash}`);
