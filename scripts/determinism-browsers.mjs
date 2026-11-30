// The determinism matrix's browser leg: the golden session must hash the same
// in Chromium, Firefox and WebKit as in the native build.
//   node scripts/determinism-browsers.mjs   (needs `npx playwright install`)
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { chromium, firefox, webkit } from "playwright";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const ticks = 3600;
const wasm = readFileSync(join(root, "target/wasm32-unknown-unknown/release/ink_wasm.wasm")).toString("base64");
const native = execFileSync("cargo", ["run", "--release", "-q", "-p", "ink-sim", "--", "golden", String(ticks)], { cwd: root, encoding: "utf8" }).trim();
console.log(`native    ${native}`);
let failed = false;
for (const [name, type] of [["chromium", chromium], ["firefox", firefox], ["webkit", webkit]]) {
  const browser = await type.launch();
  const page = await browser.newPage();
  const hash = await page.evaluate(
    async ({ b64, ticks }) => {
      const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
      const { instance } = await WebAssembly.instantiate(bytes, {});
      return BigInt.asUintN(64, instance.exports.ink_golden(ticks)).toString(16).padStart(16, "0");
    },
    { b64: wasm, ticks },
  );
  await browser.close();
  const ok = hash === native;
  failed ||= !ok;
  console.log(`${name.padEnd(9)} ${hash} ${ok ? "ok" : "MISMATCH"}`);
}
process.exit(failed ? 1 : 0);
