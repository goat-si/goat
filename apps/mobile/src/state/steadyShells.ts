import {
  AVAILABLE_CONNECTION_STATE,
  presentConnectionState,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import {
  enabledEnvironmentIds,
  type EnvironmentCatalogState,
} from "@goat2/client-runtime/state/connections";
import {
  EMPTY_STEADY_SHELLS_STATE,
  stepSteadyShells,
  type EnvironmentShellState,
  type SteadyShellInput,
} from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, OrchestrationV2ShellSnapshot } from "@goat2/contracts";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";

import {
  defaultHotShellKvStore,
  readHotShellSnapshotSync,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";

/**
 * Maximum number of machines subscribed live at once (1 focused + up to 2 pinned/recent).
 * Keeps mobile fleet memory and atom fan-in O(1) instead of O(N) across 30 machines.
 */
export const MAX_LIVE_MACHINES = 3;
export const MAX_PINNED_MACHINES = 5;
export const MAX_RECENT_MACHINES = 5;
export const FLEET_PREFERENCES_KEY = "goat.fleet.preferences.v1";

interface PersistedFleetPreferences {
  readonly schemaVersion: 1;
  readonly focusedMachineId: EnvironmentId | null;
  readonly pinnedMachineIds: ReadonlyArray<EnvironmentId>;
  readonly recentMachineIds: ReadonlyArray<EnvironmentId>;
}

function parseEnvironmentIdArray(value: unknown, limit: number): ReadonlyArray<EnvironmentId> {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const result: Array<EnvironmentId> = [];
  for (const item of value) {
    if (typeof item !== "string" || item.length === 0 || seen.has(item)) continue;
    seen.add(item);
    result.push(item as EnvironmentId);
    if (result.length >= limit) break;
  }
  return result;
}

function readPersistedFleetPreferencesSync(
  kv: HotShellKvStore = defaultHotShellKvStore,
): PersistedFleetPreferences {
  try {
    const raw = kv.getStringSync(FLEET_PREFERENCES_KEY);
    if (raw !== null && raw.trim() !== "") {
      const parsed = JSON.parse(raw) as unknown;
      if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
        const record = parsed as Record<string, unknown>;
        if (record.schemaVersion === 1) {
          const focused =
            typeof record.focusedMachineId === "string" && record.focusedMachineId.length > 0
              ? (record.focusedMachineId as EnvironmentId)
              : null;
          return {
            schemaVersion: 1,
            focusedMachineId: focused,
            pinnedMachineIds: parseEnvironmentIdArray(
              record.pinnedMachineIds,
              MAX_PINNED_MACHINES,
            ),
            recentMachineIds: parseEnvironmentIdArray(
              record.recentMachineIds,
              MAX_RECENT_MACHINES,
            ),
          };
        }
      }
    }
  } catch {
    // Non-fatal: fall back cleanly to hot-shell activeMachineId / empty preferences.
  }

  const hotShellActive = readHotShellSnapshotSync()?.activeMachineId ?? null;
  return {
    schemaVersion: 1,
    focusedMachineId:
      typeof hotShellActive === "string" && hotShellActive.length > 0
        ? (hotShellActive as EnvironmentId)
        : null,
    pinnedMachineIds: [],
    recentMachineIds: [],
  };
}

function writePersistedFleetPreferencesSync(
  preferences: Omit<PersistedFleetPreferences, "schemaVersion">,
  kv: HotShellKvStore = defaultHotShellKvStore,
): void {
  try {
    const payload: PersistedFleetPreferences = {
      schemaVersion: 1,
      focusedMachineId: preferences.focusedMachineId,
      pinnedMachineIds: preferences.pinnedMachineIds.slice(0, MAX_PINNED_MACHINES),
      recentMachineIds: preferences.recentMachineIds.slice(0, MAX_RECENT_MACHINES),
    };
    kv.setStringSync(FLEET_PREFERENCES_KEY, JSON.stringify(payload));
  } catch {
    // Non-fatal: in-memory atoms remain consistent even if KV write fails.
  }
}

const initialFleetPreferences = readPersistedFleetPreferencesSync();

/**
 * The currently focused machine, initialized synchronously from persisted fleet preferences
 * (falling back to the L1 hot-shell snapshot).
 */
export const focusedMachineIdAtom = Atom.make<EnvironmentId | null>(
  initialFleetPreferences.focusedMachineId,
).pipe(Atom.keepAlive, Atom.withLabel("mobile-focused-machine-id"));

