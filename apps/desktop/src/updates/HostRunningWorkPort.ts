import type { RunningWorkPort } from "./DesktopUpdates.ts";

export interface HostWorkStatusSource {
  readonly state: { readonly mode: "owned" | "attached" | null; readonly phase: string };
  workStatus(): Promise<{ readonly busyThreads: number } | null>;
}

export interface HostRunningWorkAdapterOptions {
  readonly source: HostWorkStatusSource;
  readonly pollIntervalMs?: number;
}

const DEFAULT_POLL_INTERVAL_MS = 2_000;

export class HostRunningWorkAdapter implements RunningWorkPort {
  private readonly source: HostWorkStatusSource;
  private readonly pollIntervalMs: number;
  private readonly listeners = new Set<() => void>();
  private currentCount = 0;
  private pollTimer: ReturnType<typeof setInterval> | null = null;
  private inFlightRefresh: Promise<number> | null = null;
  private disposed = false;

  constructor(options: HostRunningWorkAdapterOptions) {
    this.source = options.source;
    this.pollIntervalMs = Math.max(50, options.pollIntervalMs ?? DEFAULT_POLL_INTERVAL_MS);
  }

  count(): number {
    return this.currentCount;
  }

  subscribe(listener: () => void): () => void {
    if (this.disposed) return () => undefined;
    this.listeners.add(listener);
    if (this.listeners.size === 1) {
      this.startPolling();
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

  private isOwnedReady(): boolean {
    const { mode, phase } = this.source.state;
    return mode === "owned" && phase === "ready";
  }

  private setCount(next: number): void {
    const normalized = Number.isInteger(next) && next >= 0 ? next : 0;
    if (normalized === this.currentCount) return;
    this.currentCount = normalized;
    for (const listener of [...this.listeners]) {
      listener();
    }
  }

  notifyHostStateChange(): void {
    if (this.disposed) return;
    if (!this.isOwnedReady()) {
      this.setCount(0);
      return;
    }
    if (this.listeners.size > 0) {
      void this.refresh();
    }
  }

  async refresh(): Promise<number> {
    if (this.disposed) return this.currentCount;
    if (!this.isOwnedReady()) {
      this.setCount(0);
      return this.currentCount;
    }
    if (this.inFlightRefresh !== null) {
      return this.inFlightRefresh;
    }
    this.inFlightRefresh = (async () => {
      try {
        const status = await this.source.workStatus();
        if (this.disposed) return this.currentCount;
        if (!this.isOwnedReady()) {
          this.setCount(0);
          return this.currentCount;
        }
        if (status !== null && Number.isInteger(status.busyThreads) && status.busyThreads >= 0) {
          this.setCount(status.busyThreads);
        } else {
          // Fail closed: an unreadable/timed-out workStatus on a live owned host must never look idle.
          this.setCount(Math.max(1, this.currentCount));
        }
        return this.currentCount;
      } catch {
        // Fail closed while owned+ready so install() asks the user instead of assuming 0 busy threads.
        if (!this.disposed && this.isOwnedReady()) {
          this.setCount(Math.max(1, this.currentCount));
        }
        return this.currentCount;
      } finally {
        this.inFlightRefresh = null;
      }
    })();
    return this.inFlightRefresh;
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
