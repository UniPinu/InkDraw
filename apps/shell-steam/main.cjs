// Inkwild's Steam shell: the same web client, served from disk over a
// privileged app:// scheme (so the module worker and the WASM core load as on
// the web), plus Steamworks for achievements and the overlay.
//
//   electron .            run the built client (apps/client/dist)
//   electron . --smoke    load, report, quit (CI check)
//   INKWILD_URL=http://localhost:5178 electron .   point at the dev server

const { app, BrowserWindow, protocol, ipcMain, net } = require("electron");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

const DIST = path.resolve(__dirname, "../client/dist");
const SMOKE = process.argv.includes("--smoke");

protocol.registerSchemesAsPrivileged([
  { scheme: "app", privileges: { standard: true, secure: true, supportFetchAPI: true, corsEnabled: true, stream: true } },
]);

// Steamworks is optional: without Steam running (or outside Steam builds)
// the game simply runs without achievements.
let steam = null;
try {
  steam = require("steamworks.js").init(Number(process.env.STEAM_APP_ID ?? 480));
  require("steamworks.js").electronEnableSteamOverlay();
} catch (e) {
  console.log(`[shell] Steam unavailable: ${e.message}`);
}

const ACHIEVEMENTS = new Set(["FIRST_DISCOVERY", "FIRST_DUEL_WIN", "CREW_UP"]);
ipcMain.handle("inkwild:achievement", (_e, name) => {
  if (!steam || !ACHIEVEMENTS.has(name)) return false;
  try {
    return steam.achievement.activate(name);
  } catch {
    return false;
  }
});

app.whenReady().then(() => {
  protocol.handle("app", (req) => {
    const { pathname } = new URL(req.url);
    const rel = decodeURIComponent(pathname === "/" ? "/index.html" : pathname);
    const file = path.normalize(path.join(DIST, rel));
    if (!file.startsWith(DIST)) return new Response("forbidden", { status: 403 });
    return net.fetch(pathToFileURL(file).toString());
  });

  const win = new BrowserWindow({
    width: 1600,
    height: 900,
    backgroundColor: "#e9e3d5",
    show: !SMOKE,
    title: "Inkwild",
    webPreferences: { preload: path.join(__dirname, "preload.cjs"), contextIsolation: true, sandbox: true },
  });
  win.removeMenu();
  const url = process.env.INKWILD_URL ?? "app://inkwild/";
  win.loadURL(url);

  if (SMOKE) {
    // Wait for the WASM core to report its first frame, then quit.
    win.webContents.on("did-finish-load", async () => {
      const deadline = Date.now() + 20000;
      while (Date.now() < deadline) {
        const status = await win.webContents.executeJavaScript("document.querySelector('.status')?.innerText ?? ''").catch(() => "");
        if (/core \d/.test(status)) {
          console.log(`[smoke] ok: ${status.replace(/\s+/g, " ").trim()}`);
          app.exit(0);
          return;
        }
        await new Promise((r) => setTimeout(r, 250));
      }
      console.log("[smoke] FAILED: the client never reported its core");
      app.exit(1);
    });
  }
});

app.on("window-all-closed", () => app.quit());
