// Reactive HostClient + cwd scoped cache for the composer `$` catalog (`rescan_global_skills`, 30s TTL).
// Waits for `host_status` via `HostCapabilityFeed` (every goat2 host serves the read) and falls back
// gracefully if an RPC fails, times out, or an older host rejects the scoped fields.
import { useSyncExternalStore } from "react";
import type { ComposerSkillCatalog, ComposerSkillEntry } from "@goat2/client";
import type { HostClient } from "./host/client.ts";
import type { ConnectionState } from "./host/transport.ts";
import { createKeyedStores } from "./lib/keyedStores.ts";

export const COMPOSER_SKILL_CATALOG_TTL_MS = 30_000;

export interface ComposerSkillCatalogFeedSnapshot {
  readonly catalog: ComposerSkillCatalog | null;
  readonly skills: ReadonlyArray<ComposerSkillEntry>;
  readonly fetchedAt: number | null;
  readonly loading: boolean;
  readonly supported: boolean;
  readonly error: string | null;
}

const EMPTY_SKILLS: ReadonlyArray<ComposerSkillEntry> = [];

const EMPTY_SNAPSHOT: ComposerSkillCatalogFeedSnapshot = {
  catalog: null,
  skills: EMPTY_SKILLS,
  fetchedAt: null,
  loading: false,
  supported: true,
  error: null,
};

function readConnection(client: HostClient): ConnectionState | undefined {
  if (typeof client.getSnapshot !== "function") return undefined;
  const snap = client.getSnapshot();
  if (!snap || typeof snap !== "object") return undefined;
  return "connection" in snap ? snap.connection : undefined;
}

interface EnsureOptions {
  readonly threadId?: string | null;
  /** The thread's machine when it runs on another one: its catalog is read there. */
  readonly machine?: { readonly nodeId: string; readonly name: string } | null;
  readonly maxAgeMs?: number;
  readonly now?: () => number;
  readonly force?: boolean;
}

class ComposerSkillCatalogStore {
  private readonly client: HostClient;
  private readonly cwd: string | null;
  private readonly onUsed: () => void;
  private catalog: ComposerSkillCatalog | null = null;
  private fetchedAt: number | null = null;
  private loading = false;
  private supported = true;
  private error: string | null = null;
  private snapshot: ComposerSkillCatalogFeedSnapshot = EMPTY_SNAPSHOT;
  private inFlight: Promise<void> | null = null;
  private seq = 0;
  private readonly listeners = new Set<() => void>();
  private unsubConnection: (() => void) | null = null;
  private unsubCapability: (() => void) | null = null;
  private capabilityEnabled: boolean | null = null;
  private pendingEnsure: EnsureOptions | null = null;
  private lastConnection: ConnectionState | undefined;

  constructor(client: HostClient, cwd: string | null, onUsed: () => void) {
    this.client = client;
    this.cwd = cwd;
    this.onUsed = onUsed;
    this.lastConnection = readConnection(client);
    // Mock clients without `watchComposerSkillsCapability` allow direct RPC testing.
    if (typeof client.watchComposerSkillsCapability !== "function") {
      this.capabilityEnabled = true;
    }
  }

