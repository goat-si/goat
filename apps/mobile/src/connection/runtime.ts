import {
  Connection,
  EnvironmentRegistry,
  EnvironmentSupervisor,
  setDefaultGoat2ShellCursorPersistence,
  setDefaultGoat2ThreadCursorPersistence,
  type ConnectionCatalogEntry,
  type Goat2ShellCursorPersistence,
  type Goat2ThreadCursorPersistence,
} from "@goat/client-runtime/connection";
import { ShellSnapshotLoader } from "@goat/client-runtime/state/shell";
import { PullRequestDiffLoader } from "@goat/client-runtime/state/pull-requests";
import {
  BoundedThreadSnapshotLoader,
  ThreadHistoryController,
} from "@goat/client-runtime/state/threads";
import type { EnvironmentId } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { Atom } from "effect/reactivity";

import type { FoundationHotModule } from "../lib/foundation-fast-refresh";
import { hotSwappableAtomRuntime } from "../lib/hot-swappable-atom-runtime";
import * as Runtime from "../lib/runtime";
import {
  defaultHotShellKvStore,
  readStoredHubEnvironmentIdSync,
  utf8ByteLength,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";
import { appAtomRegistry } from "../state/atom-registry";
import * as BackgroundActivity from "./background-activity";
import {
  defaultCoalescedCursorKvStore,
  flushGoat2CursorPersistenceAsync,
  flushGoat2CursorPersistenceSync,
} from "./cursor-persistence";
import {
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  isMobileHybridSocketCapEnabled,
  mobileSocketGovernor,
  resolveMobileMaxConcurrentConnections,
  setMobileGovernorCommandSink,
} from "./governor-instance";
import {
  MAX_ACTIVE_MOBILE_SOCKETS,
  type GovernedMachineRef,
  type MobileMachineInterestLevel,
  type MobileSocketGovernor,
  type MobileSocketRole,
} from "./mobile-socket-governor";
import * as ConnectionPlatform from "./platform";

export const MOBILE_PING_INTERVAL = "45 seconds" as const;
export {
  MAX_ACTIVE_MOBILE_SOCKETS,
  MOBILE_HYBRID_SOCKET_CAP_ENABLED,
  flushGoat2CursorPersistenceAsync,
  flushGoat2CursorPersistenceSync,
  isMobileHybridSocketCapEnabled,
  mobileSocketGovernor,
  resolveMobileMaxConcurrentConnections,
};

const GOAT2_OPEN_MACHINE_METHOD = "goat2.openMachine";
const GOAT2_SET_MACHINE_INTEREST_METHOD = "goat2.setMachineInterest";
const SHELL_CURSOR_KEY_PREFIX = "goat2:shell-cursor:";
const SHELL_BASELINE_KEY_PREFIX = "goat2:shell-baseline:";
const THREAD_CURSOR_KEY_PREFIX = "goat2:thread-cursor:";
const THREAD_BASELINE_KEY_PREFIX = "goat2:thread-baseline:";
const THREAD_BASELINE_INDEX_KEY = "goat2:thread-baseline-index";

export const MAX_SHELL_BASELINE_BYTES = 512 * 1024;
export const MAX_THREAD_BASELINE_BYTES = 256 * 1024;
export const MAX_PERSISTED_THREAD_BASELINES = 20;

const RETAINED_META_DATE_FIELDS = [
  "createdAt",
  "updatedAt",
  "archivedAt",
  "settledAt",
  "unsettledAt",
  "snoozedUntil",
  "snoozedAt",
  "lastSnoozeWakeAt",
  "pinnedAt",
  "autoSettleDisabledAt",
] as const;

declare const module: { readonly hot?: FoundationHotModule } | undefined;

type PersistedCardCursor = NonNullable<Parameters<Goat2ShellCursorPersistence["saveCursor"]>[1]>;
type PersistedShellBaseline = NonNullable<
  Parameters<NonNullable<Goat2ShellCursorPersistence["saveBaseline"]>>[1]
>;
type PersistedThreadCursor = NonNullable<Parameters<Goat2ThreadCursorPersistence["saveCursor"]>[2]>;
type PersistedThreadBaseline = NonNullable<
  Parameters<NonNullable<Goat2ThreadCursorPersistence["saveBaseline"]>>[2]
>;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function validatePersistedCardCursor(value: unknown): PersistedCardCursor | null {
  if (!isPlainObject(value)) return null;
  if (
    typeof value.epoch !== "string" ||
    typeof value.cardSeq !== "number" ||
    !Number.isFinite(value.cardSeq)
  ) {
    return null;
  }
  if (value.remotes !== undefined) {
    if (!Array.isArray(value.remotes)) return null;
    const remotes: NonNullable<PersistedCardCursor["remotes"]> = [];
    for (const item of value.remotes) {
      if (
        !isPlainObject(item) ||
        typeof item.nodeId !== "string" ||
        typeof item.epoch !== "string" ||
        typeof item.cardSeq !== "number" ||
        !Number.isFinite(item.cardSeq)
      ) {
        return null;
      }
      remotes.push({ nodeId: item.nodeId, epoch: item.epoch, cardSeq: item.cardSeq });
    }
    return { epoch: value.epoch, cardSeq: value.cardSeq, remotes };
  }
  return { epoch: value.epoch, cardSeq: value.cardSeq };
}

function parsePersistedCardCursor(raw: string | null): PersistedCardCursor | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    return validatePersistedCardCursor(JSON.parse(raw));
  } catch {
    return null;
  }
}

