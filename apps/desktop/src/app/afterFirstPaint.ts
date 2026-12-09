// SB-01: startup work the first frame does not need (the CLI shim sync, the updater's leftover sweep and restore, OS
// protocol-client registration) waits until the first app window painted, so it never competes with the renderer's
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
  /** An app window painted for the first time (ready-to-show): run the held work. Later calls do nothing. */
  painted(): void;
  /** Runs task once the first window painted (or the cap passed); on the next macrotask when that already happened. */
  run(name: string, task: () => void): void;
  readonly isPainted: boolean;
}

export function createAfterFirstPaint(options: AfterFirstPaintOptions): AfterFirstPaint {
  const held: Array<{ readonly name: string; readonly task: () => void }> = [];
  let open = false;
  let armedAt: number | null = null;
  let capTimer: unknown = null;

  const schedule = (name: string, task: () => void) => {
    options.defer(() => {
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
      if (open || armedAt !== null) return;
      armedAt = options.now();
      capTimer = options.setTimer(() => {
        capTimer = null;
        if (open) return;
        options.log(`boot: no app window painted within ${options.capMs} ms; running deferred startup work now`);
        openGate();
      }, options.capMs);
    },
    painted() {
      if (open) return;
      options.log(
        armedAt === null
          ? "boot: first app window painted"
          : `boot: first app window painted ${Math.round(options.now() - armedAt)} ms after it was created`,
      );
      openGate();
    },
    run(name, task) {
      if (open) schedule(name, task);
      else held.push({ name, task });
    },
    get isPainted() {
      return open;
    },
  };
}

