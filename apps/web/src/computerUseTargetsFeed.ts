// Reactive HostClient + threadId scoped cache for zero-prompt `list_desktop_apps` (5s TTL).
// Fetched ONLY when `@` has a non-empty query or `@app:`/`@window:` prefix — NEVER on bare `@`.
// Gated on `host_status.desktopApps` via `HostCapabilityFeed` (split-feature switch) so older
// hosts never receive unknown frames or show spurious transport timeouts as "Computer use unavailable".
import { useSyncExternalStore } from "react";
import type { ComputerUseTargets, CuApp } from "@goat2/client";
import type { HostClient } from "./host/client.ts";
import type { ConnectionState } from "./host/transport.ts";
import { createKeyedStores } from "./lib/keyedStores.ts";

export const COMPUTER_USE_TARGETS_TTL_MS = 5_000;

export interface ComputerUseTargetsFeedSnapshot {
  readonly targets: ComputerUseTargets | null;
  readonly apps: ReadonlyArray<CuApp>;
  readonly status: ComputerUseTargets["status"] | null;
  readonly reason: string | null;
  readonly settingsAction: string | null;
  readonly fetchedAt: number | null;
  readonly loading: boolean;
  readonly supported: boolean;
}

const EMPTY_APPS: ReadonlyArray<CuApp> = [];

const EMPTY_SNAPSHOT: ComputerUseTargetsFeedSnapshot = {
  targets: null,
  apps: EMPTY_APPS,
  status: null,
  reason: null,
  settingsAction: null,
  fetchedAt: null,
  loading: false,
  supported: true,
};

function readConnection(client: HostClient): ConnectionState | undefined {
  if (typeof client.getSnapshot !== "function") return undefined;
  const snap = client.getSnapshot();
  if (!snap || typeof snap !== "object") return undefined;
  return "connection" in snap ? snap.connection : undefined;
}

interface EnsureOptions {
  readonly maxAgeMs?: number;
  readonly now?: () => number;
  readonly force?: boolean;
}

class ComputerUseTargetsStore {
  private readonly client: HostClient;
  private readonly threadId: string | null;
  private readonly onUsed: () => void;
  private targets: ComputerUseTargets | null = null;
  private fetchedAt: number | null = null;
  private loading = false;
  private supported = true;
  private snapshot: ComputerUseTargetsFeedSnapshot = EMPTY_SNAPSHOT;
  private inFlight: Promise<void> | null = null;
  private seq = 0;
  private readonly listeners = new Set<() => void>();
  private unsubConnection: (() => void) | null = null;
  private unsubCapability: (() => void) | null = null;
  private capabilityEnabled: boolean | null = null;
  private pendingEnsure: EnsureOptions | null = null;
  private lastConnection: ConnectionState | undefined;

  constructor(client: HostClient, threadId: string | null, onUsed: () => void) {
    this.client = client;
    this.threadId = threadId;
    this.onUsed = onUsed;
    this.lastConnection = readConnection(client);
    // Mock clients without `watchComputerUseTargetsCapability` allow direct RPC testing.
    if (typeof client.watchComputerUseTargetsCapability !== "function") {
      this.capabilityEnabled = true;
    }
  }