function validatePersistedThreadCursor(value: unknown): PersistedThreadCursor | null {
  if (!isPlainObject(value)) return null;
  if (
    typeof value.epoch !== "string" ||
    typeof value.seq !== "number" ||
    !Number.isFinite(value.seq)
  ) {
    return null;
  }
  return { epoch: value.epoch, seq: value.seq };
}

function parsePersistedThreadCursor(raw: string | null): PersistedThreadCursor | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    return validatePersistedThreadCursor(JSON.parse(raw));
  } catch {
    return null;
  }
}

function parsePersistedShellBaseline(raw: string | null): PersistedShellBaseline | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return null;
    const cursor = validatePersistedCardCursor(parsed.cursor);
    if (cursor === null) return null;
    if (!Array.isArray(parsed.cards)) return null;
    for (const card of parsed.cards) {
      if (
        !isPlainObject(card) ||
        typeof card.id !== "string" ||
        typeof card.cardSeq !== "number" ||
        !Number.isFinite(card.cardSeq) ||
        !isPlainObject(card.engine)
      ) {
        return null;
      }
    }
    if (parsed.inbox !== undefined) {
      if (!Array.isArray(parsed.inbox) || !parsed.inbox.every(isPlainObject)) {
        return null;
      }
    }
    return {
      cursor,
      cards: parsed.cards as unknown as PersistedShellBaseline["cards"],
      ...(parsed.inbox !== undefined
        ? { inbox: parsed.inbox as unknown as NonNullable<PersistedShellBaseline["inbox"]> }
        : {}),
    };
  } catch {
    return null;
  }
}

function serializeThreadBaseline(baseline: PersistedThreadBaseline): unknown {
  const { retainedMeta, ...restState } = baseline.state;
  if (retainedMeta === undefined) {
    return { cursor: baseline.cursor, state: restState };
  }
  const serializedMeta: Record<string, unknown> = { ...retainedMeta };
  for (const field of RETAINED_META_DATE_FIELDS) {
    const value = retainedMeta[field];
    serializedMeta[field] =
      value !== null && DateTime.isDateTime(value) ? DateTime.formatIso(value) : null;
  }
  return {
    cursor: baseline.cursor,
    state: {
      ...restState,
      retainedMeta: serializedMeta,
    },
  };
}

