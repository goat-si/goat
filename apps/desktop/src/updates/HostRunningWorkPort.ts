import type { RunningWorkPort } from "./DesktopUpdates.ts";

export interface HostWorkStatusSource {
  readonly state: {
    readonly mode: "owned" | "attached" | null;
    readonly phase: string;
    readonly owner?: "app" | "service" | null;
    readonly token?: string | null;
    readonly announce?: { readonly port: number | null } | null;
  };
  workStatus(): Promise<{ readonly busyThreads: number } | null>;
  attachedWorkStatus?(): Promise<{ readonly busyThreads: number } | null>;
}

export interface HostRunningWorkAdapterOptions {
  readonly source: HostWorkStatusSource;
  readonly pollIntervalMs?: number;
  readonly fetch?: typeof globalThis.fetch;
  readonly requestTimeoutMs?: number;
}

const DEFAULT_POLL_INTERVAL_MS = 2_000;
const DEFAULT_REQUEST_TIMEOUT_MS = 1_500;

export class HostRunningWorkAdapter implements RunningWorkPort {
  private readonly source: HostWorkStatusSource;
  private readonly pollIntervalMs: number;
  private readonly fetchImpl: typeof globalThis.fetch;
  private readonly requestTimeoutMs: number;
  private readonly listeners = new Set<() => void>();
  private currentCount = 0;
  private lastReported: number | null = null;
  private pollTimer: ReturnType<typeof setInterval> | null = null;
  private inFlightRefresh: Promise<number> | null = null;
  private disposed = false;

  constructor(options: HostRunningWorkAdapterOptions) {
    this.source = options.source;
    this.pollIntervalMs = Math.max(50, options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS);
    this.fetchImpl = options.fetch ?? globalThis.fetch;
    this.requestTimeoutMs = Math.max(100, options.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS);
  }

  reportedCount(): number | null { return this.lastReported; }

  count(): number {
    return this.currentCount;
  }

  subscribe(listener: () => void): () => void {
    if (this.disposed) return () => undefined;
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      this.armPolling();
      void this.refresh();
    }
    let active = true;
    return () => {
      if (!active) return;
      active = false;
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.stopPolling();
      }
    };
  }

  private isHostReady(): boolean {
    const { mode, phase } = this.source.state;
    return (mode === "owned" || mode === "attached") && phase === "ready";
  }

  private setCount(next: number, reported: number | null = null): void {
    const normalized = Number.isInteger(next) && next >= 0 ? next : 0;
    if (normalized === this.currentCount && this.lastReported === reported) return;
    this.lastReported = reported;
    this.currentCount = normalized;
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  notifyHostStateChange(): void {
    if (this.disposed) return;
    this.armPolling();
    if (!this.isHostReady()) {
      this.setCount(0);
      return;
    }
    if (this.listeners.size > 0) {
      void this.refresh();
    }
  }

  private async queryWorkStatus(): Promise<{ readonly busyThreads: number } | null> {
    const { mode, token, announce } = this.source.state;
    if (mode === "owned") {
      return this.source.workStatus();
    }
    if (mode !== "attached") {
      return null;
    }
    if (typeof this.source.attachedWorkStatus === "function") {
      return this.source.attachedWorkStatus();
    }
    if (typeof token === "string" && token.length > 0 && typeof announce?.port === "number") {
      const port = announce.port;
      const response = await this.fetchImpl(`http://127.0.0.1:${port}/lifecycle`, {
        headers: { authorization: `Bearer ${token}` },
        signal: AbortSignal.timeout(this.requestTimeoutMs),
      });
      if (response.status !== 200) {
        await response.body?.cancel().catch(() => undefined);
        return null;
      }
      const body = (await response.json()) as { busyThreads?: unknown };
      if (
        this.source.state.mode !== "attached" ||
        this.source.state.phase !== "ready" ||
        this.source.state.announce?.port !== port
      ) {
        return null;
      }
      return typeof body.busyThreads === "number" ? { busyThreads: body.busyThreads } : null;
    }
    return this.source.workStatus();
  }

  async refresh(): Promise<number> {
    if (this.disposed) return this.currentCount;
    if (!this.isHostReady()) {
      this.setCount(0);
      return this.currentCount;
    }
    if (this.inFlightRefresh !== null) {
      return this.inFlightRefresh;
    }
    this.inFlightRefresh = (async () => {
      try {
        const status = await this.queryWorkStatus();
        if (this.disposed) return this.currentCount;
        if (!this.isHostReady()) {
          this.setCount(0);
          return this.currentCount;
        }
        if (status !== null && Number.isInteger(status.busyThreads) && status.busyThreads >= 0) {
          this.setCount(status.busyThreads, status.busyThreads);
        } else {
          // Fail closed: an unreadable/timed-out workStatus on a live host must never look idle.
          this.setCount(Math.max(1, this.currentCount));
        }
        return this.currentCount;
      } catch {
        // Fail closed while ready so install() asks the user instead of assuming 0 busy threads.
        if (!this.disposed && this.isHostReady()) {
          this.setCount(Math.max(1, this.currentCount));
        }
        return this.currentCount;
      } finally {
        this.inFlightRefresh = null;
      }
    })();
    return this.inFlightRefresh;
  }

  /**
   * PR-059: the poll timer runs only on demand: while someone waits on the count (a deferred install) and the host is
   * ready to answer. A host that is starting, stopping or gone has no work to count (count() is 0), so nothing polls it;
   * notifyHostStateChange arms the timer again when the host becomes ready.
   */
  private armPolling(): void {
    if (this.listeners.size > 0 && this.isHostReady()) this.startPolling();
    else this.stopPolling();
  }

  private startPolling(): void {
    if (this.pollTimer !== null || this.disposed) return;
    this.pollTimer = setInterval(() => {
      void this.refresh();
    }, this.pollIntervalMs);
    if (typeof this.pollTimer.unref === "function") {
      this.pollTimer.unref();
    }
  }

  private stopPolling(): void {
    if (this.pollTimer !== null) {
      clearInterval(this.pollTimer);
      this.pollTimer = null;
    }
  }

  dispose(): void {
    this.disposed = true;
    this.stopPolling();
    this.listeners.clear();
  }
}

export function createHostRunningWorkAdapter(
  options: HostRunningWorkAdapterOptions,
): HostRunningWorkAdapter {
  return new HostRunningWorkAdapter(options);
}
