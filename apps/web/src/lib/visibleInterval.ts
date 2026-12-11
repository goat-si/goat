// An interval that runs only while the page is visible (document.visibilityState): a hidden window, a minimized app or a
// background tab stops it, so a page left open in the background stops polling its host. When the page shows again the
// callback runs once at once (to catch up on what it missed) and the interval starts over. Without a document (node,
// workers) it is a plain interval. Returns the stop function.
export function visibleInterval(callback: () => void, ms: number): () => void {
  const doc = typeof document === "undefined" ? null : document;
  let timer: ReturnType<typeof setInterval> | null = null;
  const start = () => {
    if (timer === null) timer = setInterval(callback, ms);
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
      callback();
      start();
    }
  };
  if (doc.visibilityState !== "hidden") start();
  doc.addEventListener("visibilitychange", onVisibilityChange);
  return () => {
    doc.removeEventListener("visibilitychange", onVisibilityChange);
    stop();
  };
}