function parsePersistedThreadBaseline(
  raw: string | null,
  expectedThreadId: string,
): PersistedThreadBaseline | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return null;
    const cursor = validatePersistedThreadCursor(parsed.cursor);
    if (cursor === null) return null;
    const state = parsed.state;
    if (!isPlainObject(state)) return null;
    if (
      typeof state.threadId !== "string" ||
      state.threadId !== expectedThreadId ||
      typeof state.caughtUp !== "boolean" ||
      !Array.isArray(state.lines) ||
      (state.oldestSeq !== null &&
        (typeof state.oldestSeq !== "number" || !Number.isFinite(state.oldestSeq))) ||
      typeof state.hasOlder !== "boolean" ||
      (state.checkpointCard !== null && !isPlainObject(state.checkpointCard)) ||
      (state.checkpointFold !== null && !isPlainObject(state.checkpointFold)) ||
      !isPlainObject(state.streaming) ||
      !isPlainObject(state.streamKinds) ||
      !isPlainObject(state.running) ||
      !isPlainObject(state.toolOutput) ||
      (state.usage !== null && !isPlainObject(state.usage)) ||
      typeof state.resetCount !== "number" ||
      !Number.isFinite(state.resetCount)
    ) {
      return null;
    }
    const stateCursor =
      state.cursor === null ? null : validatePersistedThreadCursor(state.cursor);
    if (state.cursor !== null && stateCursor === null) return null;
    for (const line of state.lines) {
      if (
        !isPlainObject(line) ||
        typeof line.seq !== "number" ||
        !Number.isFinite(line.seq) ||
        typeof line.type !== "string"
      ) {
        return null;
      }
    }
    let revivedRetainedMeta: Record<string, unknown> | undefined = undefined;
    if (state.retainedMeta !== undefined) {
      if (!isPlainObject(state.retainedMeta)) return null;
      revivedRetainedMeta = { ...state.retainedMeta };
      for (const field of RETAINED_META_DATE_FIELDS) {
        const rawDate = state.retainedMeta[field];
        if (rawDate === null) {
          revivedRetainedMeta[field] = null;
        } else if (typeof rawDate === "string") {
          const parsedDate = DateTime.make(rawDate);
          if (Option.isNone(parsedDate)) return null;
          revivedRetainedMeta[field] = parsedDate.value;
        } else {
          return null;
        }
      }
    }
    return {
      cursor,
      state: {
        ...state,
        cursor: stateCursor,
        ...(revivedRetainedMeta !== undefined ? { retainedMeta: revivedRetainedMeta } : {}),
      } as unknown as PersistedThreadBaseline["state"],
    };
  } catch {
    return null;
  }
}

function readThreadBaselineLruIndex(kv: HotShellKvStore): Array<string> {
  try {
    const raw = kv.getStringSync(THREAD_BASELINE_INDEX_KEY);
    if (raw === null || raw.trim() === "") return [];
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is string => typeof item === "string" && item.length > 0);
  } catch {
    return [];
  }
}

function writeThreadBaselineLruIndex(kv: HotShellKvStore, index: ReadonlyArray<string>): void {
  if (index.length === 0) {
    kv.deleteKeySync(THREAD_BASELINE_INDEX_KEY);
  } else {
    kv.setStringSync(THREAD_BASELINE_INDEX_KEY, JSON.stringify(index));
  }
}

export interface MobileGoat2ShellCursorPersistence extends Goat2ShellCursorPersistence {
  readonly loadCursor: (environmentId: string) => PersistedCardCursor | null;
  readonly saveCursor: (environmentId: string, cursor: PersistedCardCursor | null) => void;
  readonly loadBaseline: (environmentId: string) => PersistedShellBaseline | null;
  readonly saveBaseline: (environmentId: string, baseline: PersistedShellBaseline | null) => void;
}

export interface MobileGoat2ThreadCursorPersistence extends Goat2ThreadCursorPersistence {
  readonly loadCursor: (environmentId: string, threadId: string) => PersistedThreadCursor | null;
  readonly saveCursor: (
    environmentId: string,
    threadId: string,
    cursor: PersistedThreadCursor | null,
  ) => void;
  readonly loadBaseline: (
    environmentId: string,
    threadId: string,
  ) => PersistedThreadBaseline | null;
  readonly saveBaseline: (
    environmentId: string,
    threadId: string,
    baseline: PersistedThreadBaseline | null,
  ) => void;
}