  private publish(): void {
    this.snapshot = {
      targets: this.targets,
      apps: this.targets?.apps ?? EMPTY_APPS,
      status: this.targets?.status ?? null,
      reason: this.targets?.reason ?? null,
      settingsAction: this.targets?.settingsAction ?? null,
      fetchedAt: this.fetchedAt,
      loading: this.loading,
      supported: this.supported,
    };
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  private attachWatchers(): void {
    if (
      !this.unsubCapability &&
      typeof this.client.watchComputerUseTargetsCapability === "function"
    ) {
      this.unsubCapability = this.client.watchComputerUseTargetsCapability((enabled) => {
        const prev = this.capabilityEnabled;
        this.capabilityEnabled = enabled;
        if (enabled === false) {
          this.pendingEnsure = null;
          if (this.supported || this.loading || this.targets !== null) {
            this.supported = false;
            this.loading = false;
            this.targets = null;
            this.publish();
          }
          return;
        }
        if (enabled === true) {
          if (!this.supported) {
            this.supported = true;
            this.publish();
          }
          if (prev !== true && this.pendingEnsure) {
            const opts = this.pendingEnsure;
            this.pendingEnsure = null;
            void this.runFetch(opts);
          }
        }
      });
    }
    const subscribeConn =
      typeof (this.client as { subscribeConnection?: (cb: () => void) => () => void }).subscribeConnection === "function"
        ? (this.client as { subscribeConnection: (cb: () => void) => () => void }).subscribeConnection
        : this.client.subscribe;
    if (this.unsubConnection || typeof subscribeConn !== "function") return;
    this.lastConnection = readConnection(this.client);
    this.unsubConnection = subscribeConn(() => {
      const next = readConnection(this.client);
      const prev = this.lastConnection;
      this.lastConnection = next;
      if (prev === next) return;
      if (next !== undefined && next !== "open") {
        this.seq += 1;
        this.inFlight = null;
        this.fetchedAt = null;
        this.loading = false;
        this.pendingEnsure = null;
        this.publish();
      } else if (prev !== undefined && prev !== "open" && next === "open") {
        this.supported = this.capabilityEnabled !== false;
        this.fetchedAt = null;
        this.publish();
      }
    });
  }

  private detachWatchers(): void {
    if (this.unsubConnection) {
      this.unsubConnection();
      this.unsubConnection = null;
    }
    if (this.unsubCapability) {
      this.unsubCapability();
      this.unsubCapability = null;
      if (typeof this.client.watchComputerUseTargetsCapability === "function") {
        this.capabilityEnabled = null;
      }
    }
    this.pendingEnsure = null;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      this.onUsed();
      this.attachWatchers();
    }
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.detachWatchers();
      }
    };
  };

  isIdle(): boolean {
    return this.listeners.size === 0 && this.inFlight === null;
  }

  release(): void {
    this.detachWatchers();
  }

  readonly getSnapshot = (): ComputerUseTargetsFeedSnapshot => this.snapshot;

  ensureLoaded(options?: EnsureOptions): Promise<void> | null {
    if (
      !this.unsubCapability &&
      typeof this.client.watchComputerUseTargetsCapability === "function"
    ) {
      this.attachWatchers();
    }
    if (this.capabilityEnabled === false) {
      if (this.supported || this.targets !== null) {
        this.supported = false;
        this.targets = null;
        this.publish();
      }
      return null;
    }
    if (this.capabilityEnabled === null) {
      this.pendingEnsure = options ?? {};
      return null;
    }
    return this.runFetch(options);
  }

  private runFetch(options?: EnsureOptions): Promise<void> | null {
    if (!this.supported && !options?.force) return null;
    if (typeof this.client.listComputerUseTargets !== "function") {
      if (this.supported) {
        this.supported = false;
        this.publish();
      }
      return null;
    }
    const maxAgeMs = options?.maxAgeMs ?? COMPUTER_USE_TARGETS_TTL_MS;
    const now = options?.now ?? Date.now;
    if (!options?.force && this.fetchedAt !== null && now() - this.fetchedAt < maxAgeMs) {
      return null;
    }
    if (!options?.force && this.inFlight) {
      return this.inFlight;
    }

    const seq = ++this.seq;
    this.loading = true;
    this.publish();

    const run = Promise.resolve()
      .then(() =>
        this.client.listComputerUseTargets({
          ...(this.threadId ? { threadId: this.threadId } : {}),
        }),
      )
      .then((answer) => {
        if (this.seq !== seq) return;
        this.loading = false;
        if (answer.ok) {
          this.targets = answer.value;
          this.fetchedAt = now();
          this.supported = true;
        } else if (answer.unsupported) {
          this.supported = false;
          this.targets = null;
        } else {
          // Never fabricate a "Computer use unavailable" Settings row from a transient transport error.
          this.targets = null;
          this.fetchedAt = now();
        }
        this.publish();
      })
      .catch(() => {
        if (this.seq !== seq) return;
        this.loading = false;
        this.targets = null;
        this.publish();
      })
      .finally(() => {
        if (this.inFlight === run) {
          this.inFlight = null;
        }
      });

    this.inFlight = run;
    return run;
  }
}

/** One list per thread; the new-chat page has the empty key. */
const stores = createKeyedStores((client: HostClient, key: string, onUsed) => new ComputerUseTargetsStore(client, key === "" ? null : key, onUsed));

const NOOP_SUBSCRIBE = () => () => {};
const GET_EMPTY_SNAPSHOT = () => EMPTY_SNAPSHOT;

export function ensureComputerUseTargetsLoaded(
  client: HostClient | null | undefined,
  threadId: string | null,
  options?: EnsureOptions,
): Promise<void> | null {
  if (!client) return null;
  return stores.get(client, threadId ?? "").ensureLoaded(options);
}

export function useComputerUseTargetsFeed(
  client: HostClient | null | undefined,
  threadId: string | null,
): ComputerUseTargetsFeedSnapshot {
  const store = client ? stores.get(client, threadId ?? "") : null;
  return useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store ? store.getSnapshot : GET_EMPTY_SNAPSHOT,
    GET_EMPTY_SNAPSHOT,
  );
}

export function __resetComputerUseTargetsFeedForTests(): void {
  stores.clear();
}

/** The list kept for a thread, if any. */
export function computerUseTargetsFeedForTest(client: HostClient, threadId: string | null): ComputerUseTargetsStore | undefined {
  return stores.peek(client, threadId ?? "");
}
