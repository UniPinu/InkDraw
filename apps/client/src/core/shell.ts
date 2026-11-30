// The platform shells: the same client on the web, in Capacitor (iOS,
// Android) and in Electron (Steam). Everything here degrades to nothing on
// plain web.

interface SteamShell {
  platform: "steam";
  unlockAchievement(name: string): Promise<boolean>;
}

interface CapacitorGlobal {
  isNativePlatform(): boolean;
  Plugins?: { Haptics?: { impact(o: { style: string }): Promise<void> }; Share?: { share(o: { title?: string; url: string }): Promise<void> } };
}

const w = window as unknown as { inkwildShell?: SteamShell; Capacitor?: CapacitorGlobal };

export const platform: "steam" | "ios-android" | "web" = w.inkwildShell?.platform === "steam" ? "steam" : w.Capacitor?.isNativePlatform() ? "ios-android" : "web";

export type Achievement = "FIRST_DISCOVERY" | "FIRST_DUEL_WIN" | "CREW_UP";

export function unlock(a: Achievement) {
  void w.inkwildShell?.unlockAchievement(a).catch(() => {});
}

/** A light tap when a drawing comes alive. */
export function haptic() {
  const h = w.Capacitor?.Plugins?.Haptics;
  if (h) void h.impact({ style: "LIGHT" }).catch(() => {});
  else if ("vibrate" in navigator) navigator.vibrate?.(12);
}

/** Share a link through the native share sheet where there is one. */
export async function shareLink(title: string, url: string): Promise<"shared" | "copied"> {
  const share = w.Capacitor?.Plugins?.Share;
  try {
    if (share) {
      await share.share({ title, url });
      return "shared";
    }
    if (platform === "web" && navigator.share && matchMedia("(pointer: coarse)").matches) {
      await navigator.share({ title, url });
      return "shared";
    }
  } catch {
    /* cancelled: fall back to copying */
  }
  await navigator.clipboard?.writeText(url).catch(() => {});
  return "copied";
}
