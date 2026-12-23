import { describe, expect, it, vi } from 'vite-plus/test';
import { makePersistThrottle } from './shellLive.ts';
import { THREAD_BASELINE_PERSIST_EVERY_MS } from './threadMethod.ts';

describe('thread baseline persistence', () => {
  it('limits writes over a minute', () => {
    vi.useFakeTimers();
    let writes = 0;
    const throttle = makePersistThrottle(() => writes++, THREAD_BASELINE_PERSIST_EVERY_MS);
    for (let i = 0; i < 300; i++) { throttle.request(); vi.advanceTimersByTime(200); }
    expect(writes).toBeLessThanOrEqual(5);
    throttle.close(); vi.useRealTimers();
  });
});
