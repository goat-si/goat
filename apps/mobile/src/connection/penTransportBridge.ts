import type * as PenModule from "./penNativeTypes";
import { currentPenActiveScope, subscribePenActiveScope, type PenActiveScope } from "./penActiveScope";
import { loadExpo } from "../native/lazyNativeModules";
import { MAX_ACTIVE_SOCKETS, isMachineSocketCapEnforced } from "./penSocketCap";
import { CODEC_SCHEMA_BINARY_V1 } from "./transportNegotiation";

/**
 * Stage 4 TypeScript adapter over the `GoatPenRs` native module's sync-only Rust Pen transport.
 *
 * Implements the socket transport shape (`PenSocketModule`, penNativeTypes.ts) that `PenSocket` and
 * `platform.ts` consume, including:
 * - Strict `(socketId, generation)` event fencing.
 * - `openSocket` Promise settlement ONLY on `onPenSocketOpen` (or rejection on pre-open close /
 *   cancel / lost-close open watchdog).
 * - Exact `penPaths.ts` refusal markers (`ERR_PEN_REFUSED: ERR_PEN_UNLISTED:` /
 *   `ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED:`) derived ONLY from authenticated `refusalReason`.
 * - SchemaBinary native adapter (`offerSchemaBinary` / `sendSchemaBinary`).
 * - Bounded 8 MiB FIFO early-event buffer between `onPenSocketOpen` and listener registration.
 * - Independent close/open settlement if native ever drops `onPenSocketClose`.
 * - The active scope (penActiveScope.ts): the open sockets of the focused thread's environment and
 *   the thread id go to the native frame batcher, which batches everything else on a longer window.
 */

const NATIVE_MODULE = "GoatPenRs";
export const MAX_EARLY_BUFFER_BYTES = 8 * 1024 * 1024;
export const DEFAULT_OPEN_WATCHDOG_GRACE_MS = 5_000;
export const DEFAULT_CLOSE_SETTLEMENT_GRACE_MS = 1_500;
const CLOSED_SLOT_RETENTION_MS = 30_000;

export interface RustPenOpenEvent {
  readonly socketId: string;
  readonly generation: number;
  readonly path: string;
}

export interface RustPenMessageEvent {
  readonly socketId: string;
  readonly generation: number;
  readonly data: string;
}

export interface RustPenMessagesEvent {
  readonly socketId: string;
  readonly generation: number;
  readonly frames: readonly string[];
}

export interface RustPenBinaryEvent {
  readonly socketId: string;
  readonly generation: number;
  readonly dataBase64: string;
}

export interface RustPenCloseEvent {
  readonly socketId: string;
  readonly generation: number;
  readonly code: number;
  readonly reason: string;
  readonly clean: boolean;
  readonly refusalReason?: string;
  readonly error?: string;
}

export interface RustPenActivityEvent {
  readonly socketId: string;
  readonly sequence: number;
  readonly frames: number;
  readonly bytes: number;
}

export interface RustPenNativeModule {
  readonly penTransportAvailable: () => boolean;
  readonly penOpenSocket: (options: {
    readonly socketId: string;
    readonly generation: number;
    readonly nodeId: string;
    readonly remoteNoisePub: string;
    readonly localNoiseKey: string;
    readonly localSignKey?: string;
    readonly relays: readonly string[];
    readonly fallbackRelays?: readonly string[];
    readonly direct?: readonly string[];
    readonly service: string;
    readonly wsPath: string;
    readonly timeoutMs: number;
  }) => boolean;
  readonly penCancelOpen: (socketId: string, generation: number) => boolean;
  readonly penSendText: (socketId: string, text: string) => boolean;
  readonly penSendBinary?: (socketId: string, dataBase64: string) => boolean;
  readonly penOfferSchemaBinary: (socketId: string, reqId: string) => boolean;
  /** Offers client_ws.zstd/1 (+ SchemaBinary when asked) on a Rust socket; absent before L2-E. */
  readonly penOfferClientWsZstd?: (socketId: string, reqId: string, includeSchemaBinary: boolean) => boolean;
  readonly penSendSchemaBinary: (socketId: string, text: string) => boolean;
  readonly penCloseSocket: (socketId: string, code: number, reason: string) => boolean;
  readonly penSocketPath: (socketId: string) => string;
  readonly penForgetRelayWinners: () => void;
  readonly penForgetNodeRelayWinner: (nodeId: string) => void;
  readonly penForgetDirectAddrs: (nodeId: string) => void;
  readonly penClearDirectAddrs: () => void;
  /** The relays compiled into this build's channel (goat2-client-ffi pen_compiled_relays); absent before L1-E. */
  readonly penCompiledRelays?: () => string[];
  /** The sockets and thread on screen for the native frame batcher; absent on an older GoatPenRs. */
  readonly penSetActiveScope?: (socketIds: readonly string[], threadId: string | null) => boolean;
  readonly penClearActiveScope?: () => boolean;
  readonly addListener: (
    eventName:
      | "onPenSocketOpen"
      | "onPenSocketMessage"
      | "onPenSocketMessages"
      | "onPenSocketBinary"
      | "onPenSocketClose"
      | "onTransportActivity",
    listener: (event: unknown) => void,
  ) => { remove(): void };
}

