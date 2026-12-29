// Perf-R1: wires the idle memory reclaimer (idleMemoryReclaim.ts) to the app's own windows. main.ts attaches every app
// window and routes the two renderer channels here; nothing else reaches it.
//
// - Candidates: the window hiding, minimizing or losing focus, and the trusted page's goat2:renderer-activity signals
//   (thread switch, closed panel, stream busy/idle). Input events only hold an armed timer back.
// - Samples: main asks the window's preload over goat2:renderer-memory-probe and takes the goat2:renderer-memory-sample
//   answer only from that window's own top frame, while main trusts the page (main.ts trustedInvoke), for an id it asked
//   for. An unanswered probe gives up after RECLAIM_PROBE_TIMEOUT_MS (a timer that exists only while a probe is out).
// - Full reclaim: first the page drops its own caches (probe op "flush-caches", apps/web/src/lib/idleMemoryReclaim.ts),
//   because a GC keeps whatever they still reference. A page that does not answer within RECLAIM_FLUSH_TIMEOUT_MS is
//   collected as it is. Then HeapProfiler.collectGarbage over this page's own webContents.debugger (a V8 full GC, which
//   traces Oilpan through the unified heap). No --js-flags / --expose-gc switch is ever set, so no other renderer (a guest
//   <webview> in a browser partition included) gets a GC hook, and guestPreload.cts has no reclaim channel.
import {
  IDLE_RECLAIM,
  createIdleMemoryReclaimer,
  parseMemorySample,
  parseRendererActivity,
  type IdleMemoryReclaimer,
  type IdleReclaimClock,
  type IdleReclaimOutcome,
  type RendererMemorySample,
} from "./idleMemoryReclaim.ts";

export interface ReclaimProbeRequest {
  readonly id: number;
  readonly op: "sample" | "clear-web-cache" | "flush-caches";
}

/** How long main waits for the preload's sample before it skips the reclaim. */
export const RECLAIM_PROBE_TIMEOUT_MS = 5_000;
/** How long main waits for the page to drop its caches before it collects without them. */
export const RECLAIM_FLUSH_TIMEOUT_MS = 250;

export interface ReclaimDebuggerLike {
  isAttached(): boolean;
  attach(protocolVersion?: string): void;
  detach(): void;
  sendCommand(method: string): Promise<unknown>;
}

export interface ReclaimWebContentsLike {
  readonly mainFrame: unknown;
  readonly debugger: ReclaimDebuggerLike;
  isDestroyed(): boolean;
  send(channel: string, ...args: unknown[]): void;
  on(event: "input-event" | "did-navigate", listener: () => void): unknown;
}

export interface ReclaimWindowLike {
  readonly webContents: ReclaimWebContentsLike;
  isDestroyed(): boolean;
  isVisible(): boolean;
  isMinimized(): boolean;
  on(event: "hide" | "show" | "minimize" | "restore" | "blur" | "focus", listener: () => void): unknown;
  once(event: "closed", listener: () => void): unknown;
}

export interface ReclaimIpcEvent {
  readonly sender: unknown;
  readonly senderFrame: unknown;
}

export interface IdleMemoryReclaimOptions<E extends ReclaimIpcEvent> {
  /** idleReclaimEnabled(process.env): false behind GOAT2_RENDERER_IDLE_RECLAIM=0. */
  readonly enabled: boolean;
  readonly log: (line: string) => void;
  /** main.ts trustedInvoke: a live app window's current top frame on the app's origin. */
  readonly trusted: (event: E) => boolean;
  /** Sends goat2:renderer-memory-probe to the window's page. */
  readonly sendProbe: (contents: ReclaimWebContentsLike, request: ReclaimProbeRequest) => void;
  /** Optional hook fired after a renderer completes a full reclaim pass (coordinates main V8 reclaim). */
  readonly onFullReclaim?: () => void;
  /** Optional hook fired when an attached app window hides or minimizes (coordinates main V8 reclaim). */
  readonly onWindowHidden?: () => void;
  readonly clock?: IdleReclaimClock;
}