export function createMobileGoat2CursorPersistence(kv: HotShellKvStore = defaultHotShellKvStore): {
  readonly shell: MobileGoat2ShellCursorPersistence;
  readonly thread: MobileGoat2ThreadCursorPersistence;
} {
  const removeThreadFromIndex = (threadKey: string): void => {
    const current = readThreadBaselineLruIndex(kv);
    const next = current.filter((item) => item !== threadKey);
    if (next.length !== current.length) {
      writeThreadBaselineLruIndex(kv, next);
    }
  };

  const touchThreadInIndex = (threadKey: string): void => {
    const next = readThreadBaselineLruIndex(kv).filter((item) => item !== threadKey);
    next.push(threadKey);
    while (next.length > MAX_PERSISTED_THREAD_BASELINES) {
      const evicted = next.shift();
      if (evicted === undefined) break;
      kv.deleteKeySync(`${THREAD_BASELINE_KEY_PREFIX}${evicted}`);
      kv.deleteKeySync(`${THREAD_CURSOR_KEY_PREFIX}${evicted}`);
    }
    writeThreadBaselineLruIndex(kv, next);
  };

  const shell: MobileGoat2ShellCursorPersistence = {
    loadCursor: (environmentId) =>
      parsePersistedCardCursor(kv.getStringSync(`${SHELL_CURSOR_KEY_PREFIX}${environmentId}`)),
    saveCursor: (environmentId, cursor) => {
      const key = `${SHELL_CURSOR_KEY_PREFIX}${environmentId}`;
      if (cursor === null) {
        kv.deleteKeySync(key);
      } else {
        kv.setStringSync(key, JSON.stringify(cursor));
      }
    },
    loadBaseline: (environmentId) =>
      parsePersistedShellBaseline(
        kv.getStringSync(`${SHELL_BASELINE_KEY_PREFIX}${environmentId}`),
      ),
    saveBaseline: (environmentId, baseline) => {
      const baselineKey = `${SHELL_BASELINE_KEY_PREFIX}${environmentId}`;
      const cursorKey = `${SHELL_CURSOR_KEY_PREFIX}${environmentId}`;
      if (baseline === null) {
        kv.deleteKeySync(baselineKey);
        return;
      }
      const cards = Array.isArray(baseline.cards)
        ? baseline.cards
        : [...(baseline.cards as ReadonlyMap<string, unknown>).values()];
      const payload = {
        cursor: baseline.cursor,
        cards,
        ...(baseline.inbox !== undefined ? { inbox: [...baseline.inbox] } : {}),
      };
      const encoded = JSON.stringify(payload);
      if (utf8ByteLength(encoded) > MAX_SHELL_BASELINE_BYTES) {
        kv.deleteKeySync(baselineKey);
        kv.deleteKeySync(cursorKey);
        return;
      }
      kv.setStringSync(baselineKey, encoded);
    },
  };

  const thread: MobileGoat2ThreadCursorPersistence = {
    loadCursor: (environmentId, threadId) =>
      parsePersistedThreadCursor(
        kv.getStringSync(`${THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`),
      ),
    saveCursor: (environmentId, threadId, cursor) => {
      const key = `${THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`;
      if (cursor === null) {
        kv.deleteKeySync(key);
      } else {
        kv.setStringSync(key, JSON.stringify(cursor));
      }
    },
    loadBaseline: (environmentId, threadId) =>
      parsePersistedThreadBaseline(
        kv.getStringSync(`${THREAD_BASELINE_KEY_PREFIX}${environmentId}:${threadId}`),
        threadId,
      ),
    saveBaseline: (environmentId, threadId, baseline) => {
      const threadKey = `${environmentId}:${threadId}`;
      const baselineKey = `${THREAD_BASELINE_KEY_PREFIX}${threadKey}`;
      const cursorKey = `${THREAD_CURSOR_KEY_PREFIX}${threadKey}`;
      if (baseline === null) {
        kv.deleteKeySync(baselineKey);
        removeThreadFromIndex(threadKey);
        return;
      }
      const encoded = JSON.stringify(serializeThreadBaseline(baseline));
      if (utf8ByteLength(encoded) > MAX_THREAD_BASELINE_BYTES) {
        kv.deleteKeySync(baselineKey);
        kv.deleteKeySync(cursorKey);
        removeThreadFromIndex(threadKey);
        return;
      }
      kv.setStringSync(baselineKey, encoded);
      touchThreadInIndex(threadKey);
    },
  };

  return { shell, thread };
}