export type RustPenSocketAdapter = Pick<
  PenModule.PenSocketModule,
  | "openSocket"
  | "cancelOpen"
  | "sendText"
  | "closeSocket"
  | "socketPath"
  | "forgetDirectAddrs"
  | "clearDirectAddrs"
  | "forgetRelayWinners"
  | "forgetNodeRelayWinner"
  | "onSocketMessage"
  | "onSocketClose"
  | "onTransportActivity"
> & {
  readonly offerSchemaBinary: (socketId: string, reqId: string) => Promise<void>;
  readonly sendSchemaBinary: (socketId: string, text: string) => Promise<void>;
  /** This build's compiled relay list from Rust; null on an older GoatPenRs without the export; throws when broken. */
  readonly compiledRelays: () => readonly string[] | null;
  /**
   * Offers client_ws.zstd/1 on a Rust socket (transportNegotiation.ts ClientWsZstdNative); present only when the native
   * build has the Rust Z1 decoder (L2-E). Granted Z1 frames then arrive as their JSON text.
   */
  readonly offerClientWsZstd?: (socketId: string, reqId: string, offer: readonly string[]) => Promise<void>;
  /**
   * Sends one base64 PCM16 chunk on a speech socket (dictation and Live, `/ws/speech/...`) as a binary frame over
   * `penSendBinary`; Rust refuses it on any other route and above 16 KiB. Absent on a native build without the export.
   */
  readonly sendSpeech?: (socketId: string, pcmBase64: string) => Promise<void>;
  /**
   * Tells native which thread is on screen (null: none). Its environment's open sockets and the thread keep the short
   * batching window; re-sent whenever such a socket opens or closes. A no-op on a native build without the export.
   */
  readonly setActiveScope: (scope: PenActiveScope | null) => void;
  readonly disposeForTests: () => void;
};

interface SocketSlot {
  readonly socketId: string;
  readonly requestId: string;
  readonly generation: number;
  readonly environmentId: string;
  opened: boolean;
  closed: boolean;
  path: PenModule.SocketPathKind;
  openResolve?: (socketId: string) => void;
  openReject?: (error: Error) => void;
  openWatchdog?: ReturnType<typeof setTimeout>;
  closeWatchdog?: ReturnType<typeof setTimeout>;
  retentionTimer?: ReturnType<typeof setTimeout>;
  messageListener?: (event: { readonly socketId: string; readonly text: string }) => void;
  closeListener?: (event: {
    readonly socketId: string;
    readonly code: number;
    readonly reason: string;
    readonly clean: boolean;
    readonly error?: string;
  }) => void;
  earlyMessages: string[];
  earlyBytes: number;
  pendingClose?: {
    readonly code: number;
    readonly reason: string;
    readonly clean: boolean;
    readonly error?: string;
  };
}

