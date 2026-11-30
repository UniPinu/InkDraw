// A private PostgreSQL cluster for development: data in .data/pg, log in
// .data/pg.log (outside the data directory, which Windows would lock during
// recovery), port 54329, trust auth on localhost only.
//
//   node scripts/dev-db.mjs [start|stop|status]
import { existsSync, mkdirSync } from "node:fs";
import { execFileSync, spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const dir = join(root, ".data", "pg");
const log = join(root, ".data", "pg.log");
const port = process.env.INK_PG_PORT ?? "54329";
const url = `postgres://inkwild@127.0.0.1:${port}/inkwild`;
const cmd = process.argv[2] ?? "start";
const quiet = { stdio: "ignore", windowsHide: true };

function running() {
  try {
    execFileSync("pg_ctl", ["-D", dir, "status"], quiet);
    return true;
  } catch {
    return false;
  }
}

function ready() {
  try {
    execFileSync("pg_isready", ["-h", "127.0.0.1", "-p", port, "-d", "postgres", "-U", "inkwild"], quiet);
    return true;
  } catch {
    return false;
  }
}

if (cmd === "stop") {
  if (running()) execFileSync("pg_ctl", ["-D", dir, "stop", "-m", "fast", "-t", "20"], quiet);
  console.log("stopped");
  process.exit(0);
}
if (cmd === "status") {
  console.log(running() ? (ready() ? `ready: ${url}` : "starting") : "stopped");
  process.exit(0);
}

if (!existsSync(join(dir, "PG_VERSION"))) {
  mkdirSync(dir, { recursive: true });
  execFileSync("initdb", ["-D", dir, "-U", "inkwild", "--auth=trust", "-E", "UTF8", "--no-locale"], { stdio: "inherit" });
}
if (!running()) {
  // Detached, no inherited pipes: the server outlives this script.
  spawn("pg_ctl", ["-D", dir, "-l", log, "-o", `-p ${port} -c listen_addresses=localhost`, "start"], { ...quiet, detached: true }).unref();
}
const deadline = Date.now() + 90_000;
while (!ready()) {
  if (Date.now() > deadline) {
    console.error(`PostgreSQL did not become ready; see ${log}`);
    process.exit(1);
  }
  await new Promise((r) => setTimeout(r, 500));
}
try {
  execFileSync("createdb", ["-h", "127.0.0.1", "-p", port, "-U", "inkwild", "inkwild"], quiet);
} catch {
  /* already exists */
}
console.log(`DATABASE_URL=${url}`);
