// Busy main-process work stalls the preload's synchronous host lookup. Defer each task to its own
// turn after paint, with a deadline from window creation in case the page never loads.

export const FIRST_PAINT_CAP_MS = 10_000;

export interface AfterFirstPaintOptions {
  readonly capMs: number;
  readonly now: () => number;
  readonly setTimer: (callback: () => void, ms: number) => unknown;
  readonly clearTimer: (handle: unknown) => void;
  /** Runs callback on a later macrotask (setImmediate in the main process). */
  readonly defer: (callback: () => void) => void;
  readonly log: (line: string) => void;
}

export interface AfterFirstPaint {
  /** The first app window exists: start the cap. Later calls do nothing. */
  arm(): void;
  painted(signal: string): void;
  run(name: string, task: () => void): void;
  cancel(): void;
  readonly isPainted: boolean;
}

export function createAfterFirstPaint(options: AfterFirstPaintOptions): AfterFirstPaint {
  const held: Array<{ readonly name: string; readonly task: () => void }> = [];
  let open = false;
  let armedAt: number | null = null;
  let capTimer: unknown = null;
  let cancelled = false;

  const schedule = (name: string, task: () => void) => {
    options.defer(() => {
      if (cancelled) return;
      try {
        task();
      } catch (error) {
        options.log(`boot: deferred ${name} failed: ${String(error)}`);
      }
    });
  };
  const openGate = () => {
    open = true;
    if (capTimer !== null) options.clearTimer(capTimer);
    capTimer = null;
    for (const { name, task } of held.splice(0)) schedule(name, task);
  };

  return {
    arm() {
      if (open || cancelled || armedAt !== null) return;
      armedAt = options.now();
      capTimer = options.setTimer(() => {
        capTimer = null;
        if (open) return;
        options.log(`boot: no app window painted within ${options.capMs} ms; running deferred startup work now`);
        openGate();
      }, options.capMs);
    },
    painted(signal) {
      if (open || cancelled) return;
      options.log(
        armedAt === null
          ? `boot: first app window painted (${signal})`
          : `boot: first app window painted (${signal}) ${Math.round(options.now() - armedAt)} ms after it was created`,
      );
      openGate();
    },
    run(name, task) {
      if (cancelled) return;
      if (open) schedule(name, task);
      else held.push({ name, task });
    },
    cancel() {
      cancelled = true;
      held.length = 0;
      if (capTimer !== null) options.clearTimer(capTimer);
      capTimer = null;
    },
    get isPainted() {
      return open;
    },
  };
}

