// Determinism check (spike S1 in miniature): the golden session must hash
// identically in the native core and in the WASM build.
//
//   node scripts/determinism.mjs [ticks]
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const ticks = Number(process.argv[2] ?? 3600);
const wasmPath = join(root, "target/wasm32-unknown-unknown/release/ink_wasm.wasm");

const { instance } = await WebAssembly.instantiate(readFileSync(wasmPath), {});
const wasmHash = (instance.exports.ink_golden(ticks) & 0xffffffffffffffffn).toString(16).padStart(16, "0");

const nativeHash = execFileSync("cargo", ["run", "--release", "-q", "-p", "ink-sim", "--", "golden", String(ticks)], {
  cwd: root,
  encoding: "utf8",
}).trim();

console.log(`ticks   ${ticks}`);
console.log(`native  ${nativeHash}  (${process.platform}-${process.arch})`);
console.log(`wasm    ${wasmHash}  (node ${process.version})`);
if (wasmHash !== nativeHash) {
  console.error("DETERMINISM FAILURE: native and WASM diverged");
  process.exit(1);
}
console.log("OK: bit-identical");
