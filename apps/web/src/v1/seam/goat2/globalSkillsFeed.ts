// Shared HostClient-scoped reactive store for GlobalSkills inventory and settings invalidation (Web-S1).
// Shared by Settings › Skills & MCP (skillsMcpHost.ts) and composer triggers (useComposerTriggerSources.ts)
// so rescan, removal, disable/enable toggles, and HostClient reconnects propagate immediately.
import { useSyncExternalStore } from "react";
import type { GlobalSkillEntry, GlobalSkillsInventory, HostSettings } from "@goat2/contracts-rs";
import type { HostClient } from "../../../host/client.ts";
import type { ConnectionState } from "../../../host/transport.ts";

export const DEFAULT_GLOBAL_SKILLS_TTL_MS = 30_000;

export type GlobalSkillsActionOutcome<T = GlobalSkillsInventory> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: string };

export interface GlobalSkillsFeedSnapshot {
  readonly inventory: GlobalSkillsInventory | null;
  readonly skills: ReadonlyArray<GlobalSkillEntry>;
  readonly fetchedAt: number | null;
  readonly loading: boolean;
  readonly error: string | null;
  readonly disabledGlobalSkillsPatch: ReadonlyArray<string> | null;
  readonly disabledBuiltInSkillsPatch: ReadonlyArray<string> | null;
}

const EMPTY_SKILLS: ReadonlyArray<GlobalSkillEntry> = [];

const EMPTY_SNAPSHOT: GlobalSkillsFeedSnapshot = {
  inventory: null,
  skills: EMPTY_SKILLS,
  fetchedAt: null,
  loading: false,
  error: null,
  disabledGlobalSkillsPatch: null,
  disabledBuiltInSkillsPatch: null,
};

function readConnection(client: HostClient): ConnectionState | undefined {
  if (typeof client.getSnapshot !== "function") return undefined;
  const snap = client.getSnapshot();
  if (!snap || typeof snap !== "object") return undefined;
  return "connection" in snap ? snap.connection : undefined;
}

function applyDisabledGlobalToInventory(
  inventory: GlobalSkillsInventory | null,
  disabledNames: ReadonlyArray<string>,
): { readonly inventory: GlobalSkillsInventory | null; readonly changed: boolean } {
  if (!inventory) return { inventory: null, changed: false };
  const disabledSet = new Set(disabledNames);
  let changed = false;
  const nextSkills = inventory.skills.map((skill) => {
    const nextEnabled = !disabledSet.has(skill.name);
    if (skill.enabled === nextEnabled) return skill;
    changed = true;
    return { ...skill, enabled: nextEnabled };
  });
  if (!changed) return { inventory, changed: false };
  return {
    inventory: { ...inventory, skills: nextSkills },
    changed: true,
  };
}

class GlobalSkillsClientStore {
  private readonly client: HostClient;
  private inventory: GlobalSkillsInventory | null = null;
  private fetchedAt: number | null = null;
  private loading = false;
  private error: string | null = null;
  private disabledGlobalSkillsPatch: ReadonlyArray<string> | null = null;
  private disabledBuiltInSkillsPatch: ReadonlyArray<string> | null = null;
  private lastSyncedSettingsRef: Pick<
    HostSettings,
    "disabledGlobalSkills" | "disabledBuiltInSkills"
  > | null = null;
  private snapshot: GlobalSkillsFeedSnapshot = EMPTY_SNAPSHOT;
  private seq = 0;
  private inFlightRescan: Promise<GlobalSkillsActionOutcome> | null = null;
  private readonly listeners = new Set<() => void>();
  private unsubConnection: (() => void) | null = null;
  private lastConnection: ConnectionState | undefined = undefined;

  constructor(client: HostClient) {
    this.client = client;
    this.lastConnection = readConnection(client);
  }

