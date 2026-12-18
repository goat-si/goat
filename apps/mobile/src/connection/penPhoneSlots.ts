// A listed pairing dial (the Checking probe, the identity read) needs a phone slot of its own (contract "Phone slots": 4
// per phone key): the key's idle sessions at the node in the running Rust HTTP service give theirs back first (as Go did
// for its own pool, socket.go:293, pairing.go:43; mobile Pen L2-E). Rust machine and speech sockets and the service
// pairing free them natively. The service is read from the Expo module table synchronously, so no module lookup or load
// starts for it, and a service a JS reload left running is reached too.

interface RustHttpSlotsNative {
  readonly started?: () => unknown;
  readonly closeIdleForNode?: (requestJson: string) => Promise<unknown>;
}

/** How long a dial waits for the closes (the native side bounds its own wait at 1 s). */
export const FREE_PHONE_SLOTS_WAIT_MS = 1_500;

let override: { readonly native: RustHttpSlotsNative | null } | null = null;

function runningRustHttp(): RustHttpSlotsNative | null {
  try {
    const group = override
      ? override.native
      : ((globalThis as { expo?: { modules?: Record<string, unknown> | null } }).expo?.modules?.GoatPenRs as
          | { HttpMedia?: RustHttpSlotsNative }
          | undefined)?.HttpMedia;
    if (typeof group?.started !== "function" || typeof group.closeIdleForNode !== "function") return null;
    return group.started() === true ? group : null;
  } catch {
    return null;
  }
}

/** Waits for `call` at most FREE_PHONE_SLOTS_WAIT_MS; a failure only means nothing was freed. */
export function boundedSlotWait(call: () => Promise<unknown>): Promise<void> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const bound = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, FREE_PHONE_SLOTS_WAIT_MS);
  });
  let work: Promise<unknown>;
  try {
    work = call().catch(() => undefined);
  } catch {
    work = Promise.resolve();
  }
  return Promise.race([work.then(() => undefined), bound]).finally(() => clearTimeout(timer));
}

/** Before a listed dial of `noiseKey` to `nodeId`: frees that key's idle Rust HTTP sessions at the node, if a service runs. */
export function freeRustHttpSlotsBeforeDial(noiseKey: string, nodeId: string): Promise<void> {
  const native = runningRustHttp();
  if (native === null) return Promise.resolve();
  return boundedSlotWait(() => native.closeIdleForNode!(JSON.stringify({ noiseKey, nodeId })));
}

export function setRunningRustHttpForTests(native: RustHttpSlotsNative | null | undefined): void {
  override = native === undefined ? null : { native };
}

/** A pairing attempt's cancellation, as the dial it starts sees it. */
export interface PairDialGuard {
  readonly cancelled: () => boolean;
  /** Calls `fn` once when the attempt is cancelled (at once if it already is); returns an unsubscribe. */
  readonly onCancel: (fn: () => void) => () => void;
}

export class PairDialCancelledError extends Error {
  constructor() {
    super("pairing cancelled");
    this.name = "PairDialCancelledError";
  }
}

/** One guard per pairing attempt; `cancel` is synchronous, so a dial checked after it never starts. */
export function createPairDialGuard(): PairDialGuard & { cancel(): void } {
  let cancelled = false;
  const listeners = new Set<() => void>();
  return {
    cancelled: () => cancelled,
    onCancel(fn) {
      if (cancelled) {
        fn();
        return () => undefined;
      }
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    cancel() {
      if (cancelled) return;
      cancelled = true;
      for (const fn of [...listeners]) fn();
      listeners.clear();
    },
  };
}

/** Settles with `work`, or rejects with PairDialCancelledError as soon as the guard is cancelled. */
export function untilCancelled<T>(work: Promise<T>, guard: PairDialGuard | undefined): Promise<T> {
  if (guard === undefined) return work;
  let stop = () => undefined as unknown;
  const cancelled = new Promise<never>((_, reject) => {
    stop = guard.onCancel(() => reject(new PairDialCancelledError()));
  });
  // The losing side may still settle; its result is not wanted and its failure is not reported.
  work.catch(() => undefined);
  cancelled.catch(() => undefined);
  return Promise.race([work, cancelled]).finally(() => stop());
}
