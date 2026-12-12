export function createRenderScheduler(
  render: () => void,
  request: (callback: FrameRequestCallback) => number = requestAnimationFrame,
  cancel: (id: number) => void = cancelAnimationFrame,
) {
  let pending: number | null = null;
  let disposed = false;
  let paused = typeof document !== "undefined" && document.hidden;
  let dirty = false;
  function schedule() {
    if (disposed || paused || pending !== null) return;
    pending = request(() => {
      pending = null;
      if (!disposed && !paused) render();
    });
  }
  function setPaused(value: boolean) {
    if (disposed || paused === value) return;
    paused = value;
    if (paused && pending !== null) {
      cancel(pending);
      pending = null;
      dirty = true;
    } else if (!paused && dirty) {
      dirty = false;
      schedule();
    }
  }
  const onVisibility = () => setPaused(document.hidden);
  if (typeof document !== "undefined") document.addEventListener("visibilitychange", onVisibility);
  return {
    invalidate() {
      if (disposed) return;
      if (paused) { dirty = true; return; }
      schedule();
    },
    setPaused,
    dispose() {
      disposed = true;
      if (pending !== null) cancel(pending);
      pending = null;
      if (typeof document !== "undefined") document.removeEventListener("visibilitychange", onVisibility);
    },
  };
}