export const {
  shell: mobileGoat2ShellCursorPersistence,
  thread: mobileGoat2ThreadCursorPersistence,
} = createMobileGoat2CursorPersistence(defaultCoalescedCursorKvStore);

setDefaultGoat2ShellCursorPersistence(mobileGoat2ShellCursorPersistence);
setDefaultGoat2ThreadCursorPersistence(mobileGoat2ThreadCursorPersistence);

function dispatchGoat2MachineCommand(
  environmentId: EnvironmentId,
  method: string,
  payload: unknown,
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    yield* registry
      .run(
        environmentId,
        Effect.gen(function* () {
          const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
          const sessionOption = yield* SubscriptionRef.get(supervisor.session);
          if (Option.isNone(sessionOption)) return;
          const client = sessionOption.value.client as unknown as Record<
            string,
            ((input: unknown) => Effect.Effect<unknown, unknown>) | undefined
          >;
          const fn = client[method];
          if (typeof fn !== "function") return;
          yield* fn(payload).pipe(Effect.ignoreCause);
        }),
      )
      .pipe(Effect.ignoreCause);
  });
}

export interface MobileDemandState {
  homeEnvironmentId: EnvironmentId | null;
  focusedEnvironmentId: EnvironmentId | null;
  focusedNodeId: string | null;
}

export interface MobileDemandSyncInput {
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly focusedEnvironmentId: EnvironmentId | null;
  readonly focusedNodeId: string | null;
  readonly evictedDirectNodeId?: string;
}

export interface MobileSocketEvictionInfo {
  readonly slot: MobileSocketRole;
  readonly socketId: string;
  readonly nodeId: string;
  readonly reason: "replaced" | "idle" | "switch-grace" | "background";
}

function findEnvironmentIdForPenNode(
  entries: ReadonlyMap<EnvironmentId, ConnectionCatalogEntry>,
  nodeId: string,
): EnvironmentId | null {
  for (const [envId, entry] of entries) {
    if (
      entry.target._tag === "Goat2PenConnectionTarget" &&
      entry.target.nodeId === nodeId
    ) {
      return envId;
    }
  }
  return null;
}

export function syncMobileRegistryDemandEffect(
  args: MobileDemandSyncInput,
  options?: {
    readonly governor?: MobileSocketGovernor;
    readonly state?: MobileDemandState;
  },
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    if (registry.setActiveDemand === undefined) return;
    const entries = yield* SubscriptionRef.get(registry.entries);
    const governor = options?.governor ?? mobileSocketGovernor;

    if (args.homeEnvironmentId !== null) {
      const homeEntry = entries.get(args.homeEnvironmentId);
      if (
        homeEntry?.target._tag === "Goat2PenConnectionTarget" &&
        governor.getSnapshot().homeNodeId !== homeEntry.target.nodeId
      ) {
        governor.setHomeMachine(homeEntry.target.nodeId);
      }
    }

    let resolvedFocus = args.focusedEnvironmentId;
    if (resolvedFocus === null && args.focusedNodeId !== null) {
      resolvedFocus = findEnvironmentIdForPenNode(entries, args.focusedNodeId);
    }

    if (args.evictedDirectNodeId !== undefined) {
      const evictedEnvId = findEnvironmentIdForPenNode(entries, args.evictedDirectNodeId);
      const focusMatchesEvictedNode =
        (resolvedFocus !== null && evictedEnvId !== null && resolvedFocus === evictedEnvId) ||
        (args.focusedNodeId !== null && args.focusedNodeId === args.evictedDirectNodeId);
      if (focusMatchesEvictedNode) {
        resolvedFocus = null;
        if (
          options?.state !== undefined &&
          (options.state.focusedEnvironmentId === args.focusedEnvironmentId ||
            options.state.focusedNodeId === args.focusedNodeId)
        ) {
          options.state.focusedEnvironmentId = null;
          options.state.focusedNodeId = null;
        }
      }
    }

    yield* registry.setActiveDemand({
      homeEnvironmentId: args.homeEnvironmentId,
      focusedEnvironmentId: resolvedFocus,
    });
  }).pipe(Effect.ignoreCause);
}

