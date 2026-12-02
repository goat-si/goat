import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { HostStatus } from "./hostStatus.ts";
import { memoryStorage } from "./outbox.ts";
import { createHostSecretsStore } from "../settings/secrets/hostAdapter.ts";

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

  it("advertises secrets capability in host_status when enabled and unbricks createHostSecretsStore", async () => {
    const fake = new FakeHost(demoWorld());
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    try {
      await new Promise((r) => setTimeout(r, 10));
      const store = createHostSecretsStore(client);

      // Without secrets capability, host_status omits secrets and adapter degrades cleanly without sending list_secrets.
      const before = await store.listSecrets();
      expect(before).toEqual({ ok: false, kind: "unavailable" });
      expect(fake.received.filter((f) => f.type === "list_secrets")).toHaveLength(0);

      // Enabling secrets scene advertises secrets: true in host_status and enables metadata CRUD.
      const statuses: Array<HostStatus | null> = [];
      const stop = client.watchHostStatus((s) => statuses.push(s));
      fake.enableSecretsScene();
      await new Promise((r) => setTimeout(r, 10));
      expect((statuses.at(-1) as Record<string, unknown> | null)?.secrets).toBe(true);

      const created = await store.createSecret({
        name: "OPENAI_API_KEY",
        scope: "provider",
        domain: "api.openai.com",
        value: "sk-canary-never-echo",
      });
      expect(created.ok).toBe(true);
      if (!created.ok || !created.entry) throw new Error("expected created entry");
      expect(created.entry.name).toBe("OPENAI_API_KEY");
      expect(JSON.stringify(fake.received)).not.toContain("sk-canary-never-echo");

      const listed = await store.listSecrets();
      expect(listed.ok).toBe(true);
      if (listed.ok) {
        expect(listed.secrets.map((s) => s.name)).toEqual(["OPENAI_API_KEY"]);
      }

      const rotated = await store.rotateSecret({ id: created.entry.id, value: "sk-canary-rotated" });
      expect(rotated.ok).toBe(true);
      expect(JSON.stringify(fake.received)).not.toContain("sk-canary-rotated");

      const revoked = await store.revokeSecret(created.entry.id);
      expect(revoked.ok).toBe(true);
      const afterRevoke = await store.listSecrets();
      expect(afterRevoke).toEqual({ ok: true, secrets: [] });

      stop();
    } finally {
      client.close();
    }
  });
});
