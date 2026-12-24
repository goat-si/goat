// The browser's localStorage without throwing: storage access can throw (privacy mode, sandboxed frames).

/** window.localStorage, else the global localStorage (a test or worker scope), else null when neither is usable. */
export function getLocalStorageSafe(): Storage | null {
  try {
    if (typeof window !== "undefined" && window.localStorage) return window.localStorage;
    if (typeof localStorage !== "undefined") return localStorage;
  } catch {
    // Restricted storage environment
  }
  return null;
}

/** window.localStorage, or null with no window or when reading it throws. */
export function windowLocalStorage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}