  private publish(): void {
    this.snapshot = {
      inventory: this.inventory,
      skills: this.inventory?.skills ?? EMPTY_SKILLS,
      fetchedAt: this.fetchedAt,
      loading: this.loading,
      error: this.error,
      disabledGlobalSkillsPatch: this.disabledGlobalSkillsPatch,
      disabledBuiltInSkillsPatch: this.disabledBuiltInSkillsPatch,
    };
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  private attachConnectionWatcher(): void {
    if (this.unsubConnection || typeof this.client.subscribe !== "function") return;
    this.lastConnection = readConnection(this.client);
    this.unsubConnection = this.client.subscribe(() => {
      const nextConnection = readConnection(this.client);
      const prevConnection = this.lastConnection;
      this.lastConnection = nextConnection;
      if (prevConnection === nextConnection) return;

      if (nextConnection !== undefined && nextConnection !== "open") {
        // Leaving "open" invalidates cached timestamps and cancels stale in-flight rescans.
        this.seq += 1;
        this.inFlightRescan = null;
        this.fetchedAt = null;
        this.lastSyncedSettingsRef = null;
        if (this.loading) {
          this.loading = false;
        }
        this.publish();
        return;
      }

      if (prevConnection !== undefined && prevConnection !== "open" && nextConnection === "open") {
        // Reconnected: clear stale optimistic patches; only start a rescan if one hasn't already
        // been started or completed since the disconnect invalidated `fetchedAt`.
        this.disabledGlobalSkillsPatch = null;
        this.disabledBuiltInSkillsPatch = null;
        this.lastSyncedSettingsRef = null;
        this.publish();
        if (this.listeners.size > 0 && this.fetchedAt === null && this.inFlightRescan === null) {
          void this.rescan({ force: false });
        }
      }
    });
  }

  private detachConnectionWatcher(): void {
    if (this.unsubConnection) {
      this.unsubConnection();
      this.unsubConnection = null;
    }
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      activeStores.add(this);
      this.attachConnectionWatcher();
    }
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.detachConnectionWatcher();
        activeStores.delete(this);
      }
    };
  };

  readonly getSnapshot = (): GlobalSkillsFeedSnapshot => this.snapshot;

  readonly getServerSnapshot = (): GlobalSkillsFeedSnapshot => EMPTY_SNAPSHOT;

  invalidate(): void {
    this.fetchedAt = null;
    this.publish();
  }

  notifySettingsChanged(patch: {
    readonly disabledGlobalSkills?: ReadonlyArray<string>;
    readonly disabledBuiltInSkills?: ReadonlyArray<string>;
  }): void {
    let changed = false;
    if (patch.disabledGlobalSkills !== undefined) {
      // Cancel any pre-toggle in-flight rescan so a stale response can never overwrite the toggle.
      this.seq += 1;
      this.inFlightRescan = null;
      this.loading = false;
      this.disabledGlobalSkillsPatch = [...patch.disabledGlobalSkills];
      const updated = applyDisabledGlobalToInventory(this.inventory, patch.disabledGlobalSkills);
      this.inventory = updated.inventory;
      this.fetchedAt = null;
      changed = true;
    }
    if (patch.disabledBuiltInSkills !== undefined) {
      this.disabledBuiltInSkillsPatch = [...patch.disabledBuiltInSkills];
      changed = true;
    }
    if (changed) {
      this.publish();
    }
  }

  syncSettingsFromHost(
    settings: Pick<HostSettings, "disabledGlobalSkills" | "disabledBuiltInSkills">,
  ): void {
    // Ignore synchronous cached replays of the exact same HostSettings reference (e.g. a newly
    // mounted watcher receiving an older cached frame) so they cannot clobber an active patch.
    if (settings === this.lastSyncedSettingsRef) {
      return;
    }
    this.lastSyncedSettingsRef = settings;
    const hadPatch =
      this.disabledGlobalSkillsPatch !== null || this.disabledBuiltInSkillsPatch !== null;
    this.disabledGlobalSkillsPatch = null;
    this.disabledBuiltInSkillsPatch = null;
    const updated = applyDisabledGlobalToInventory(this.inventory, settings.disabledGlobalSkills);
    this.inventory = updated.inventory;
    if (hadPatch || updated.changed) {
      this.publish();
    }
  }

  ensureLoaded(options?: {
    readonly maxAgeMs?: number;
    readonly now?: () => number;
  }): Promise<GlobalSkillsActionOutcome> | null {
    const maxAgeMs = options?.maxAgeMs ?? DEFAULT_GLOBAL_SKILLS_TTL_MS;
    const now = options?.now ?? Date.now;
    if (this.fetchedAt !== null && now() - this.fetchedAt < maxAgeMs) {
      return null;
    }
    if (this.inFlightRescan) {
      return this.inFlightRescan;
    }
    return this.rescan({ force: false });
  }

  rescan(options?: { readonly force?: boolean }): Promise<GlobalSkillsActionOutcome> {
    const force = options?.force === true;
    if (!force && this.inFlightRescan) {
      return this.inFlightRescan;
    }
    const seq = ++this.seq;
    this.loading = true;
    this.error = null;
    this.publish();

    let request: Promise<Awaited<ReturnType<HostClient["rescanGlobalSkills"]>>>;
    try {
      request = this.client.rescanGlobalSkills();
    } catch (err: unknown) {
      request = Promise.reject(err);
    }

    const run = request
      .then((result): GlobalSkillsActionOutcome => {
        if (this.seq !== seq) {
          return result.ok && result.value?.globalSkills
            ? { ok: true, value: result.value.globalSkills }
            : { ok: false, error: result.error?.message || "Failed to scan global skills." };
        }
        this.loading = false;
        if (!result.ok || !result.value?.globalSkills) {
          // Never cache a failed rescan so the next open or reconnect retries cleanly.
          const error = result.error?.message || "Could not scan global skills on the host.";
          this.error = error;
          this.publish();
          return { ok: false, error };
        }
        const rawInventory = result.value.globalSkills;
        const nextInventory =
          this.disabledGlobalSkillsPatch !== null
            ? (applyDisabledGlobalToInventory(rawInventory, this.disabledGlobalSkillsPatch)
                .inventory ?? rawInventory)
            : rawInventory;
        this.inventory = nextInventory;
        this.fetchedAt = Date.now();
        this.error = null;
        this.publish();
        return { ok: true, value: nextInventory };
      })
      .catch((err: unknown): GlobalSkillsActionOutcome => {
        const message =
          err instanceof Error && err.message
            ? err.message
            : "Could not scan global skills on the host.";
        if (this.seq === seq) {
          this.loading = false;
          this.error = message;
          this.publish();
        }
        return { ok: false, error: message };
      })
      .finally(() => {
        if (this.inFlightRescan === run) {
          this.inFlightRescan = null;
        }
      });

    this.inFlightRescan = run;
    return run;
  }

  async remove(name: string): Promise<GlobalSkillsActionOutcome> {
    const seq = ++this.seq;
    this.inFlightRescan = null;
    this.loading = true;
    this.error = null;
    this.publish();

    try {
      const result = await this.client.removeGlobalSkill(name);
      if (this.seq !== seq) {
        return result.ok && result.value?.globalSkills
          ? { ok: true, value: result.value.globalSkills }
          : { ok: false, error: result.error?.message || "Failed to remove global skill." };
      }
      this.loading = false;
      if (!result.ok || !result.value?.globalSkills) {
        const error = result.error?.message || "Could not remove global skill on the host.";
        this.error = error;
        this.publish();
        return { ok: false, error };
      }
      if (this.disabledGlobalSkillsPatch?.includes(name)) {
        this.disabledGlobalSkillsPatch = this.disabledGlobalSkillsPatch.filter(
          (entry) => entry !== name,
        );
      }
      const rawInventory = result.value.globalSkills;
      const nextInventory =
        this.disabledGlobalSkillsPatch !== null
          ? (applyDisabledGlobalToInventory(rawInventory, this.disabledGlobalSkillsPatch)
              .inventory ?? rawInventory)
          : rawInventory;
      this.inventory = nextInventory;
      this.fetchedAt = Date.now();
      this.error = null;
      this.publish();
      return { ok: true, value: nextInventory };
    } catch (err: unknown) {
      const message =
        err instanceof Error && err.message
          ? err.message
          : "Could not remove global skill on the host.";
      if (this.seq === seq) {
        this.loading = false;
        this.error = message;
        this.publish();
      }
      return { ok: false, error: message };
    }
  }

  teardown(): void {
    this.seq += 1;
    this.inFlightRescan = null;
    this.lastSyncedSettingsRef = null;
    this.detachConnectionWatcher();
    this.listeners.clear();
  }
}