  private publish(): void {
    this.snapshot = {
      catalog: this.catalog,
      skills: this.catalog?.skills ?? EMPTY_SKILLS,
      fetchedAt: this.fetchedAt,
      loading: this.loading,
      supported: this.supported,
      error: this.error,
    };
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  private attachWatchers(): void {
    if (!this.unsubCapability && typeof this.client.watchComposerSkillsCapability === "function") {
      this.unsubCapability = this.client.watchComposerSkillsCapability((enabled) => {
        const prev = this.capabilityEnabled;
        this.capabilityEnabled = enabled;
        if (enabled === false) {
          this.pendingEnsure = null;
          if (this.supported || this.loading) {
            this.supported = false;
            this.loading = false;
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
      if (typeof this.client.watchComposerSkillsCapability === "function") {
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

  readonly getSnapshot = (): ComposerSkillCatalogFeedSnapshot => this.snapshot;

  readonly getServerSnapshot = (): ComposerSkillCatalogFeedSnapshot => EMPTY_SNAPSHOT;

  ensureLoaded(options?: EnsureOptions): Promise<void> | null {
    // Attach capability watcher even when ensureLoaded is called outside a React subscriber.
    if (!this.unsubCapability && typeof this.client.watchComposerSkillsCapability === "function") {
      this.attachWatchers();
    }
    if (this.capabilityEnabled === false) {
      if (this.supported) {
        this.supported = false;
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
    if (typeof this.client.listComposerSkills !== "function") {
      if (this.supported) {
        this.supported = false;
        this.publish();
      }
      return null;
    }
    const maxAgeMs = options?.maxAgeMs ?? COMPOSER_SKILL_CATALOG_TTL_MS;
    const now = options?.now ?? Date.now;
    if (!options?.force && this.fetchedAt !== null && now() - this.fetchedAt < maxAgeMs) {
      return null;
    }
    if (!options?.force && this.inFlight) {
      return this.inFlight;
    }

    const seq = ++this.seq;
    this.loading = true;
    this.error = null;
    this.publish();

    const run = Promise.resolve()
      .then(() =>
        this.client.listComposerSkills({
          ...(options?.threadId ? { threadId: options.threadId } : {}),
          ...(options?.machine ? { machine: options.machine } : {}),
          ...(this.cwd ? { cwd: this.cwd } : {}),
        }),
      )
      .then((answer) => {
        if (this.seq !== seq) return;
        this.loading = false;
        if (answer.ok) {
          this.catalog = answer.value;
          this.fetchedAt = now();
          this.supported = true;
          this.error = null;
        } else if (answer.unsupported) {
          this.supported = false;
          this.error = null;
        } else {
          this.error = answer.error?.message ?? "Failed to load composer skills.";
        }
        this.publish();
      })
      .catch((err: unknown) => {
        if (this.seq !== seq) return;
        this.loading = false;
        this.error = err instanceof Error ? err.message : "Failed to load composer skills.";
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

const SCOPE = "scope:";
/** One catalog per folder. A thread on another machine has its own (that machine's skills); `scope` keys it apart from any cwd. */
const stores = createKeyedStores((client: HostClient, key: string, onUsed) => {
  const cwd = key === "" || key.startsWith(SCOPE) ? null : key;
  return new ComposerSkillCatalogStore(client, cwd, onUsed);
});
const storeKey = (cwd: string | null, scope?: string): string => (scope !== undefined ? SCOPE + scope : (cwd ?? ""));

const NOOP_SUBSCRIBE = () => () => {};
const GET_EMPTY_SNAPSHOT = () => EMPTY_SNAPSHOT;

export function ensureComposerSkillCatalogLoaded(
  client: HostClient | null | undefined,
  cwd: string | null,
  options?: EnsureOptions & { readonly scope?: string },
): Promise<void> | null {
  if (!client) return null;
  return stores.get(client, storeKey(cwd, options?.scope)).ensureLoaded(options);
}

/** A thread (or new thread draft) on another machine reads that machine's skills when this host can (host status
 * `remoteSkills` for started threads, `remoteSkillsMcp` for threadless new-thread drafts): the catalog scope for that
 * thread or machine, or undefined when this machine's own catalog applies. */
export function useOwnerSkillsScope(
  client: HostClient | null | undefined,
  machine: { readonly nodeId: string } | null,
  threadId: string | null,
): string | undefined {
  const on = useSyncExternalStore(
    (onChange) => (client && typeof client.watchHostStatus === "function" ? client.watchHostStatus(() => onChange()) : () => {}),
    () =>
      threadId !== null
        ? typeof client?.remoteSkills === "function" && client.remoteSkills() === true
        : typeof client?.remoteSkillsMcp === "function" && client.remoteSkillsMcp() === true,
    () => false,
  );
  if (machine === null || !on) return undefined;
  return threadId !== null ? `${machine.nodeId}:${threadId}` : `${machine.nodeId}:global`;
}

export function useComposerSkillCatalogFeed(
  client: HostClient | null | undefined,
  cwd: string | null,
  scope?: string,
): ComposerSkillCatalogFeedSnapshot {
  const store = client ? stores.get(client, storeKey(cwd, scope)) : null;
  return useSyncExternalStore(
    store ? store.subscribe : NOOP_SUBSCRIBE,
    store ? store.getSnapshot : GET_EMPTY_SNAPSHOT,
    GET_EMPTY_SNAPSHOT,
  );
}

export function __resetComposerSkillCatalogFeedForTests(): void {
  stores.clear();
}

/** The catalog kept for a folder or scope, if any. */
export function composerSkillCatalogFeedForTest(client: HostClient, cwd: string | null, scope?: string): ComposerSkillCatalogStore | undefined {
  return stores.peek(client, storeKey(cwd, scope));
}
