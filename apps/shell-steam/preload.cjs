// The only bridge from the page to the shell: a tiny, explicit API.
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("inkwildShell", {
  platform: "steam",
  unlockAchievement: (name) => ipcRenderer.invoke("inkwild:achievement", String(name)),
});
