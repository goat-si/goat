import { describe, expect, it, vi } from 'vite-plus/test';
import { makePersistThrottle, flushGoat2PendingPersistence, SHELL_BASELINE_PERSIST_EVERY_MS } from './shellLive.ts';
import { THREAD_BASELINE_PERSIST_EVERY_MS } from './threadMethod.ts';

describe('baseline persistence', () => {
  it.each([['shell', SHELL_BASELINE_PERSIST_EVERY_MS], ['thread', THREAD_BASELINE_PERSIST_EVERY_MS]])('%s limits writes over a minute', (_name, interval) => {
    vi.useFakeTimers();
    let writes = 0;
    const throttle = makePersistThrottle(() => writes++, interval);
    for (let i = 0; i < 300; i++) { throttle.request(); vi.advanceTimersByTime(200); }
    expect(writes).toBeLessThanOrEqual(5);
    throttle.close(); vi.useRealTimers();
  });
  it('flushes pending work and remains usable', () => {
    vi.useFakeTimers();
    let writes = 0;
    const throttle = makePersistThrottle(() => writes++, 15000);
    throttle.request(); throttle.request();
    flushGoat2PendingPersistence();
    expect(writes).toBe(2);
    throttle.request(); vi.advanceTimersByTime(15000);
    expect(writes).toBe(3);
    throttle.close(); vi.useRealTimers();
  });
});