export const pinnedMachineIdsAtom = Atom.make<ReadonlyArray<EnvironmentId>>(
  initialFleetPreferences.pinnedMachineIds,
).pipe(Atom.keepAlive, Atom.withLabel("mobile-pinned-machine-ids"));

export const recentMachineIdsAtom = Atom.make<ReadonlyArray<EnvironmentId>>(
  initialFleetPreferences.recentMachineIds,
).pipe(Atom.keepAlive, Atom.withLabel("mobile-recent-machine-ids"));

type MachineFocusHandler = (environmentId: EnvironmentId | null) => void;
let machineFocusHandler: MachineFocusHandler | null = null;

/**
 * Registers a runtime hook (wired in `state/shell.ts` to `focusMobileMachine`) so focus
 * changes propagate to the mobile socket governor without introducing circular imports.
 */
export function registerMachineFocusHandler(handler: MachineFocusHandler | null): () => void {
  machineFocusHandler = handler;
  return () => {
    if (machineFocusHandler === handler) {
      machineFocusHandler = null;
    }
  };
}

function persistFleetPreferencesFromRegistry(
  registry: Pick<AtomRegistry.AtomRegistry, "get">,
  kv: HotShellKvStore = defaultHotShellKvStore,
): void {
  writePersistedFleetPreferencesSync(
    {
      focusedMachineId: registry.get(focusedMachineIdAtom),
      pinnedMachineIds: registry.get(pinnedMachineIdsAtom),
      recentMachineIds: registry.get(recentMachineIdsAtom),
    },
    kv,
  );
}

/**
 * Re-hydrates `focusedMachineIdAtom`, `pinnedMachineIdsAtom`, and `recentMachineIdsAtom`
 * synchronously from persisted fleet preferences.
 */
export function hydrateFleetPreferences(
  registry: Pick<AtomRegistry.AtomRegistry, "set">,
  kv: HotShellKvStore = defaultHotShellKvStore,
): PersistedFleetPreferences {
  const loaded = readPersistedFleetPreferencesSync(kv);
  registry.set(focusedMachineIdAtom, loaded.focusedMachineId);
  registry.set(pinnedMachineIdsAtom, loaded.pinnedMachineIds);
  registry.set(recentMachineIdsAtom, loaded.recentMachineIds);
  return loaded;
}

export function setFocusedMachine(
  registry: Pick<AtomRegistry.AtomRegistry, "get" | "set">,
  environmentId: EnvironmentId | null,
): void {
  const previousFocused = registry.get(focusedMachineIdAtom);
  if (previousFocused !== environmentId) {
    registry.set(focusedMachineIdAtom, environmentId);
  }
  if (environmentId !== null) {
    const previousRecent = registry.get(recentMachineIdsAtom);
    const nextRecent = [
      environmentId,
      ...previousRecent.filter((candidate) => candidate !== environmentId),
    ].slice(0, MAX_RECENT_MACHINES);
    if (
      nextRecent.length !== previousRecent.length ||
      nextRecent.some((id, index) => id !== previousRecent[index])
    ) {
      registry.set(recentMachineIdsAtom, nextRecent);
    }
  }
  persistFleetPreferencesFromRegistry(registry);
  if (previousFocused !== environmentId) {
    machineFocusHandler?.(environmentId);
  }
}

export function recordMachineFocus(
  registry: Pick<AtomRegistry.AtomRegistry, "get" | "set">,
  environmentId: EnvironmentId,
): void {
  setFocusedMachine(registry, environmentId);
}

export function togglePinnedMachine(
  registry: Pick<AtomRegistry.AtomRegistry, "get" | "set">,
  environmentId: EnvironmentId,
): ReadonlyArray<EnvironmentId> {
  const previousPinned = registry.get(pinnedMachineIdsAtom);
  const exists = previousPinned.includes(environmentId);
  const nextPinned = exists
    ? previousPinned.filter((candidate) => candidate !== environmentId)
    : [environmentId, ...previousPinned].slice(0, MAX_PINNED_MACHINES);
  registry.set(pinnedMachineIdsAtom, nextPinned);
  persistFleetPreferencesFromRegistry(registry);
  return nextPinned;
}

