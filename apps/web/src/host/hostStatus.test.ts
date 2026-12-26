import { describe, expect, it, vi } from "vitest";
import { HostClient } from "./client.ts";
import { demoWorld } from "./demoWorld.ts";
import { FakeHost } from "./fakeHost.ts";
import type { HostStatus } from "./hostStatus.ts";
import { memoryStorage } from "./outbox.ts";
import type { ConnectionState, Transport } from "./transport.ts";
import type { ClientFrame } from "./wire.ts";
import { createHostSecretsStore } from "../settings/secrets/hostAdapter.ts";

describe("watchHostStatus", () => {
  it("subscribes once, replays the latest frame, and resubscribes on reconnect", async () => {
    vi.useFakeTimers();
    const fake = new FakeHost(demoWorld());
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    try {
      await vi.advanceTimersByTimeAsync(0);
      const a: (HostStatus | null)[] = [];
      const stopA = client.watchHostStatus((s) => a.push(s));
      await vi.advanceTimersByTimeAsync(0);
      expect(a[0]?.pressure.level).toBeDefined();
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
      expect(fake.received.filter((f) => f.type === "unsubscribe").length).toBe(0);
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

  it("shares one subscribe_host_status subscription across hostStatusFeed, workspaceFilesThreadScope, hostCapability, and phonesFeed", () => {
    const sent: import("./wire.ts").ClientFrame[] = [];
    const hooks: {
      onFrame: ((frame: import("./wire.ts").HostFrame) => void) | null;
      onState: ((state: import("./transport.ts").ConnectionState) => void) | null;
    } = { onFrame: null, onState: null };
    const transport: import("./transport.ts").Transport = {
      state: "closed",
      send(frame) { sent.push(frame); },
      onFrame(cb) { hooks.onFrame = cb; return () => { hooks.onFrame = null; }; },
      onState(cb) { hooks.onState = cb; return () => { hooks.onState = null; }; },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    try {
      const forgeValues: Array<boolean | null> = [];
      const phonesFeeds: Array<import("./phones.ts").PhonesFeed> = [];
      const stopForge = client.watchForgeCapability((v) => forgeValues.push(v));
      const stopPhones = client.watchPhones((feed) => phonesFeeds.push(feed));
      hooks.onState?.("open");
      const subs = sent.filter((f) => f.type === "subscribe_host_status");
      expect(subs).toHaveLength(1);
      const subId = subs[0]?.type === "subscribe_host_status" ? subs[0].subId : "";
      expect(forgeValues.at(-1)).toBeNull();
      expect(phonesFeeds.at(-1)?.known).toBe(false);

      hooks.onFrame?.({
        type: "host_status",
        subId,
        forge: true,
        workspaceFilesThreadScope: true,
        phones: { max: 4 },
      } as import("./wire.ts").HostFrame);
      expect(forgeValues.at(-1)).toBe(true);
      expect(phonesFeeds.at(-1)?.known).toBe(true);
      expect(phonesFeeds.at(-1)?.capacity).toEqual({ max: 4 });
      expect(sent.filter((f) => f.type === "subscribe_phones")).toHaveLength(1);

      // Late capability watcher receives the cached value immediately without opening another subscription.
      const lateValues: Array<boolean | null> = [];
      const stopLate = client.watchForgeCapability((v) => lateValues.push(v));
      expect(lateValues).toEqual([true]);
      expect(sent.filter((f) => f.type === "subscribe_host_status")).toHaveLength(1);

      // Disconnect resets capability watchers to null; reconnect opens one fresh subscription.
      hooks.onState?.("closed");
      expect(forgeValues.at(-1)).toBeNull();
      expect(lateValues.at(-1)).toBeNull();
      hooks.onState?.("open");
      expect(sent.filter((f) => f.type === "subscribe_host_status")).toHaveLength(2);

      stopLate();
      stopPhones();
      stopForge();
    } finally {
      client.close();
    }
  });

  it("treats unscoped bad_frame rejecting subscribe_host_status as unsupported and fails held remote @thread outbox entries", () => {
    const sent: ClientFrame[] = [];
    const hooks: {
      onFrame?: (f: import("./wire.ts").HostFrame) => void;
      onState?: (s: ConnectionState) => void;
    } = {};
    let transportState: ConnectionState = "closed";
    const transport: Transport = {
      get state() {
        return transportState;
      },
      send(frame) {
        sent.push(frame);
      },
      onFrame(cb) {
        hooks.onFrame = cb;
        return () => {};
      },
      onState(cb) {
        hooks.onState = cb;
        return () => {};
      },
      close() {},
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    const capabilityValues: Array<boolean | null> = [];
    const stopCapability = client.watchRemoteThreadContextCapability((v) => capabilityValues.push(v));
    try {
      client.sendMessage(
        { threadId: "thr-main" },
        "[Thread: Air Recall](thread:dev-air:thr-air) check",
        "followup",
        undefined,
        [
          {
            kind: "thread",
            mentionId: "thread_1",
            threadId: "thr-air",
            title: "Air Recall",
            machine: { nodeId: "dev-air", name: "macbookair" },
          },
        ],
      );
      expect(client.getSnapshot().outbox[0]?.status).toBe("queued");

      // Reconnect: cards_caught_up arrives before the legacy host replies bad_frame to subscribe_host_status.
      transportState = "open";
      hooks.onState?.("open");
      const cardsSub = sent.find((f) => f.type === "subscribe_cards");
      if (!cardsSub || cardsSub.type !== "subscribe_cards") throw new Error("missing subscribe_cards");
      hooks.onFrame?.({
        type: "cards_caught_up",
        subId: cardsSub.subId,
        cursor: { epoch: "e1", cardSeq: 0 },
      } as import("./wire.ts").HostFrame);
      expect(sent.filter((f) => f.type === "send_input")).toHaveLength(0);
      expect(client.getSnapshot().outbox[0]?.status).toBe("queued");

      // Legacy host before subscribe_host_status returns unscoped bad_frame without subId.
      hooks.onFrame?.({
        type: "error",
        code: "bad_frame",
        message: "not a valid subscribe_host_status frame",
      } as import("./wire.ts").HostFrame);

      expect(client.getRemoteThreadContextSupported()).toBe(false);
      expect(capabilityValues.at(-1)).toBe(false);
      // Late capability watchers after the refusal also observe false immediately.
      const lateCapabilityValues: Array<boolean | null> = [];
      const stopLateCapability = client.watchRemoteThreadContextCapability((v) =>
        lateCapabilityValues.push(v),
      );
      expect(lateCapabilityValues).toEqual([false]);
      stopLateCapability();

      expect(sent.filter((f) => f.type === "send_input")).toHaveLength(0);
      expect(client.getSnapshot().outbox[0]?.status).toBe("failed");
      expect(client.getSnapshot().outbox[0]?.error).toContain("macbookair");
    } finally {
      stopCapability();
      client.close();
    }
  });

  it("sends a quote in the order it was written, and as text after the host refuses the field in an error frame", () => {
    const sent: ClientFrame[] = [];
    const hooks: { onFrame?: (f: import("./wire.ts").HostFrame) => void; onState?: (s: ConnectionState) => void } = {};
    let transportState: ConnectionState = "closed";
    const transport: Transport = {
      get state() { return transportState; },
      send(frame) { sent.push(frame); },
      onFrame(cb) { hooks.onFrame = cb; return () => {}; },
      onState(cb) { hooks.onState = cb; return () => {}; },
      close() {},
    };
    const frame = (body: object) => hooks.onFrame?.(body as import("./wire.ts").HostFrame);
    const inputs = () => sent.flatMap((f) => (f.type === "send_input" ? [f] : []));
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
    try {
      const quote = { excerpt: "one", messageId: "a-1" };
      client.sendMessage({ threadId: "t" }, "why?", "followup", undefined, undefined, undefined, quote);
      client.sendMessage({ threadId: "t" }, "second", "followup");
      client.sendMessage({ threadId: "other" }, "elsewhere", "followup");
      transportState = "open";
      hooks.onState?.("open");
      const cards = sent.find((f) => f.type === "subscribe_cards");
      frame({ type: "cards_caught_up", subId: cards?.type === "subscribe_cards" ? cards.subId : "", cursor: { epoch: "e1", cardSeq: 0 } });
      // The quote waits for the host's status, and what was written after it in the same thread waits too.
      expect(inputs().map((f) => f.text)).toEqual(["elsewhere"]);
      const status = sent.find((f) => f.type === "subscribe_host_status");
      frame({ type: "host_status", subId: status?.type === "subscribe_host_status" ? status.subId : "", quotedReply: true });
      expect(inputs().map((f) => f.text)).toEqual(["elsewhere", "why?", "second"]);
      expect(inputs()[1]).toMatchObject({ quotedMessage: quote });

      frame({ type: "error", reqId: inputs()[1]?.reqId, code: "bad_frame", message: "unknown field quotedMessage" });
      expect(inputs()[3]).toMatchObject({ text: "> one\n\nwhy?", clientRequestId: inputs()[1]?.clientRequestId });
      expect(inputs()[3]).not.toHaveProperty("quotedMessage");
      frame({ type: "error", reqId: inputs()[3]?.reqId, code: "bad_frame", message: "refused again" });
      expect(inputs()).toHaveLength(4);
    } finally {
      client.close();
    }
  });
});