function isRustPenNative(candidate: unknown): candidate is RustPenNativeModule {
  if (typeof candidate !== "object" || candidate === null) return false;
  const mod = candidate as Partial<Record<keyof RustPenNativeModule, unknown>>;
  if (typeof mod.penTransportAvailable !== "function") return false;
  try {
    if ((mod.penTransportAvailable as () => boolean)() !== true) return false;
  } catch {
    return false;
  }
  return (
    typeof mod.penOpenSocket === "function" &&
    typeof mod.penCancelOpen === "function" &&
    typeof mod.penSendText === "function" &&
    typeof mod.penOfferSchemaBinary === "function" &&
    typeof mod.penSendSchemaBinary === "function" &&
    typeof mod.penCloseSocket === "function" &&
    typeof mod.penSocketPath === "function" &&
    typeof mod.penForgetDirectAddrs === "function" &&
    typeof mod.penClearDirectAddrs === "function" &&
    typeof mod.penForgetRelayWinners === "function" &&
    typeof mod.penForgetNodeRelayWinner === "function" &&
    typeof mod.addListener === "function"
  );
}

/**
 * Formats a pre-open refusal/close into the exact CodedError shape `penPaths.ts:penFailureOf` and
 * `mobile-socket-governor.ts:isPenOverCapError` expect.
 *
 * SECURITY INVARIANT (P0): NEVER incorporates untrusted `event.reason` or `event.error` strings
 * into the error message. Authenticated refusal markers (`ERR_PEN_UNLISTED:` /
 * `ERR_PEN_UNREGISTERED:`) are emitted ONLY from the typed authenticated `event.refusalReason`
 * produced by Noise Message 2 `Refusal`.
 */
export function buildRustPenOpenError(event: RustPenCloseEvent): Error {
  const codeVal = event.code;
  if (event.refusalReason === "unlisted") {
    return Object.assign(
      new Error("ERR_PEN_REFUSED: ERR_PEN_UNLISTED: this device is no longer listed"),
      { code: "ERR_PEN_REFUSED" },
    );
  }
  if (event.refusalReason === "unregistered") {
    return Object.assign(
      new Error("ERR_PEN_REFUSED: ERR_PEN_UNREGISTERED: machine is not registered"),
      { code: "ERR_PEN_REFUSED" },
    );
  }
  if (event.refusalReason !== undefined || codeVal === 4401) {
    return Object.assign(new Error("ERR_PEN_REFUSED: machine refused connection"), {
      code: "ERR_PEN_REFUSED",
    });
  }
  if (codeVal === 4430) {
    return Object.assign(new Error("ERR_PEN_OVER_CAP: connection limit reached (4430)"), {
      code: "ERR_PEN_OVER_CAP",
    });
  }
  if (codeVal === 4404) {
    return Object.assign(new Error("ERR_PEN_OPEN: machine offline (4404)"), {
      code: "ERR_PEN_OPEN",
    });
  }
  if (codeVal === 4429) {
    return Object.assign(new Error("ERR_PEN_OPEN: relay busy (4429)"), {
      code: "ERR_PEN_OPEN",
    });
  }
  if (codeVal === 4408) {
    return Object.assign(new Error("ERR_PEN_OPEN: timed out (4408)"), {
      code: "ERR_PEN_OPEN",
    });
  }
  return Object.assign(new Error(`ERR_PEN_OPEN: connection failed (code ${codeVal})`), {
    code: "ERR_PEN_OPEN",
  });
}

function normalizePath(raw: string): PenModule.SocketPathKind {
  return raw === "direct" || raw === "relay" ? raw : "";
}

function utf8BytesApprox(text: string): number {
  return text.length * 2;
}

export interface CreateRustPenAdapterOptions {
  readonly machineSocketLimit?: () => number | null;
  readonly openWatchdogGraceMs?: number;
  readonly closeSettlementGraceMs?: number;
}

/**
 * The Rust compiled relay list (single-line URLs; empty when the build has none, which callers refuse as before). Null
 * only when this GoatPenRs predates the export: the caller then reads the list the way an older build did. An export
 * that is there but throws or answers something else is a broken Rust build: this throws, so the Rust dial fails before
 * it activates and nothing falls back to Go.
 */
export function readCompiledRelays(native: Pick<RustPenNativeModule, "penCompiledRelays">): readonly string[] | null {
  if (typeof native.penCompiledRelays !== "function") return null;
  const list: unknown = native.penCompiledRelays();
  if (Array.isArray(list) && list.every((line) => typeof line === "string" && line.trim() !== "" && !/[\r\n]/.test(line))) {
    return [...(list as string[])];
  }
  throw new Error("Rust Pen relay list is unusable");
}

/**
 * Builds a `PenModule`-compatible adapter backed by `RustPenNativeModule`.
 * Maintains a single set of native event subscriptions demultiplexed by `(socketId, generation)`.
 */