export interface LiveEnvironmentSelectionInput {
  readonly enabledIds: ReadonlyArray<EnvironmentId>;
  readonly focusedId?: EnvironmentId | null;
  readonly pinnedIds?: ReadonlyArray<EnvironmentId>;
  readonly recentIds?: ReadonlyArray<EnvironmentId>;
  readonly maxLiveMachines?: number;
}

export function selectLiveEnvironmentIds(
  input: LiveEnvironmentSelectionInput,
): ReadonlyArray<EnvironmentId> {
  const cap = Math.max(1, Math.floor(input.maxLiveMachines ?? MAX_LIVE_MACHINES));
  if (input.enabledIds.length <= cap && !input.focusedId && !input.pinnedIds?.length) {
    return input.enabledIds;
  }

  const enabledSet = new Set(input.enabledIds);
  const selected: Array<EnvironmentId> = [];
  const seen = new Set<EnvironmentId>();

  const addIfEnabled = (environmentId: EnvironmentId | null | undefined) => {
    if (environmentId === null || environmentId === undefined) return;
    if (selected.length >= cap) return;
    if (!enabledSet.has(environmentId) || seen.has(environmentId)) return;
    seen.add(environmentId);
    selected.push(environmentId);
  };

  // 1. Focused machine always takes slot #1.
  addIfEnabled(input.focusedId);
  // 2. Pinned machines take remaining slots up to MAX_LIVE_MACHINES.
  for (const environmentId of input.pinnedIds ?? []) {
    addIfEnabled(environmentId);
  }
  // 3. Recently visited machines fill next.
  for (const environmentId of input.recentIds ?? []) {
    addIfEnabled(environmentId);
  }
  // 4. Fallback to first enabled environments (e.g. Home/Hub on cold launch).
  for (const environmentId of input.enabledIds) {
    addIfEnabled(environmentId);
  }

  return selected;
}

