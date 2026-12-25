/**
 * Shared zero-exfiltration sandbox hardening and flicker-free double-rAF reveal helpers
 * for untrusted artifact iframes and WebViews across Web, Desktop, and Mobile. The script that runs inside those frames is
 * in `sandboxLockdown.ts` (`@goat2/client/sandbox-lockdown`).
 */

/**
 * Strict iframe `allow` attribute permissions policy denying hardware, sensor, clipboard,
 * payment, and capture features inside untrusted artifact and live-html frames.
 */
export const ARTIFACT_IFRAME_PERMISSIONS_POLICY = [
  "accelerometer 'none'",
  "autoplay 'none'",
  "bluetooth 'none'",
  "camera 'none'",
  "clipboard-read 'none'",
  "clipboard-write 'none'",
  "display-capture 'none'",
  "encrypted-media 'none'",
  "fullscreen 'none'",
  "gamepad 'none'",
  "geolocation 'none'",
  "gyroscope 'none'",
  "hid 'none'",
  "idle-detection 'none'",
  "local-fonts 'none'",
  "magnetometer 'none'",
  "microphone 'none'",
  "midi 'none'",
  "payment 'none'",
  "picture-in-picture 'none'",
  "publickey-credentials-create 'none'",
  "publickey-credentials-get 'none'",
  "screen-wake-lock 'none'",
  "serial 'none'",
  "storage-access 'none'",
  "usb 'none'",
  "web-share 'none'",
  "window-management 'none'",
  "xr-spatial-tracking 'none'",
].join("; ");

export type AnimationFrameCallback = (timestamp: number) => void;

export interface DoubleRafScheduler {
  readonly requestAnimationFrame: (callback: AnimationFrameCallback) => number;
  readonly cancelAnimationFrame: (handle: number) => void;
}

interface GlobalWithRaf {
  readonly requestAnimationFrame?: (callback: AnimationFrameCallback) => number;
  readonly cancelAnimationFrame?: (handle: number) => void;
}

/**
 * Defers revealing a newly loaded artifact frame or WebView across two animation frames
 * so the browser/WebView completes layout and first paint before opacity transitions to 1,
 * eliminating white/unstyled flash. Returns a cleanup function that cancels pending frames.
 */
export function scheduleDoubleRafReveal(
  onReveal: () => void,
  scheduler?: DoubleRafScheduler,
): () => void {
  const host = globalThis as unknown as GlobalWithRaf;
  const raf =
    scheduler?.requestAnimationFrame ??
    (typeof host.requestAnimationFrame === "function"
      ? host.requestAnimationFrame.bind(globalThis)
      : null);
  const caf =
    scheduler?.cancelAnimationFrame ??
    (typeof host.cancelAnimationFrame === "function"
      ? host.cancelAnimationFrame.bind(globalThis)
      : null);

  if (raf === null) {
    onReveal();
    return () => {};
  }

  let cancelled = false;
  let frame1: number | null = null;
  let frame2: number | null = null;

  frame1 = raf(() => {
    frame1 = null;
    if (cancelled) return;
    frame2 = raf(() => {
      frame2 = null;
      if (cancelled) return;
      onReveal();
    });
  });

  return () => {
    cancelled = true;
    if (frame1 !== null && caf !== null) caf(frame1);
    if (frame2 !== null && caf !== null) caf(frame2);
    frame1 = null;
    frame2 = null;
  };
}
