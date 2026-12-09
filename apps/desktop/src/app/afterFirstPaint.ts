// SB-01: startup work the first frame does not need (the CLI shim sync, OS protocol-client registration) waits until
// the first app window painted (ready-to-show, or its page finished loading), so it never competes with the renderer's
// boot: the preload reads the host endpoint with a synchronous IPC, which waits whenever the main process is busy.
// A window that never paints (a failed load) must not hold that work back forever: the cap, counted from the first
// window's creation, opens the gate too. Each task then runs in its own macrotask, so the work never piles up inside
// the paint handler or one long main-process turn.

/** How long after the first window was created the held work runs even without a paint. */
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
  /** An app window painted for the first time (signal: ready-to-show or did-finish-load): run the held work. Later
   * calls do nothing. */
  painted(signal: string): void;
  /** Runs task once the first window painted (or the cap passed); on the next macrotask when that already happened. */
  run(name: string, task: () => void): void;
  /** The app is quitting: drop held and scheduled work and the cap timer; later run() calls do nothing. */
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

