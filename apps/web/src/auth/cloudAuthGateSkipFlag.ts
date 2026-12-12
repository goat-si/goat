/** Remembers on this browser that the person chose to use GOAT here without signing in. */
export const CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY = "goat2.authGate.skippedLocal";

export function readSkippedLocalFlag(): boolean {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      return window.localStorage.getItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY) === "1";
    }
  } catch {
    // Ignore storage access errors in restricted sandboxes.
  }
  return false;
}

export function writeSkippedLocalFlag(skipped: boolean): void {
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      if (skipped) {
        window.localStorage.setItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY, "1");
      } else {
        window.localStorage.removeItem(CLOUD_AUTH_GATE_SKIPPED_STORAGE_KEY);
      }
    }
  } catch {
    // Ignore storage access errors in restricted sandboxes.
  }
}