const EMPTY_STORE = {
  subscribe: (_listener: () => void) => () => {},
  getSnapshot: () => EMPTY_SNAPSHOT,
  getServerSnapshot: () => EMPTY_SNAPSHOT,
};

let storeEpoch = 0;
const storesByClient = new WeakMap<
  HostClient,
  { readonly epoch: number; readonly store: GlobalSkillsClientStore }
>();
const activeStores = new Set<GlobalSkillsClientStore>();

function getStore(client: HostClient): GlobalSkillsClientStore {
  const existing = storesByClient.get(client);
  if (existing && existing.epoch === storeEpoch) {
    return existing.store;
  }
  const store = new GlobalSkillsClientStore(client);
  storesByClient.set(client, { epoch: storeEpoch, store });
  return store;
}

/** Subscribes to the shared HostClient-scoped GlobalSkills feed (zero useEffect / zero manual memo). */
export function useGlobalSkillsFeed(client: HostClient | null): GlobalSkillsFeedSnapshot {
  const store = client ? getStore(client) : EMPTY_STORE;
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getServerSnapshot);
}

export function getGlobalSkillsFeedSnapshot(client: HostClient | null): GlobalSkillsFeedSnapshot {
  return client ? getStore(client).getSnapshot() : EMPTY_SNAPSHOT;
}

