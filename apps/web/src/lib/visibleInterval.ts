// An interval that runs only while the page is visible (document.visibilityState): a hidden window, a minimized app or a
// background tab stops it, so a page left open in the background stops polling its host. When the page shows again the
// callback runs once at once (to catch up on what it missed; `onShow` instead when given) and the interval starts over.
// Without a document (node, workers) it is a plain interval. Returns the stop function.
//
// Known limit: Electron reports the page visible while background throttling is off (an active screen capture), so a
// hidden window that is being captured keeps polling.
export function visibleInterval(callback: () => void, ms: number, options: { readonly onShow?: () => void } = {}): () => void {
  const doc = typeof document === "undefined" ? null : document;
  let timer: ReturnType<typeof setInterval> | null = null;
  let stopped = false;
  const start = () => {
    // The catch-up run on show may be the one that stops the interval.
    if (timer === null && !stopped) timer = setInterval(callback, ms);
  };
  const stop = () => {
    if (timer === null) return;
    clearInterval(timer);
    timer = null;
  };
  if (!doc) {
    start();
    return stop;
  }
  const onVisibilityChange = () => {
    if (doc.visibilityState === "hidden") {
      stop();
    } else if (timer === null) {
      (options.onShow ?? callback)();
      start();
    }
  };
  if (doc.visibilityState !== "hidden") start();
  doc.addEventListener("visibilitychange", onVisibilityChange);
  return () => {
    stopped = true;
    doc.removeEventListener("visibilitychange", onVisibilityChange);
    stop();
  };
}

// setTimeout for a retry that asks the host again: due while the page is hidden, it waits and runs once when the page shows,
// so a retry that rearms itself does not keep a hidden window working. Returns the cancel function.
export function visibleTimeout(callback: () => void, ms: number): () => void {
  const doc = typeof document === "undefined" ? null : document;
  const onVisibilityChange = () => {
    if (doc?.visibilityState === "hidden") return;
    doc?.removeEventListener("visibilitychange", onVisibilityChange);
    callback();
  };
  const timer = setTimeout(() => {
    if (doc?.visibilityState === "hidden") doc.addEventListener("visibilitychange", onVisibilityChange);
    else callback();
  }, ms);
  return () => {
    clearTimeout(timer);
    doc?.removeEventListener("visibilitychange", onVisibilityChange);
  };
}
