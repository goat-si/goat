// The host client core's platform port (Part 3): what HostClientCore needs from the runtime it runs in, so the class
// chain in this folder imports no DOM, React, Electron or React Native. Web supplies it in
// apps/web/src/host/client/platform.ts; every member is looked up when it is called, so test fakes swapped in later
// (fake timers, a perf hook, a stubbed animation frame) are seen.
import type { ClientFrame, CommandError, ComposerContextRecord, HostFrame, MachineRef, ServerProviderEntry } from "@goat2/contracts-rs";
import type { HostAccessRefusal, HostConnectionState } from "../connectionLifecycle.ts";
import type { CacheStorage } from "../clientSharedTypes.ts";
import type { HostState } from "../hostStore.ts";
import type { OutboxStorage, OutboxTraceEvent } from "../outbox.ts";
import type { TimerPort } from "../ports.ts";

/** A timer handle of the platform's own timers (a number in a browser, an object in Node). */
export type HostTimer = unknown;

/** A feed that follows the connection: it subscribes in onOpen, forgets that in onClosed, and says which frames were its own. */
export interface JoinedFeed {
  onOpen(): void;
  onClosed(): void;
  onFrame(frame: HostFrame): boolean;
}

/** The socket to the host. Web's Transport (WebSocket, or the in-page fake host) is one. */
export interface HostClientTransport {
  /** HTTP base for attachment uploads when the page is not served by the host (the demo host intercepts its own path). */
  readonly uploadHttpBase?: string | null;
  readonly state: HostConnectionState;
  send(frame: ClientFrame): void;
  onFrame(cb: (frame: HostFrame) => void): () => void;
  onState(cb: (state: HostConnectionState) => void): () => void;
  /** Optional: the host refused this device. Told before the state turns closed; reconnecting goes on as before. */
  onRefusal?(cb: (reason: HostAccessRefusal) => void): () => void;
  /** Optional: reset reconnect backoff and attempt an immediate reconnect (H-41 reconnect banner). */
  reconnectNow?(): void;
  close(): void;
}

/** One payload-free send diagnostic: the outbox's own stages and the client's flush gate and target fence. */
export type HostClientSendTrace =
  | OutboxTraceEvent
  | {
      readonly clientRequestId: string;
      readonly stage: "flush_gate";
      readonly connectionOpen: boolean;
      readonly cardsCaughtUp: boolean;
      readonly machinesReplayingCount: number;
      readonly machinesReplayingDigests: readonly string[];
    }
  | { readonly clientRequestId: string; readonly stage: "target_fence"; readonly targetResolved: boolean; readonly targetFenced: boolean };

export type HostClientPerfHook = (name: string, data?: Readonly<Record<string, number>>) => void;

export interface HostClientPlatform {
  readonly timers: TimerPort<HostTimer>;
  readonly queueMicrotask: (run: () => void) => void;
  /** False where no animation frames run (tests, a worker): listeners are then told at once. */
  readonly hasAnimationFrames: () => boolean;
  readonly requestAnimationFrame: (run: () => void) => number;
  /** Does nothing where there are no animation frames. */
  readonly cancelAnimationFrame: (handle: number) => void;
  /** The window is hidden (cards publish on the slower hidden cadence; machine interest starts demoted). */
  readonly documentHidden: () => boolean;
  /** A measuring page's timing hook (mesh-30), or undefined; a hook that throws never reaches the client. */
  readonly perfHook: () => HostClientPerfHook | undefined;
  /** A monotonic clock in milliseconds for the perf hook's durations. */
  readonly monotonicNow: () => number;
  readonly recordSendTrace: (event: HostClientSendTrace) => void;
  readonly sendTraceDigest: (id: string) => string;
  readonly recordCardsReset: (count: number, machineNodeId: string | null) => void;
  /** The host page's HTTP origin for attachment uploads, or null when the page is not served by the host. */
  readonly hostHttpBase: () => string | null;
  /** Validates a providers frame entry by entry (a malformed entry is dropped and reported, the rest are kept). */
  readonly sanitizeProviders: (raw: unknown) => ServerProviderEntry[];
  /** The person-facing refusal for remote @thread context a host without remoteThreadContext would strip, or null. */
  readonly remoteThreadContextError: (records: ReadonlyArray<ComposerContextRecord>, supported: boolean | null) => string | null;
  /** This host cannot run provider steps on another machine yet (the localized command error). */
  readonly remoteProviderFlowsOutdatedError: (machine: MachineRef) => CommandError;
  /** The session thread of a bot with no profile yet, read from the UI's bot rows (cached per card map). */
  readonly botSessionThreadId: (state: HostState, botId: string) => string | null;
  /** Computer use was just stopped on the host (emergency stop): the platform tells its overlays. */
  readonly computerUseStopped: (reason: string | null | undefined) => void;
  readonly warn: (...args: unknown[]) => void;
  readonly error: (...args: unknown[]) => void;
}

export interface HostClientOptions {
  readonly outbox: OutboxStorage;
  readonly cache: CacheStorage | null;
  readonly demo: string | null;
  readonly platform: HostClientPlatform;
  /** Hold a connection's first full cards subscription until its host_status says how the host pages cards, for at most
   * CARDS_STATUS_WAIT_MS. Without it the host first sends every card unpaged, then the paged answer. */
  readonly cardsWaitForStatus?: boolean;
}
