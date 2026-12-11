let holders = 0;
let pending: Promise<void> | null = null;
let queue: Promise<void> = Promise.resolve();

export type CaptureRelease = (() => void) & { ready: Promise<void> };

export function hasSecretCaptureGuard(): boolean {
  const host = globalThis as unknown as { expo?: { modules?: { GoatNativeControls?: { setSecureWindow?: (active: boolean) => Promise<void> } } } };
  return typeof host.expo?.modules?.GoatNativeControls?.setSecureWindow === "function";
}

export function acquireSecretCaptureGuard(): CaptureRelease {
  const host = globalThis as unknown as { expo?: { modules?: { GoatNativeControls?: { setSecureWindow?: (active: boolean) => Promise<void> } } } };
  const setSecureWindow = host.expo?.modules?.GoatNativeControls?.setSecureWindow;
  if (holders++ === 0) {
    // The preceding release must finish before a new acquisition begins.
    pending = queue.then(() => setSecureWindow?.(true));
    queue = pending.catch(() => {});
  }
  const ready = pending!;
  let released = false;
  const release = (() => {
    if (released) return;
    released = true;
    if (--holders === 0) {
      queue = queue.then(() => setSecureWindow?.(false)).catch(() => {
        console.warn("Could not clear screen capture protection.");
      });
      pending = null;
    }
  }) as CaptureRelease;
  release.ready = ready;
  return release;
}
