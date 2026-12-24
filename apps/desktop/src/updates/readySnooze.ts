export interface ReadySnooze { readonly version: string; readonly untilMs: number }

export function createReadySnooze(options: {
  now?: () => number;
  setTimer?: (callback: () => void, delay: number) => unknown;
  clearTimer?: (timer: unknown) => void;
  notify: (state: ReadySnooze | null) => void;
}) {
  const now = options.now ?? Date.now;
  const setTimer = options.setTimer ?? ((callback, delay) => setTimeout(callback, delay));
  const clearTimer = options.clearTimer ?? ((timer) => clearTimeout(timer as ReturnType<typeof setTimeout>));
  let state: ReadySnooze | null = null;
  let timer: unknown;
  let disposed = false;
  const expire = () => {
    if (disposed || state === null) return;
    const remaining = state.untilMs - now();
    if (remaining > 0) { timer = setTimer(expire, remaining); return; }
    state = null;
    timer = undefined;
    options.notify(null);
  };
  return {
    get(): ReadySnooze | null { return state; },
    snooze(version: string): ReadySnooze {
      if (timer !== undefined) clearTimer(timer);
      state = { version, untilMs: now() + 86_400_000 };
      timer = setTimer(expire, 86_400_000);
      options.notify(state);
      return state;
    },
    dispose(): void { disposed = true; if (timer !== undefined) clearTimer(timer); timer = undefined; },
  };
}
