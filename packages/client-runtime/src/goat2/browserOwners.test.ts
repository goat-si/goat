import { describe, expect, it } from "vite-plus/test";
import { Effect, Fiber, Stream } from "effect";
import type { HostFrame } from "./frames.ts";
import { applyBrowserOwnerFrame, emptyBrowserOwners } from "@goat2/client/browser-owners";
import { subscribeBrowserOwners } from "./browserOwners.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";
import { encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";

const owner = (who: string, sequence: number): HostFrame => ({
  type: "browser_tab_owner", subId: "s", threadId: "t", tabId: "tab", generation: 1,
  owner: who, sequence, title: "Example", url: "https://example.test/",
} as HostFrame);
const caught = (ownerEpoch?: string): HostFrame => ({ type: "browser_tab_owners_caught_up", subId: "s", threadId: "t", ...(ownerEpoch ? { ownerEpoch } : {}) } as HostFrame);

describe("browser owner projection", () => {
  it("routes remote owner replay to the selected machine and thread", async () => {
    const host = makeHostDouble();
    const values = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(subscribeBrowserOwners(wire, { threadId: encodeRemoteMachineThreadId("node-1", "t") }).pipe(Stream.take(3))));
      yield* Effect.yieldNow;
      const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
      expect(sub).toMatchObject({ threadId: "t", machine: { nodeId: "node-1" } });
      if (!sub || !("subId" in sub)) throw new Error("missing browser owner subscription");
      host.push({ ...owner("person", 1), subId: sub.subId });
      host.push({ ...caught("epoch"), subId: sub.subId });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(values.at(-1)).toMatchObject({ ready: true, tabs: { tab: { owner: "person" } } });
  });
  it("requires an epoch-bearing replay barrier, ignores stale owners and fences on lag", () => {
    let state = applyBrowserOwnerFrame(emptyBrowserOwners("Mac"), owner("agent", 2));
    expect(state.ready).toBe(false);
    state = applyBrowserOwnerFrame(state, caught());
    expect(state.ready).toBe(false);
    state = applyBrowserOwnerFrame(state, caught("epoch"));
    expect(state.ready).toBe(true);
    state = applyBrowserOwnerFrame(state, owner("person", 3));
    state = applyBrowserOwnerFrame(state, owner("agent", 2));
    expect(state.tabs.tab?.owner).toBe("person");
    state = applyBrowserOwnerFrame(state, { type: "error", subId: "s", code: "owner_stream_lagged", message: "lag" });
    expect(state.ready).toBe(false);
    expect(state.tabs).toEqual({});
    state = applyBrowserOwnerFrame(state, owner("agent", 1));
    expect(state.ready).toBe(false);
    state = applyBrowserOwnerFrame(state, caught("new-epoch"));
    expect(state.ready).toBe(true);
  });

  it("matches a replayed cursor by the exact desktop runtime tab id", () => {
    const runtimeTabId = JSON.stringify(["env", "t", null, "tab"]);
    const cursor = { type: "agent_cursor", subId: "s", threadId: "t", snapshot: { identity: { environmentId: "env", runId: "run", turnId: "turn", targetId: runtimeTabId, generation: 1, sequence: 1 }, phase: "moving", point: { fx: 0.5, fy: 0.5 } } } as HostFrame;
    let state = applyBrowserOwnerFrame(emptyBrowserOwners(), cursor);
    state = applyBrowserOwnerFrame(state, { ...owner("agent", 1), tabId: runtimeTabId } as HostFrame);
    state = applyBrowserOwnerFrame(state, caught("epoch"));
    expect(state.cursors[runtimeTabId]?.identity.targetId).toBe(runtimeTabId);
  });

  it("delivers a local owner's replay through the phone wire", async () => {
    const host = makeHostDouble();
    const values = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(subscribeBrowserOwners(wire, { threadId: "t" }).pipe(Stream.take(3))));
      yield* Effect.yieldNow;
      const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
      if (!sub || !("subId" in sub)) throw new Error("missing browser owner subscription");
      host.push({ ...owner("agent", 1), subId: sub.subId });
      host.push({ ...caught("epoch"), subId: sub.subId });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(values.at(-1)).toMatchObject({ ready: true, epoch: "epoch", tabs: { tab: { owner: "agent", title: "Example" } } });
  });

  it("fences the owner on lag and waits for the replacement replay barrier", async () => {
    const host = makeHostDouble();
    const values = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(subscribeBrowserOwners(wire, { threadId: "t" }).pipe(Stream.take(6))));
      yield* Effect.yieldNow;
      const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
      if (!sub || !("subId" in sub)) throw new Error("missing browser owner subscription");
      host.push({ ...owner("agent", 9), subId: sub.subId });
      host.push({ ...caught("old"), subId: sub.subId });
      host.push({ type: "error", subId: sub.subId, code: "owner_stream_lagged", message: "lag" });
      host.push({ ...owner("agent", 1), subId: sub.subId });
      host.push({ ...caught("new"), subId: sub.subId });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(values.map((value) => value.ready)).toEqual([false, false, true, false, false, true]);
    expect(values[3]?.tabs).toEqual({});
    expect(values[5]?.tabs.tab?.sequence).toBe(1);
  });

  it("does not accept ownership or a replay barrier for another thread", async () => {
    const host = makeHostDouble();
    const values = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      const fiber = yield* Effect.forkChild(Stream.runCollect(subscribeBrowserOwners(wire, { threadId: "t" }).pipe(Stream.take(3))));
      yield* Effect.yieldNow;
      const sub = host.sent.find((frame) => frame.type === "subscribe_thread");
      if (!sub || !("subId" in sub)) throw new Error("missing browser owner subscription");
      host.push({ ...owner("agent", 1), subId: sub.subId, threadId: "other" });
      host.push({ ...caught("wrong"), subId: sub.subId, threadId: "other" });
      host.push({ ...owner("person", 2), subId: sub.subId });
      host.push({ ...caught("right"), subId: sub.subId });
      return Array.from(yield* Fiber.join(fiber));
    })));
    expect(values.at(-1)).toMatchObject({ ready: true, epoch: "right", tabs: { tab: { owner: "person" } } });
  });
});
