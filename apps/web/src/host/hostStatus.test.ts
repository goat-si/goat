import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { HostStatus } from "./hostStatus.ts";
import { memoryStorage } from "./outbox.ts";

describe("watchHostStatus", () => {
  it("subscribes once for all watchers, replays the latest frame, resubscribes on reconnect and unsubscribes with the last watcher", async () => {
    vi.useFakeTimers();
    const fake = new FakeHost(demoWorld());
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    try {
      await vi.advanceTimersByTimeAsync(0);
      const a: (HostStatus | null)[] = [];
      const stopA = client.watchHostStatus((s) => a.push(s));
      await vi.advanceTimersByTimeAsync(0);
      expect(a[0]).toBeNull();
      const first = a.at(-1);
      expect(first?.pressure.level).toBeDefined();
      expect(typeof first?.disk.availableBytes).toBe("number");
      expect(first?.admission.waitingThreadIds).toBeInstanceOf(Array);
      const b: (HostStatus | null)[] = [];
      const stopB = client.watchHostStatus((s) => b.push(s));
      expect(b).toEqual([first]);
      const subscribes = () => fake.received.filter((f) => f.type === "subscribe_host_status").length;
      expect(subscribes()).toBe(1);
      fake.drop();
      await vi.advanceTimersByTimeAsync(0);
      expect(a.at(-1)).toBeNull();
      fake.reconnect();
      await vi.advanceTimersByTimeAsync(0);
      expect(subscribes()).toBe(2);
      expect(a.at(-1)?.pressure).toBeDefined();
      stopA(); stopB();
      expect(fake.received.filter((f) => f.type === "unsubscribe").length).toBe(1);
    } finally { client.close(); vi.useRealTimers(); }
  });
});