export function createRustPenAdapter(
  native: RustPenNativeModule,
  adapterOptions: CreateRustPenAdapterOptions = {},
): RustPenSocketAdapter {
  const openWatchdogGraceMs = adapterOptions.openWatchdogGraceMs ?? DEFAULT_OPEN_WATCHDOG_GRACE_MS;
  const closeSettlementGraceMs =
    adapterOptions.closeSettlementGraceMs ?? DEFAULT_CLOSE_SETTLEMENT_GRACE_MS;

  let nextGeneration = 1;
  const slotsBySocketId = new Map<string, SocketSlot>();
  const socketIdByRequestId = new Map<string, string>();
  const activityListeners = new Map<
    string,
    Set<(event: RustPenActivityEvent) => void>
  >();
  let activeScope: PenActiveScope | null = null;
  // What native last accepted: undefined = unknown, null = no scope (native starts there), else the
  // [socketIds, threadId] JSON.
  let appliedScope: string | null | undefined = null;

  function applyActiveScope(): void {
    const set = native.penSetActiveScope;
    const clear = native.penClearActiveScope;
    if (typeof set !== "function" || typeof clear !== "function") return;
    try {
      if (activeScope === null) {
        if (appliedScope === null) return;
        appliedScope = clear() ? null : undefined;
        return;
      }
      const environmentId = activeScope.environmentId;
      const socketIds = [...slotsBySocketId.values()]
        .filter((slot) => slot.opened && !slot.closed && slot.environmentId === environmentId)
        .map((slot) => slot.socketId)
        .sort();
      const key = JSON.stringify([socketIds, activeScope.threadId]);
      if (key === appliedScope) return;
      appliedScope = set(socketIds, activeScope.threadId) ? key : undefined;
    } catch {
      // Scope only tunes batching; a native failure leaves every frame on the default window.
      appliedScope = undefined;
    }
  }

  function clearSlotTimers(slot: SocketSlot): void {
    if (slot.openWatchdog !== undefined) {
      clearTimeout(slot.openWatchdog);
      slot.openWatchdog = undefined;
    }
    if (slot.closeWatchdog !== undefined) {
      clearTimeout(slot.closeWatchdog);
      slot.closeWatchdog = undefined;
    }
    if (slot.retentionTimer !== undefined) {
      clearTimeout(slot.retentionTimer);
      slot.retentionTimer = undefined;
    }
  }

  function removeSlot(slot: SocketSlot): void {
    clearSlotTimers(slot);
    if (slotsBySocketId.get(slot.socketId) === slot) {
      slotsBySocketId.delete(slot.socketId);
    }
    if (socketIdByRequestId.get(slot.requestId) === slot.socketId) {
      socketIdByRequestId.delete(slot.requestId);
    }
  }

  function settleSlotClosed(
    slot: SocketSlot,
    event: {
      readonly code: number;
      readonly reason: string;
      readonly clean: boolean;
      readonly refusalReason?: string;
      readonly error?: string;
    },
  ): void {
    if (slot.closed) return;
    slot.closed = true;
    clearSlotTimers(slot);
    if (slot.opened) applyActiveScope();
    if (socketIdByRequestId.get(slot.requestId) === slot.socketId) {
      socketIdByRequestId.delete(slot.requestId);
    }

    if (!slot.opened) {
      removeSlot(slot);
      const reject = slot.openReject;
      slot.openResolve = undefined;
      slot.openReject = undefined;
      reject?.(
        buildRustPenOpenError({
          socketId: slot.socketId,
          generation: slot.generation,
          code: event.code,
          reason: event.reason,
          clean: event.clean,
          ...(event.refusalReason !== undefined ? { refusalReason: event.refusalReason } : {}),
          ...(event.error !== undefined ? { error: event.error } : {}),
        }),
      );
      return;
    }

    const closePayload = {
      socketId: slot.socketId,
      code: event.code,
      reason: event.reason,
      clean: event.clean,
      ...(event.error !== undefined ? { error: event.error } : {}),
    };
    if (slot.closeListener !== undefined) {
      removeSlot(slot);
      const listener = slot.closeListener;
      slot.closeListener = undefined;
      listener(closePayload);
    } else {
      // Retain slot in `slotsBySocketId` until `onSocketMessage` + `onSocketClose` attach so
      // early messages and the close event arriving during async ClientCore attachment are NEVER
      // lost (as the deleted Go adapter did).
      slot.pendingClose = closePayload;
      slot.retentionTimer = setTimeout(() => {
        removeSlot(slot);
      }, CLOSED_SLOT_RETENTION_MS);
    }
  }

  const subOpen = native.addListener("onPenSocketOpen", (raw) => {
    const ev = raw as RustPenOpenEvent;
    const slot = slotsBySocketId.get(ev.socketId);
    if (slot === undefined || slot.closed || slot.opened || slot.generation !== ev.generation) return;
    slot.opened = true;
    slot.path = normalizePath(ev.path);
    if (slot.openWatchdog !== undefined) {
      clearTimeout(slot.openWatchdog);
      slot.openWatchdog = undefined;
    }
    const resolve = slot.openResolve;
    slot.openResolve = undefined;
    slot.openReject = undefined;
    applyActiveScope();
    resolve?.(slot.socketId);
  });

  function deliverTextFrame(slot: SocketSlot, data: string): boolean {
    if (slot.closed || !slot.opened) return false;
    if (slot.messageListener !== undefined) {
      slot.messageListener({ socketId: slot.socketId, text: data });
      return !slot.closed;
    }
    const bytes = utf8BytesApprox(data);
    if (slot.earlyBytes + bytes > MAX_EARLY_BUFFER_BYTES) {
      try {
        native.penCloseSocket(slot.socketId, 1008, "early buffer overflow");
      } catch {
        // Best-effort close.
      }
      settleSlotClosed(slot, {
        code: 1008,
        reason: "early buffer overflow",
        clean: false,
        error: "early buffer overflow",
      });
      return false;
    }
    slot.earlyBytes += bytes;
    slot.earlyMessages.push(data);
    return true;
  }

  const subMessage = native.addListener("onPenSocketMessage", (raw) => {
    const ev = raw as RustPenMessageEvent;
    const slot = slotsBySocketId.get(ev.socketId);
    if (slot === undefined || slot.closed || !slot.opened || slot.generation !== ev.generation) return;
    deliverTextFrame(slot, ev.data);
  });

  const subMessages = native.addListener("onPenSocketMessages", (raw) => {
    const ev = raw as RustPenMessagesEvent;
    const slot = slotsBySocketId.get(ev.socketId);
    if (
      slot === undefined ||
      slot.closed ||
      !slot.opened ||
      slot.generation !== ev.generation ||
      !Array.isArray(ev.frames)
    ) {
      return;
    }
    for (const frame of ev.frames) {
      if (!deliverTextFrame(slot, frame)) break;
    }
  });

  const subClose = native.addListener("onPenSocketClose", (raw) => {
    const ev = raw as RustPenCloseEvent;
    const slot = slotsBySocketId.get(ev.socketId);
    if (slot === undefined || slot.generation !== ev.generation) return;
    settleSlotClosed(slot, ev);
  });

  const subActivity = native.addListener("onTransportActivity", (raw) => {
    const ev = raw as RustPenActivityEvent;
    const set = activityListeners.get(ev.socketId);
    if (set === undefined) return;
    for (const listener of [...set]) {
      listener(ev);
    }
  });

  const adapter: RustPenSocketAdapter = {
    openSocket(options): Promise<string> {
      const generation = nextGeneration++;
      const requestId = options.requestId ?? `rs-req-${generation}`;
      if (!requestId.trim() || socketIdByRequestId.has(requestId)) {
        return Promise.reject(new TypeError("requestId must be non-empty and unique while in flight"));
      }
      const cap = adapterOptions.machineSocketLimit?.();
      if (cap != null) {
        const limit = options.racer ? cap + 1 : cap;
        if (socketIdByRequestId.size >= limit) {
          return Promise.reject(new RangeError(`active Pen socket limit reached (max ${limit})`));
        }
      }
      const socketId = `rs-${requestId}-${generation}`;
      const timeoutMs = options.timeoutMs ?? 15_000;

      return new Promise<string>((resolve, reject) => {
        const slot: SocketSlot = {
          socketId,
          requestId,
          generation,
          environmentId: options.environmentId ?? options.nodeId,
          opened: false,
          closed: false,
          path: "",
          openResolve: resolve,
          openReject: reject,
          earlyMessages: [],
          earlyBytes: 0,
        };
        slotsBySocketId.set(socketId, slot);
        socketIdByRequestId.set(requestId, socketId);

        // Safety watchdog: guarantees open settles even if native drops `onPenSocketClose` with
        // no later `cancelOpen` call!
        slot.openWatchdog = setTimeout(() => {
          if (slot.closed || slot.opened) return;
          try {
            native.penCancelOpen(socketId, generation);
          } catch {
            // Best-effort cancel.
          }
          settleSlotClosed(slot, {
            code: 4408,
            reason: "pen open timed out (watchdog)",
            clean: false,
            error: "pen open timed out (watchdog)",
          });
        }, timeoutMs + openWatchdogGraceMs);

        try {
          native.penOpenSocket({
            socketId,
            generation,
            nodeId: options.nodeId,
            remoteNoisePub: options.noisePub,
            localNoiseKey: options.noiseKey,
            relays: options.relays,
            ...(options.direct !== undefined ? { direct: options.direct } : {}),
            service: options.service ?? "goat2",
            wsPath: options.path ?? "/ws",
            timeoutMs,
          });
        } catch (error) {
          clearSlotTimers(slot);
          slotsBySocketId.delete(socketId);
          socketIdByRequestId.delete(requestId);
          slot.closed = true;
          reject(error instanceof Error ? error : new Error(String(error)));
        }
      });
    },

    async cancelOpen(requestId: string): Promise<void> {
      const socketId = socketIdByRequestId.get(requestId);
      if (socketId === undefined) return;
      const slot = slotsBySocketId.get(socketId);
      if (slot === undefined) return;
      try {
        native.penCancelOpen(slot.socketId, slot.generation);
      } catch {
        // Still settle locally so caller never hangs.
      }
      settleSlotClosed(slot, {
        code: 1000,
        reason: "canceled",
        clean: true,
      });
    },

    async sendText(socketId: string, text: string): Promise<void> {
      native.penSendText(socketId, text);
    },

    async offerSchemaBinary(socketId: string, reqId: string): Promise<void> {
      native.penOfferSchemaBinary(socketId, reqId);
    },

    async sendSchemaBinary(socketId: string, text: string): Promise<void> {
      native.penSendSchemaBinary(socketId, text);
    },

    async closeSocket(socketId: string, code = 1000, reason = ""): Promise<void> {
      const slot = slotsBySocketId.get(socketId);
      try {
        native.penCloseSocket(socketId, code, reason);
      } catch {
        // Fall through to local settlement.
      }
      if (slot !== undefined && !slot.closed) {
        if (slot.closeWatchdog === undefined) {
          slot.closeWatchdog = setTimeout(() => {
            settleSlotClosed(slot, {
              code,
              reason,
              clean: code === 1000,
            });
          }, closeSettlementGraceMs);
        }
      }
    },

    async socketPath(socketId: string): Promise<PenModule.SocketPathKind> {
      const slot = slotsBySocketId.get(socketId);
      if (slot !== undefined && slot.path !== "") return slot.path;
      try {
        return normalizePath(native.penSocketPath(socketId));
      } catch {
        return "";
      }
    },

    async forgetDirectAddrs(nodeId: string) {
      native.penForgetDirectAddrs(nodeId);
      native.penForgetNodeRelayWinner(nodeId);
    },

    async clearDirectAddrs() {
      native.penClearDirectAddrs();
      native.penForgetRelayWinners();
    },

    async forgetRelayWinners(): Promise<void> {
      native.penForgetRelayWinners();
    },

    async forgetNodeRelayWinner(nodeId: string): Promise<void> {
      native.penForgetNodeRelayWinner(nodeId);
    },

    compiledRelays() {
      return readCompiledRelays(native);
    },

    onSocketMessage(socketId, listener) {
      const slot = slotsBySocketId.get(socketId);
      if (slot !== undefined) {
        slot.messageListener = listener;
        const flushed = slot.earlyMessages.splice(0);
        slot.earlyBytes = 0;
        for (const text of flushed) {
          listener({ socketId, text });
        }
      }
      return {
        remove() {
          if (slot !== undefined && slot.messageListener === listener) {
            slot.messageListener = undefined;
          }
        },
      };
    },

    onSocketClose(socketId, listener) {
      const slot = slotsBySocketId.get(socketId);
      if (slot !== undefined) {
        if (slot.pendingClose !== undefined) {
          const pending = slot.pendingClose;
          slot.pendingClose = undefined;
          removeSlot(slot);
          listener({ socketId, ...pending });
        } else {
          slot.closeListener = listener;
        }
      }
      return {
        remove() {
          if (slot !== undefined && slot.closeListener === listener) {
            slot.closeListener = undefined;
          }
        },
      };
    },

    onTransportActivity(socketId, listener) {
      let set = activityListeners.get(socketId);
      if (set === undefined) {
        set = new Set();
        activityListeners.set(socketId, set);
      }
      set.add(listener);
      return {
        remove() {
          const existing = activityListeners.get(socketId);
          if (existing === undefined) return;
          existing.delete(listener);
          if (existing.size === 0) activityListeners.delete(socketId);
        },
      };
    },

    setActiveScope(scope) {
      activeScope = scope === null ? null : { environmentId: scope.environmentId, threadId: scope.threadId };
      applyActiveScope();
    },

    disposeForTests() {
      subOpen.remove();
      subMessage.remove();
      subMessages.remove();
      subClose.remove();
      subActivity.remove();
      for (const slot of slotsBySocketId.values()) {
        clearSlotTimers(slot);
      }
      slotsBySocketId.clear();
      socketIdByRequestId.clear();
      activityListeners.clear();
    },
  };

  const offerZstd = native.penOfferClientWsZstd;
  const sendBinary = native.penSendBinary;
  return {
    ...adapter,
    ...(typeof offerZstd === "function"
      ? {
          async offerClientWsZstd(socketId: string, reqId: string, offer: readonly string[]): Promise<void> {
            offerZstd(socketId, reqId, offer.includes(CODEC_SCHEMA_BINARY_V1));
          },
        }
      : {}),
    ...(typeof sendBinary === "function"
      ? {
          async sendSpeech(socketId: string, pcmBase64: string): Promise<void> {
            sendBinary(socketId, pcmBase64);
          },
        }
      : {}),
  };
}