export function handleMobileSocketEviction(
  info: MobileSocketEvictionInfo,
  state: MobileDemandState,
  onSync: (input: MobileDemandSyncInput) => void,
): void {
  // When the governor closes Socket #2 for idle / switch-grace / background,
  // also release demand on EnvironmentRegistry so the supervisor does not redial.
  if (info.slot !== "direct" || info.reason === "replaced") {
    return;
  }
  if (state.focusedNodeId === info.nodeId || state.focusedNodeId === null) {
    state.focusedEnvironmentId = null;
    state.focusedNodeId = null;
  }
  onSync({
    homeEnvironmentId: state.homeEnvironmentId,
    focusedEnvironmentId: state.focusedEnvironmentId,
    focusedNodeId: state.focusedNodeId,
    evictedDirectNodeId: info.nodeId,
  });
}

const demandState: MobileDemandState = {
  homeEnvironmentId: readStoredHubEnvironmentIdSync(),
  focusedEnvironmentId: null,
  focusedNodeId: null,
};

const layerProvidedConnectionPlatform = ConnectionPlatform.layer.pipe(Layer.provide(Runtime.layer));

const layerSnapshotLoader = Layer.mergeAll(
  PullRequestDiffLoader.layer,
  BoundedThreadSnapshotLoader.layer,
  ShellSnapshotLoader.layer,
  ThreadHistoryController.layer,
);

type ConnectionLayerSource =
  | typeof Connection.layer
  | typeof layerSnapshotLoader
  | typeof Runtime.layer
  | typeof ConnectionPlatform.layer
  | typeof BackgroundActivity.layerObserver
  | typeof BackgroundActivity.layerReporter;

const layerProvidedClientConnection = layerSnapshotLoader.pipe(
  Layer.provideMerge(
    Connection.layerWithOptions({
      drainIo: Effect.callback<void>((resume) => {
        let timer: ReturnType<typeof setTimeout> | undefined;
        const immediate = setImmediate(() => {
          timer = setTimeout(() => resume(Effect.void), 0);
        });
        return Effect.sync(() => {
          clearImmediate(immediate);
          if (timer !== undefined) clearTimeout(timer);
        });
      }),
      usageLimitSources: true,
      usageLimitsCommand: true,
      providerCatalogsOnDemand: true,
      providerCatalogDigests: true,
      // Keep cellular RRC radio idle: 1 keepalive @ 45s on Socket #1 (<= 2 frames/min).
      pingInterval: MOBILE_PING_INTERVAL,
      // Use Full Jitter reconnect backoff (300ms..30s, reset after >=30s healthy uptime or network change).
      useFullJitterReconnectBackoff: true,
      // Gate <= 2 active connections behind the hybrid socket switch until host fleet-summary mux lands.
      maxConcurrentConnections: resolveMobileMaxConcurrentConnections(
        MOBILE_HYBRID_SOCKET_CAP_ENABLED,
      ),
    }),
  ),
  Layer.provideMerge(
    Layer.mergeAll(
      Runtime.layer,
      layerProvidedConnectionPlatform,
      BackgroundActivity.layerObserver,
    ),
  ),
);

