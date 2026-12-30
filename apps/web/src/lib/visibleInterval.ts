// Pause polling while hidden and catch up once on return.
// Electron still reports captured windows as visible when background throttling is off, so polling continues.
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