export function subscribeGlobalSkillsFeed(
  client: HostClient | null,
  listener: () => void,
): () => void {
  return client ? getStore(client).subscribe(listener) : EMPTY_STORE.subscribe(listener);
}

export function rescanGlobalSkillsFeed(
  client: HostClient | null,
  options?: { readonly force?: boolean },
): Promise<GlobalSkillsActionOutcome> {
  if (!client) {
    return Promise.resolve({ ok: false, error: "Not connected to the GOAT host." });
  }
  return getStore(client).rescan(options);
}

export function ensureGlobalSkillsLoaded(
  client: HostClient | null,
  options?: { readonly maxAgeMs?: number; readonly now?: () => number },
): Promise<GlobalSkillsActionOutcome> | null {
  if (!client) return null;
  return getStore(client).ensureLoaded(options);
}

export function removeGlobalSkillFromFeed(
  client: HostClient | null,
  name: string,
): Promise<GlobalSkillsActionOutcome> {
  if (!client) {
    return Promise.resolve({ ok: false, error: "Not connected to the GOAT host." });
  }
  return getStore(client).remove(name);
}

export function invalidateGlobalSkillsFeed(client: HostClient | null): void {
  if (!client) return;
  getStore(client).invalidate();
}

export function notifyGlobalSkillsSettingsChanged(
  client: HostClient | null,
  patch: {
    readonly disabledGlobalSkills?: ReadonlyArray<string>;
    readonly disabledBuiltInSkills?: ReadonlyArray<string>;
  },
): void {
  if (!client) return;
  getStore(client).notifySettingsChanged(patch);
}

export function syncGlobalSkillsSettingsFromHost(
  client: HostClient | null,
  settings: Pick<HostSettings, "disabledGlobalSkills" | "disabledBuiltInSkills">,
): void {
  if (!client) return;
  getStore(client).syncSettingsFromHost(settings);
}

export function __resetGlobalSkillsFeedForTests(): void {
  for (const store of [...activeStores]) {
    store.teardown();
  }
  activeStores.clear();
  storeEpoch += 1;
}