export interface IdleMemoryReclaim<E extends ReclaimIpcEvent> {
  attach(win: ReclaimWindowLike): void;
  /** goat2:renderer-activity */
  activity(event: E, payload: unknown): void;
  /** goat2:renderer-memory-sample */
  sample(event: E, payload: unknown): void;
  /**
   * Pressure-driven reclaim across all live attached windows (H-23 watchdog); answers how many gave memory back now. A
   * warning clears a web cache worth clearing. Critical runs each window's full reclaim within that window's cooldown.
   */
  reclaimOnMemoryPressure(severity: "warning" | "critical"): Promise<number>;
  reclaimerFor(contents: unknown): IdleMemoryReclaimer | null;
}

const realClock: IdleReclaimClock = {
  now: () => performance.now(),
  setTimer: (run, ms) => setTimeout(run, ms),
  clearTimer: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

const mib = (bytes: number): string => (bytes / (1024 * 1024)).toFixed(1);

function describeOutcome(outcome: IdleReclaimOutcome): string | null {
  if (outcome.kind === "skipped") return null;
  const heap = (s: RendererMemorySample | null) => (s === null ? "?" : mib(s.heapUsedBytes));
  const blink = (s: RendererMemorySample | null) => (s === null ? "?" : mib(s.blinkAllocatedBytes));
  const sizes = "heap " + heap(outcome.before) + "->" + heap(outcome.after) + " MiB, blink " + blink(outcome.before) + "->" + blink(outcome.after) + " MiB";
  if (outcome.kind === "web-cache") {
    return "idle reclaim: web cache (" + outcome.gates.join(", ") + "), " + sizes + (outcome.deferredFull ? ", full GC waits for the stream to go idle" : "");
  }
  return (
    "idle reclaim: full (" + outcome.gates.join(", ") + ") in " + Math.round(outcome.durationMs) + " ms" +
    (outcome.gcCollected ? "" : " without GC") + ", " + sizes + ", next not before " + Math.round(outcome.cooldownMs / 1000) + " s"
  );
}

interface Entry {
  readonly contents: ReclaimWebContentsLike;
  readonly reclaimer: IdleMemoryReclaimer;
  readonly pending: Map<number, (answer: unknown) => void>;
  flushUnansweredLogged: boolean;
}

export function createIdleMemoryReclaim<E extends ReclaimIpcEvent>(options: IdleMemoryReclaimOptions<E>): IdleMemoryReclaim<E> {
  const clock = options.clock ?? realClock;
  const entries = new Map<unknown, Entry>();
  if (!options.enabled) options.log("idle reclaim: off (GOAT2_RENDERER_IDLE_RECLAIM=0)");
  let probeSeq = 0;

  /** The page's answer to one request; null when it did not come in time. */
  const ask = (entry: Pick<Entry, "contents" | "pending">, op: ReclaimProbeRequest["op"], timeoutMs: number): Promise<unknown> =>
    new Promise((resolve) => {
      if (entry.contents.isDestroyed()) {
        resolve(null);
        return;
      }
      probeSeq += 1;
      const id = probeSeq;
      const timer = clock.setTimer(() => settle(null), timeoutMs);
      function settle(answer: unknown): void {
        clock.clearTimer(timer);
        entry.pending.delete(id);
        resolve(answer);
      }
      entry.pending.set(id, settle);
      try {
        options.sendProbe(entry.contents, { id, op });
      } catch {
        settle(null);
      }
    });
  const probe = async (entry: Entry, op: "sample" | "clear-web-cache"): Promise<RendererMemorySample | null> =>
    parseMemorySample(await ask(entry, op, RECLAIM_PROBE_TIMEOUT_MS));

  const collectGarbage = async (entry: Entry): Promise<boolean> => {
    const { contents } = entry;
    const flushed = await ask(entry, "flush-caches", RECLAIM_FLUSH_TIMEOUT_MS);
    // The window may have closed before or while the page was asked.
    if (contents.isDestroyed()) return false;
    if (flushed === null) {
      if (!entry.flushUnansweredLogged) {
        entry.flushUnansweredLogged = true;
        options.log("idle reclaim: cache flush unanswered");
      }
    } else {
      entry.flushUnansweredLogged = false;
    }
    const debuggerApi = contents.debugger;
    // Another part of the app may hold this page's debugger: use it and leave it attached.
    const owned = !debuggerApi.isAttached();
    try {
      if (owned) debuggerApi.attach("1.3");
      await debuggerApi.sendCommand("HeapProfiler.collectGarbage");
      try {
        await debuggerApi.sendCommand("Memory.purgeMemory");
      } catch {
        // Best-effort Blink/PartitionAlloc cache purge; HeapProfiler.collectGarbage already ran.
      }
      return true;
    } catch (error) {
      options.log("idle reclaim: full GC unavailable: " + String(error));
      return false;
    } finally {
      if (owned) {
        try {
          if (debuggerApi.isAttached()) debuggerApi.detach();
        } catch {
          // The page is gone; nothing to detach from.
        }
      }
    }
  };

  /** The window's entry, when the event came from its own top frame and main trusts the page. */
  const trustedEntry = (event: E): Entry | null => {
    if (!options.enabled) return null;
    const entry = entries.get(event.sender);
    if (entry === undefined || event.senderFrame !== entry.contents.mainFrame) return null;
    return options.trusted(event) ? entry : null;
  };

  return {
    attach(win) {
      if (!options.enabled || win.isDestroyed()) return;
      const contents = win.webContents;
      if (entries.has(contents)) return;
      const pending: Entry["pending"] = new Map();
      const entry: Entry = {
        contents,
        pending,
        flushUnansweredLogged: false,
        reclaimer: createIdleMemoryReclaimer({
          clock,
          initiallyHidden: !win.isVisible() || win.isMinimized(),
          ports: {
            sample: () => probe(entry, "sample"),
            clearWebCache: () => probe(entry, "clear-web-cache"),
            collectGarbage: () => collectGarbage(entry),
          },
          onOutcome: (outcome) => {
            const line = describeOutcome(outcome);
            if (line !== null) options.log(line);
            if (outcome.kind === "full") options.onFullReclaim?.();
          },
          onError: (error) => options.log("idle reclaim failed: " + String(error)),
        }),
      };
      entries.set(contents, entry);
      const { reclaimer } = entry;
      const onHidden = () => {
        reclaimer.candidate("window-hidden");
        options.onWindowHidden?.();
      };
      win.on("hide", onHidden);
      win.on("minimize", onHidden);
      win.on("blur", () => reclaimer.candidate("window-blur"));
      for (const shown of ["show", "restore", "focus"] as const) win.on(shown, () => reclaimer.setHidden(false));
      contents.on("input-event", () => reclaimer.recordUserInput());
      contents.on("did-navigate", () => reclaimer.resetRenderer());
      win.once("closed", () => {
        reclaimer.dispose();
        for (const settle of [...pending.values()]) settle(null);
        entries.delete(contents);
      });
    },
    activity(event, payload) {
      const kind = parseRendererActivity(payload);
      if (kind === null) return;
      trustedEntry(event)?.reclaimer.activity(kind);
    },
    sample(event, payload) {
      const entry = trustedEntry(event);
      if (entry === null || typeof payload !== "object" || payload === null) return;
      const settle = entry.pending.get((payload as { readonly id?: unknown }).id as number);
      settle?.(payload);
    },
    async reclaimOnMemoryPressure(severity) {
      if (!options.enabled || entries.size === 0) return 0;
      let count = 0;
      for (const entry of [...entries.values()]) {
        if (entry.contents.isDestroyed()) continue;
        if (severity === "critical") {
          if (await entry.reclaimer.pressure()) count += 1;
          continue;
        }
        const held = await probe(entry, "sample");
        if (held === null || entry.contents.isDestroyed()) continue;
        const flushed = await ask(entry, "flush-caches", RECLAIM_FLUSH_TIMEOUT_MS);
        if (entry.contents.isDestroyed()) continue;
        if (flushed !== null) entry.flushUnansweredLogged = false;
        let clearedWebCache = false;
        if (held.webCacheReclaimableBytes >= IDLE_RECLAIM.webCacheBytes) {
          const cleared = await probe(entry, "clear-web-cache");
          if (entry.contents.isDestroyed()) continue;
          clearedWebCache = cleared !== null;
        }
        if (flushed !== null || clearedWebCache) count += 1;
      }
      return count;
    },
    reclaimerFor: (contents) => entries.get(contents)?.reclaimer ?? null,
  };
}
