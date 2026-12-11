// Layer 4 of appearance recovery: boot safe mode. `theme-boot.js` decides before any app style loads
// (`?safeAppearance=1`, the Desktop `--safe-mode` flag, or three unfinished boots with a custom look) and sets
// `data-safe-appearance` on <html>; while it is set, the palette, theme CSS and layout appliers paint the default
// look. This module reads that decision, ends it, and marks a boot healthy.

export const SAFE_APPEARANCE_ATTRIBUTE = "data-safe-appearance";
export const SAFE_APPEARANCE_SESSION_KEY = "goat2:safe-appearance";
export const APPEARANCE_BOOT_STRIKES_KEY = "goat2:appearance-boot-strikes";
/** A boot that ran this long without crashing clears the strike count. */
export const APPEARANCE_BOOT_HEALTHY_MS = 10_000;

export type SafeAppearanceReason = "requested" | "crash-loop";

export function safeAppearanceReason(): SafeAppearanceReason | null {
  if (typeof document === "undefined" || !document.documentElement) return null;
  const value = document.documentElement.getAttribute(SAFE_APPEARANCE_ATTRIBUTE);
  if (value === "crash-loop") return "crash-loop";
  return value === null ? null : "requested";
}

export function isSafeAppearance(): boolean {
  return safeAppearanceReason() !== null;
}

let healthyTimer: ReturnType<typeof setTimeout> | null = null;

/** Clears the boot strike count once this boot has run [APPEARANCE_BOOT_HEALTHY_MS]. Idempotent. */
export function scheduleAppearanceBootHealthy(delayMs = APPEARANCE_BOOT_HEALTHY_MS): void {
  if (healthyTimer !== null || typeof window === "undefined") return;
  healthyTimer = setTimeout(() => {
    try {
      window.localStorage.removeItem(APPEARANCE_BOOT_STRIKES_KEY);
    } catch {
      // Storage unavailable: theme-boot.js counts nothing either.
    }
  }, delayMs);
}

/** Leaves safe mode: forgets the session flag and the strikes, drops the query flag and reloads. */
export function exitSafeAppearance(): void {
  if (typeof window === "undefined") return;
  try {
    window.sessionStorage.removeItem(SAFE_APPEARANCE_SESSION_KEY);
    window.localStorage.removeItem(APPEARANCE_BOOT_STRIKES_KEY);
  } catch {
    // Without storage the flag only lives in the URL, removed below.
  }
  const url = new URL(window.location.href);
  url.searchParams.delete("safeAppearance");
  window.location.replace(url.toString());
}

export function __resetSafeAppearanceForTests(): void {
  if (healthyTimer !== null) clearTimeout(healthyTimer);
  healthyTimer = null;
}