const layerConnection = BackgroundActivity.layerReporter.pipe(
  Layer.provideMerge(layerProvidedClientConnection),
);

export const connectionAtomRuntime: Atom.AtomRuntime<
  Layer.Success<ConnectionLayerSource>,
  Layer.Error<ConnectionLayerSource>
> = hotSwappableAtomRuntime({
  id: "goat.mobile.connection-runtime",
  hotModule: typeof module === "undefined" ? undefined : module.hot,
  registry: appAtomRegistry,
  layer: layerConnection,
});

const dispatchMachineCommandFn = connectionAtomRuntime.fn<{
  readonly environmentId: EnvironmentId;
  readonly method: string;
  readonly payload: unknown;
}>()(
  (args) => dispatchGoat2MachineCommand(args.environmentId, args.method, args.payload),
  { concurrent: true },
);

const syncActiveDemandFn = connectionAtomRuntime.fn<MobileDemandSyncInput>()((args) =>
  syncMobileRegistryDemandEffect(args, {
    governor: mobileSocketGovernor,
    state: demandState,
  }),
);

function syncActiveRegistryDemand(input?: MobileDemandSyncInput): void {
  appAtomRegistry.set(
    syncActiveDemandFn,
    input ?? {
      homeEnvironmentId: demandState.homeEnvironmentId,
      focusedEnvironmentId: demandState.focusedEnvironmentId,
      focusedNodeId: demandState.focusedNodeId,
    },
  );
}

function dispatchOnHomeSocket(method: string, payload: unknown): void {
  const targetEnvId = demandState.homeEnvironmentId;
  if (targetEnvId === null) return;
  appAtomRegistry.set(dispatchMachineCommandFn, {
    environmentId: targetEnvId,
    method,
    payload,
  });
}

setMobileGovernorCommandSink({
  onOpenMachine: (machine) => {
    dispatchOnHomeSocket(GOAT2_OPEN_MACHINE_METHOD, { machine });
  },
  onMachineInterest: (machine, level) => {
    dispatchOnHomeSocket(GOAT2_SET_MACHINE_INTEREST_METHOD, { machine, level });
  },
  onSocketEvicted: (info) => {
    handleMobileSocketEviction(info, demandState, syncActiveRegistryDemand);
  },
});

export function setMobileHomeEnvironment(
  environmentId: EnvironmentId | null,
  nodeId?: string | null,
): void {
  demandState.homeEnvironmentId = environmentId;
  if (environmentId === null) {
    mobileSocketGovernor.setHomeMachine(null);
  } else if (nodeId !== undefined) {
    mobileSocketGovernor.setHomeMachine(nodeId);
  }
  syncActiveRegistryDemand();
}

export function focusMobileMachine(
  machine: GovernedMachineRef | null,
  environmentId?: EnvironmentId | null,
): void {
  demandState.focusedNodeId = machine?.nodeId ?? null;
  demandState.focusedEnvironmentId = environmentId ?? null;
  mobileSocketGovernor.focusMachine(machine);
  syncActiveRegistryDemand();
}

export function setVisibleMobileMachines(machines: ReadonlyArray<GovernedMachineRef>): void {
  mobileSocketGovernor.setVisibleMachines(machines);
}

export function sendMobileMachineInterest(
  environmentId: EnvironmentId,
  machine: GovernedMachineRef,
  level: MobileMachineInterestLevel,
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return dispatchGoat2MachineCommand(environmentId, GOAT2_SET_MACHINE_INTEREST_METHOD, {
    machine,
    level,
  });
}

export function sendMobileOpenMachine(
  environmentId: EnvironmentId,
  machine: GovernedMachineRef,
): Effect.Effect<void, never, EnvironmentRegistry.EnvironmentRegistry> {
  return dispatchGoat2MachineCommand(environmentId, GOAT2_OPEN_MACHINE_METHOD, { machine });
}