export function createScopedSteadyShellAtoms<E>(input: {
  readonly catalogValueAtom: Atom.Atom<EnvironmentCatalogState>;
  readonly liveEnvironmentIdsAtom?: Atom.Atom<ReadonlyArray<EnvironmentId>>;
  readonly focusedIdAtom?: Atom.Atom<EnvironmentId | null>;
  readonly pinnedIdsAtom?: Atom.Atom<ReadonlyArray<EnvironmentId>>;
  readonly recentIdsAtom?: Atom.Atom<ReadonlyArray<EnvironmentId>>;
  readonly snapshotAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<OrchestrationV2ShellSnapshot | null>;
  /**
   * Optional read-only cached snapshot source for sleeping peers (machines outside
   * `MAX_LIVE_MACHINES`) so they surface cached rows without waking live shell streams.
   */
  readonly cachedSnapshotAtom?: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<OrchestrationV2ShellSnapshot | null>;
  readonly shellStateAtom: (environmentId: EnvironmentId) => Atom.Atom<EnvironmentShellState>;
  readonly rowActionsAtom: (environmentId: EnvironmentId) => Atom.Atom<number>;
  readonly connectionStateAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<AsyncResult.AsyncResult<SupervisorConnectionState, E>>;
  readonly maxLiveMachines?: number;
}) {
  const cap = Math.max(1, Math.floor(input.maxLiveMachines ?? MAX_LIVE_MACHINES));

  const liveIdsAtom = Atom.make((get): ReadonlyArray<EnvironmentId> => {
    const enabledIds = [...enabledEnvironmentIds(get(input.catalogValueAtom))];
    if (input.liveEnvironmentIdsAtom !== undefined) {
      const requested = get(input.liveEnvironmentIdsAtom);
      return selectLiveEnvironmentIds({
        enabledIds,
        focusedId: requested[0] ?? null,
        pinnedIds: requested.slice(1),
        maxLiveMachines: cap,
      });
    }
    return selectLiveEnvironmentIds({
      enabledIds,
      focusedId: input.focusedIdAtom ? get(input.focusedIdAtom) : null,
      pinnedIds: input.pinnedIdsAtom ? get(input.pinnedIdsAtom) : undefined,
      recentIds: input.recentIdsAtom ? get(input.recentIdsAtom) : undefined,
      maxLiveMachines: cap,
    });
  }).pipe(Atom.withLabel("mobile-steady-live-environment-ids"));

  const liveCatalogValueAtom = Atom.make((get): EnvironmentCatalogState => {
    const catalog = get(input.catalogValueAtom);
    const liveIds = get(liveIdsAtom);
    if (catalog.entries.size <= cap && liveIds.length === catalog.entries.size) {
      return catalog;
    }
    const entries = new Map(
      liveIds.flatMap((environmentId) => {
        const entry = catalog.entries.get(environmentId);
        return entry === undefined ? [] : ([[environmentId, entry]] as const);
      }),
    );
    return {
      isReady: catalog.isReady,
      entries,
    };
  }).pipe(Atom.withLabel("mobile-steady-live-catalog"));

  // Retains the last shown steady snapshot per environment so a peer rotating out of the
  // bounded MAX_LIVE_MACHINES window stays visible without keeping its live shell stream mounted.
  // Only rows are kept: a null snapshot means "not read yet", never "no threads", so it never
  // replaces rows shown before.
  const lastShownByEnvironment = new Map<EnvironmentId, OrchestrationV2ShellSnapshot | null>();
  let state = EMPTY_STEADY_SHELLS_STATE;
  const stateAtom = Atom.make((get) => {
    const inputs: Array<SteadyShellInput> = [];
    for (const environmentId of get(liveIdsAtom)) {
      const snapshot = get(input.snapshotAtom(environmentId));
      const shell = get(input.shellStateAtom(environmentId));
      const connection = AsyncResult.getOrElse(
        get(input.connectionStateAtom(environmentId)),
        () => AVAILABLE_CONNECTION_STATE,
      );
      const phase =
        connection === AVAILABLE_CONNECTION_STATE
          ? "connecting"
          : presentConnectionState(connection).phase;
      inputs.push({
        environmentId,
        snapshot,
        serverSequence: snapshot?.snapshotSequence ?? null,
        status: shell.status,
        generation: shell.generation,
        connecting: phase === "connecting" || phase === "connected",
        rowActions: get(input.rowActionsAtom(environmentId)),
      });
    }
    state = stepSteadyShells(state, inputs, Date.now());
    const catalogEntries = get(input.catalogValueAtom).entries;
    for (const key of lastShownByEnvironment.keys()) {
      if (!catalogEntries.has(key)) {
        lastShownByEnvironment.delete(key);
      }
    }
    for (const [environmentId, entry] of state.shells) {
      if (entry.shown !== null) lastShownByEnvironment.set(environmentId, entry.shown);
    }
    if (state.releaseAt !== null) {
      const timer = setTimeout(() => get.refreshSelf(), Math.max(0, state.releaseAt - Date.now()));
      get.addFinalizer(() => clearTimeout(timer));
    }
    return state;
  }).pipe(Atom.withLabel("mobile-steady-shells"));

  const isLiveEnvironmentAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get) => get(liveIdsAtom).includes(environmentId)).pipe(
      Atom.withLabel(`mobile-steady-live-flag:${environmentId}`),
    ),
  );

  const snapshotAtom = Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get): OrchestrationV2ShellSnapshot | null => {
      if (get(isLiveEnvironmentAtom(environmentId))) {
        const shown = get(stateAtom).shells.get(environmentId)?.shown;
        if (shown !== undefined && shown !== null) {
          return shown;
        }
        // A live shell that has not read anything yet (it just started, restarted, or its cache
        // read failed) keeps the rows shown before, else the cached ones below.
      }
      // Sleeping peers (machines 4..30) stay strictly isolated from `stateAtom` (no cross-peer
      // invalidations on live ticks) and never mount live `input.snapshotAtom(environmentId)`.
      // Prefer the freshest in-session steady snapshot when the peer previously ran live; on
      // cold launch fall back to the read-only cached snapshot source.
      const lastShown = lastShownByEnvironment.get(environmentId);
      if (lastShown !== undefined) {
        return lastShown;
      }
      if (input.cachedSnapshotAtom !== undefined) {
        return get(input.cachedSnapshotAtom(environmentId));
      }
      return null;
    }).pipe(Atom.withLabel(`mobile-steady-shell-snapshot:${environmentId}`)),
  );

  const holdingAtom = Atom.make((get) => {
    const { shells } = get(stateAtom);
    for (const environmentId of get(liveIdsAtom)) {
      if (shells.get(environmentId)?.shown !== get(input.snapshotAtom(environmentId))) return true;
    }
    return false;
  }).pipe(Atom.withLabel("mobile-steady-shells-holding"));

  return {
    liveIdsAtom,
    liveMachineIdsAtom: liveIdsAtom,
    liveCatalogValueAtom,
    snapshotAtom,
    holdingAtom,
  };
}
