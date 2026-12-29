export const INTERACTIVE_LOGIN_COOKIE_FLUSH_DELAY_MS = 5_000;

export interface CookieFlushSchedulerOptions {
  readonly delayMs?: number;
  readonly flushPartition: (partition: string) => Promise<void>;
  readonly onError?: (partition: string, error: unknown) => void;
  readonly setTimeoutFn?: (fn: () => void, ms: number) => ReturnType<typeof setTimeout>;
  readonly clearTimeoutFn?: (timer: ReturnType<typeof setTimeout>) => void;
}

export interface CookieFlushScheduler {
  schedule(partition: string): void;
  flushPendingNow(): Promise<void>;
  dispose(): void;
  readonly pendingCount: () => number;
}

// Debounce per partition so Chromium persists new login cookies promptly after navigation.
export function createCookieFlushScheduler(options: CookieFlushSchedulerOptions): CookieFlushScheduler {
  const delayMs = options.delayMs ?? INTERACTIVE_LOGIN_COOKIE_FLUSH_DELAY_MS;
  const setTimer = options.setTimeoutFn ?? ((fn, ms) => setTimeout(fn, ms));
  const clearTimer = options.clearTimeoutFn ?? ((t) => clearTimeout(t));
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  let disposed = false;

  const runFlush = async (partition: string): Promise<void> => {
    try {
      await options.flushPartition(partition);
    } catch (error) {
      options.onError?.(partition, error);
    }
  };

  return {
    schedule(partition: string): void {
      if (disposed || partition.length === 0) return;
      const existing = timers.get(partition);
      if (existing !== undefined) clearTimer(existing);
      const timer = setTimer(() => {
        timers.delete(partition);
        void runFlush(partition);
      }, delayMs);
      timers.set(partition, timer);
    },
    async flushPendingNow(): Promise<void> {
      const partitions = [...timers.keys()];
      for (const timer of timers.values()) clearTimer(timer);
      timers.clear();
      await Promise.allSettled(partitions.map((partition) => runFlush(partition)));
    },
    dispose(): void {
      disposed = true;
      for (const timer of timers.values()) clearTimer(timer);
      timers.clear();
    },
    pendingCount: () => timers.size,
  };
}