let cachedAdapter: RustPenSocketAdapter | null | undefined;
let stopFollowingActiveScope: (() => void) | undefined;

function followActiveScope(adapter: RustPenSocketAdapter): void {
  stopFollowingActiveScope?.();
  stopFollowingActiveScope = subscribePenActiveScope((scope) => adapter.setActiveScope(scope));
  adapter.setActiveScope(currentPenActiveScope());
}

/**
 * Lazily resolves the linked `GoatPenRs` Rust Pen transport adapter.
 * Returns `null` cleanly when `GoatPenRs` is unlinked or does not expose `penTransportAvailable`.
 */
export async function resolveRustPenAdapter(): Promise<RustPenSocketAdapter | null> {
  if (cachedAdapter !== undefined) return cachedAdapter;
  try {
    const { requireOptionalNativeModule } = await loadExpo();
    if (cachedAdapter !== undefined) return cachedAdapter;
    const mod = requireOptionalNativeModule<unknown>(NATIVE_MODULE);
    if (!isRustPenNative(mod)) {
      cachedAdapter = null;
      return null;
    }
    // Two opens can finish loading Expo together. Only one adapter owns the event subscriptions.
    const adapter = createRustPenAdapter(mod, {
      machineSocketLimit: () => isMachineSocketCapEnforced() ? MAX_ACTIVE_SOCKETS : null,
    });
    cachedAdapter = adapter;
    followActiveScope(adapter);
    return adapter;
  } catch {
    // The other dial may already own the native subscriptions and must keep
    // receiving invalidations even if this lookup completed with an error.
    if (cachedAdapter === undefined) cachedAdapter = null;
    return cachedAdapter;
  }
}

// Only a previously initialized adapter can own learned addresses: cleanup never starts a transport.
export function activeRustPenAdapter(): RustPenSocketAdapter | null {
  return cachedAdapter ?? null;
}

export function resetRustPenAdapterCacheForTests(): void {
  stopFollowingActiveScope?.();
  stopFollowingActiveScope = undefined;
  cachedAdapter?.disposeForTests();
  cachedAdapter = undefined;
}
