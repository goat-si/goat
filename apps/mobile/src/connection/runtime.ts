import {
  Connection,
  EnvironmentRegistry,
  EnvironmentSupervisor,
  setDefaultGoat2ShellCursorPersistence,
  setDefaultGoat2ThreadCursorPersistence,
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
} from "../persistence/hot-shell-store";
import { appAtomRegistry } from "../state/atom-registry";
import * as BackgroundActivity from "./background-activity";
import { mobileSocketGovernor, setMobileGovernorCommandSink } from "./governor-instance";
import {
  MAX_ACTIVE_MOBILE_SOCKETS,
  type GovernedMachineRef,
  type MobileMachineInterestLevel,
} from "./mobile-socket-governor";
import * as ConnectionPlatform from "./platform";

export const MOBILE_PING_INTERVAL = "45 seconds" as const;
/**
 * Feature switch for bounded `<= 2` active connections on mobile (AGENTS.md cross-lane switch):
 * stays off by default until the host fleet-summary + machine-routed remote inbox channel lands
 * so 3+ machine approvals and decision feeds remain live in the meantime.
 */
export const MOBILE_HYBRID_SOCKET_CAP_ENABLED =
  process.env.EXPO_PUBLIC_GOAT_MOBILE_HYBRID_SOCKET_CAP === "1";
export { MAX_ACTIVE_MOBILE_SOCKETS, mobileSocketGovernor };

const GOAT2_OPEN_MACHINE_METHOD = "goat2.openMachine";
const GOAT2_SET_MACHINE_INTEREST_METHOD = "goat2.setMachineInterest";
const SHELL_CURSOR_KEY_PREFIX = "goat2:shell-cursor:";
const THREAD_CURSOR_KEY_PREFIX = "goat2:thread-cursor:";

declare const module: { readonly hot?: FoundationHotModule } | undefined;

type PersistedCardCursor = NonNullable<Parameters<Goat2ShellCursorPersistence["saveCursor"]>[1]>;
type PersistedThreadCursor = NonNullable<Parameters<Goat2ThreadCursorPersistence["saveCursor"]>[2]>;

function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parsePersistedCardCursor(raw: string | null): PersistedCardCursor | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return null;
    if (typeof parsed.epoch !== "string" || typeof parsed.cardSeq !== "number" || !Number.isFinite(parsed.cardSeq)) {
      return null;
    }
    if (parsed.remotes !== undefined) {
      if (!Array.isArray(parsed.remotes)) return null;
      const remotes: NonNullable<PersistedCardCursor["remotes"]> = [];
      for (const item of parsed.remotes) {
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
      return { epoch: parsed.epoch, cardSeq: parsed.cardSeq, remotes };
    }
    return { epoch: parsed.epoch, cardSeq: parsed.cardSeq };
  } catch {
    return null;
  }
}

function parsePersistedThreadCursor(raw: string | null): PersistedThreadCursor | null {
  if (raw === null || raw.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainObject(parsed)) return null;
    if (typeof parsed.epoch !== "string" || typeof parsed.seq !== "number" || !Number.isFinite(parsed.seq)) {
      return null;
    }
    return { epoch: parsed.epoch, seq: parsed.seq };
  } catch {
    return null;
  }
}

setDefaultGoat2ShellCursorPersistence({
  loadCursor: (environmentId) =>
    parsePersistedCardCursor(
      defaultHotShellKvStore.getStringSync(`${SHELL_CURSOR_KEY_PREFIX}${environmentId}`),
    ),
  saveCursor: (environmentId, cursor) => {
    const key = `${SHELL_CURSOR_KEY_PREFIX}${environmentId}`;
    if (cursor === null) {
      defaultHotShellKvStore.deleteKeySync(key);
    } else {
      defaultHotShellKvStore.setStringSync(key, JSON.stringify(cursor));
    }
  },
});

setDefaultGoat2ThreadCursorPersistence({
  loadCursor: (environmentId, threadId) =>
    parsePersistedThreadCursor(
      defaultHotShellKvStore.getStringSync(
        `${THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`,
      ),
    ),
  saveCursor: (environmentId, threadId, cursor) => {
    const key = `${THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`;
    if (cursor === null) {
      defaultHotShellKvStore.deleteKeySync(key);
    } else {
      defaultHotShellKvStore.setStringSync(key, JSON.stringify(cursor));
    }
  },
});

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

let homeEnvironmentId: EnvironmentId | null = readStoredHubEnvironmentIdSync();
let focusedEnvironmentId: EnvironmentId | null = null;
let focusedNodeId: string | null = null;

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
      // Gate <= 2 active connections behind the hybrid socket switch until host fleet-summary mux lands.
      maxConcurrentConnections: MOBILE_HYBRID_SOCKET_CAP_ENABLED
        ? MAX_ACTIVE_MOBILE_SOCKETS
        : undefined,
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
}>()((args) => dispatchGoat2MachineCommand(args.environmentId, args.method, args.payload));

const syncActiveDemandFn = connectionAtomRuntime.fn<{
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly focusedEnvironmentId: EnvironmentId | null;
  readonly focusedNodeId: string | null;
}>()((args) =>
  Effect.gen(function* () {
    const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
    if (registry.setActiveDemand === undefined) return;
    let resolvedFocus = args.focusedEnvironmentId;
    if (resolvedFocus === null && args.focusedNodeId !== null) {
      const entries = yield* SubscriptionRef.get(registry.entries);
      for (const [envId, entry] of entries) {
        if (
          entry.target._tag === "Goat2PenConnectionTarget" &&
          entry.target.nodeId === args.focusedNodeId
        ) {
          resolvedFocus = envId;
          break;
        }
      }
    }
    yield* registry.setActiveDemand({
      homeEnvironmentId: args.homeEnvironmentId,
      focusedEnvironmentId: resolvedFocus,
    });
  }).pipe(Effect.ignoreCause),
);

function syncActiveRegistryDemand(): void {
  appAtomRegistry.set(syncActiveDemandFn, {
    homeEnvironmentId,
    focusedEnvironmentId,
    focusedNodeId,
  });
}

function dispatchOnHomeSocket(method: string, payload: unknown): void {
  const targetEnvId = homeEnvironmentId;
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
    // When the governor closes Socket #2 for idle / switch-grace / background,
    // also release demand on EnvironmentRegistry so the supervisor does not redial.
    if (info.slot === "direct" && info.reason !== "replaced") {
      if (focusedNodeId === info.nodeId || focusedNodeId === null) {
        focusedEnvironmentId = null;
        focusedNodeId = null;
        syncActiveRegistryDemand();
      }
    }
  },
});

export function setMobileHomeEnvironment(
  environmentId: EnvironmentId | null,
  nodeId?: string | null,
): void {
  homeEnvironmentId = environmentId;
  mobileSocketGovernor.setHomeMachine(nodeId ?? null);
  syncActiveRegistryDemand();
}

export function focusMobileMachine(
  machine: GovernedMachineRef | null,
  environmentId?: EnvironmentId | null,
): void {
  focusedNodeId = machine?.nodeId ?? null;
  focusedEnvironmentId = environmentId ?? null;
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
