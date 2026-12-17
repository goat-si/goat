// A Go socket, pairing or speech dial needs a phone slot of its own (contract "Phone slots": 4 per phone key): the
// key's idle sessions at the node in the running Rust HTTP service give theirs back first (Go does the same for its own
// pool, socket.go:293, pairing.go:43; mobile Pen L2-E). The service is read from the Expo module table synchronously, so
// no module lookup or load starts for it, and a service a JS reload left running is reached too.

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

/** Before a Go dial of `noiseKey` to `nodeId`: frees that key's idle Rust HTTP sessions at the node, if a service runs. */
export function freeRustHttpSlotsBeforeGoDial(noiseKey: string, nodeId: string): Promise<void> {
  const native = runningRustHttp();
  if (native === null) return Promise.resolve();
  return boundedSlotWait(() => native.closeIdleForNode!(JSON.stringify({ noiseKey, nodeId })));
}

export function setRunningRustHttpForTests(native: RustHttpSlotsNative | null | undefined): void {
  override = native === undefined ? null : { native };
}

/** A pairing attempt's cancellation, as the Go dial it starts sees it. */
export interface GoDialGuard {
  readonly cancelled: () => boolean;
  /** Calls `fn` once when the attempt is cancelled (at once if it already is); returns an unsubscribe. */
  readonly onCancel: (fn: () => void) => () => void;
}

export class GoDialCancelledError extends Error {
  constructor() {
    super("pairing cancelled");
    this.name = "GoDialCancelledError";
  }
}

/** One guard per pairing attempt; `cancel` is synchronous, so a dial checked after it never starts. */
export function createGoDialGuard(): GoDialGuard & { cancel(): void } {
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

/** Settles with `work`, or rejects with GoDialCancelledError as soon as the guard is cancelled. */
export function untilCancelled<T>(work: Promise<T>, guard: GoDialGuard | undefined): Promise<T> {
  if (guard === undefined) return work;
  let stop = () => undefined as unknown;
  const cancelled = new Promise<never>((_, reject) => {
    stop = guard.onCancel(() => reject(new GoDialCancelledError()));
  });
  // The losing side may still settle; its result is not wanted and its failure is not reported.
  work.catch(() => undefined);
  cancelled.catch(() => undefined);
  return Promise.race([work, cancelled]).finally(() => stop());
}

/**
 * A pairing's Go dial (pair, the probe socket): frees the key's idle Rust HTTP slots at the node, loads GoatPen, then
 * checks the attempt once more, synchronously before `dial`. A cancel during either wait ends it at once, and Go is
 * never asked, so a cancelled pairing spends none of the invite's handshake budget.
 */
export async function dialGoAfterFreeingSlots<N, T>(
  target: { readonly noiseKey: string; readonly nodeId: string },
  guard: GoDialGuard | undefined,
  load: () => Promise<N>,
  dial: (native: N) => Promise<T>,
): Promise<T> {
  if (guard?.cancelled()) throw new GoDialCancelledError();
  await untilCancelled(freeRustHttpSlotsBeforeGoDial(target.noiseKey, target.nodeId), guard);
  if (guard?.cancelled()) throw new GoDialCancelledError();
  const native = await untilCancelled(load(), guard);
  if (guard?.cancelled()) throw new GoDialCancelledError();
  return dial(native);
}

/**
 * Before a Rust dial of `noiseKey` to `nodeId` in a process that made Go dials: frees that key's idle sessions at the
 * node in Go's HTTP pool (Rust frees its own natively), bounded like every slot wait.
 */
export function freeGoHttpSlotsBeforeRustDial(
  noiseKey: string,
  nodeId: string,
  load: () => Promise<{ closeIdleTunnelSessionsForNode(noiseKey: string, nodeId: string): Promise<unknown> }>,
): Promise<void> {
  return boundedSlotWait(async () => (await load()).closeIdleTunnelSessionsForNode(noiseKey, nodeId));
}
