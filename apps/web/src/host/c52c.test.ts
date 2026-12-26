import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { apply, emptyState } from "./store.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

it("handles local machine commands and refuses unknown machines", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  const local = { nodeId: "demo-local", name: "This device" };
  host.send({ type: "open_machine", reqId: "o", clientRequestId: "open-local", machine: local } as unknown as ClientFrame);
  host.send({ type: "set_machine_interest", reqId: "i", clientRequestId: "interest-local", machine: local, level: "visible" } as unknown as ClientFrame);
  host.send({ type: "open_machine", reqId: "r", clientRequestId: "open-remote", machine: { nodeId: "remote", name: "Remote" } } as unknown as ClientFrame);
  host.send({ type: "start_thread", reqId: "s", clientRequestId: "start-remote", kind: "user", machine: { nodeId: "remote", name: "Remote" } } as unknown as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  const results = frames.filter((frame) => frame.type === "command_result");
  expect(results.find((frame) => frame.reqId === "o")?.ok).toBe(true);
  expect(results.find((frame) => frame.reqId === "i")?.ok).toBe(true);
  expect(results.find((frame) => frame.reqId === "r")?.error?.reason).toBe("not_available");
  expect(results.find((frame) => frame.reqId === "s")?.error?.reason).toBe("not_available");
  host.close();
});

it("replays machine refusals and detects changed arguments", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  for (const type of ["open_machine", "set_machine_interest", "start_thread"]) {
    const command = { type, reqId: `${type}-first`, clientRequestId: type, machine: { nodeId: "remote", name: "Remote" }, ...(type === "set_machine_interest" ? { level: "visible" } : {}), ...(type === "start_thread" ? { kind: "user" } : {}) };
    host.send(command as ClientFrame);
    host.send({ ...command, reqId: `${type}-same` } as ClientFrame);
    host.send({ ...command, reqId: `${type}-different`, machine: { nodeId: "remote", name: "sentinel-secret" } } as ClientFrame);
  }
  await new Promise((resolve) => setTimeout(resolve, 5));
  const results = frames.filter((frame) => frame.type === "command_result");
  for (const type of ["open_machine", "set_machine_interest", "start_thread"]) {
    const first = results.find((frame) => frame.reqId === `${type}-first`);
    const same = results.find((frame) => frame.reqId === `${type}-same`);
    const different = results.find((frame) => frame.reqId === `${type}-different`);
    expect(first?.error?.reason).toBe("not_available");
    expect(same?.error).toEqual(first?.error);
    expect(same?.value).toBeUndefined();
    expect(different?.error?.reason).toBe("idempotency_conflict");
    expect(JSON.stringify(different)).not.toContain("sentinel-secret");
  }
  host.close();
});

it("serves a one-machine fleet snapshot", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  host.send({ type: "subscribe_fleet", subId: "fleet" } as unknown as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  const fleet = frames.find((frame) => (frame as { type: string }).type === "fleet") as unknown as
    { subId: string; snapshot: { machines: { status: { machine: { nodeId: string; name: string }; state: string } }[] } } | undefined;
  expect(fleet?.subId).toBe("fleet");
  expect(fleet?.snapshot.machines).toHaveLength(1);
  expect(fleet?.snapshot.machines[0]?.status).toMatchObject({ state: "online", machine: { nodeId: expect.any(String), name: expect.any(String) } });
  expect(fleet?.snapshot.machines[0]).not.toHaveProperty("work");
  host.send({ type: "unsubscribe", subId: "fleet" });
  expect((host as unknown as { fleetSubs: Set<string> }).fleetSubs.has("fleet")).toBe(false);
  host.close();
});

it("serves projects and applies thread actions", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const received: HostFrame[] = [];
  host.onFrame((frame) => received.push(frame));
  const send = (frame: object) => host.send(frame as ClientFrame);
  await new Promise((resolve) => setTimeout(resolve, 5));
  send({ type: "subscribe_projects", subId: "p" });
  await new Promise((resolve) => setTimeout(resolve, 5));
  expect(received).toContainEqual({ type: "projects", subId: "p", projects: [] });
  send({ type: "unsubscribe", subId: "p" });
  expect((host as unknown as { projectSubs: Set<string> }).projectSubs.has("p")).toBe(false);
  const command = async (type: string, extra: object = {}) => {
    send({ type, reqId: type, clientRequestId: type, threadId: "t-main", ...extra });
    await new Promise((resolve) => setTimeout(resolve, 5));
  };
  const card = () => host.world.threads["t-main"]!.card;
  await command("snooze_thread", { snoozedUntil: "2026-01-02T00:00:00Z" });
  expect(card().snoozedUntil).toBe("2026-01-02T00:00:00Z");
  await command("unsnooze_thread");
  expect(card().snoozedUntil).toBeUndefined();
  await command("settle_thread");
  expect(card().settledAt).toBe("2026-01-01T00:00:00Z");
  expect(card().settledOverride).toBe("settled");
  await command("unsettle_thread");
  expect(card().settledAt).toBeUndefined();
  expect(card().settledOverride).toBe("active");
  expect(card().unsettledAt).toBe("2026-01-01T00:00:00Z");
  await command("set_auto_settle", { enabled: false });
  expect(card().autoSettleDisabledAt).toBe("2026-01-01T00:00:00Z");
  expect(host.world.threads["t-main"]!.lines.some((line) => line.type === "thread.changed" && line.autoSettleDisabledAt)).toBe(true);
  host.close();
});

it("serves and unsubscribes live host status", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  host.onFrame((frame) => frames.push(frame));
  await new Promise((resolve) => setTimeout(resolve, 5));
  host.send({ type: "subscribe_host_status", subId: "s" });
  await new Promise((resolve) => setTimeout(resolve, 5));
  expect(frames).toContainEqual({ type: "host_status", subId: "s", pressure: { level: "ok", since: "2026-01-01T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null }, disk: { level: "ok", since: "2026-01-01T00:00:00Z", availableBytes: 0, totalBytes: 0 }, admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null }, botChatTabs: true, executionMachineDefaults: true, keybindings: true, appearanceSync: true, appearanceReview: true, multiFolderThreads: true, remoteThreadContext: true, threadFind: true, themeStudio: true, boardWs: true, boardWsV2: true, boardResolve: true, remoteBoard: true, conversationBranching: true, quotedReply: true });
  const status = frames.find((frame) => frame.type === "host_status");
  expect(status).toBeDefined();
  if (!status) throw new Error("missing host status");
  const state = emptyState();
  expect(apply(state, status)).toEqual({ state, outgoing: [] });
  host.send({ type: "unsubscribe", subId: "s" });
  expect((host as unknown as { hostStatusSubs: Set<string> }).hostStatusSubs.has("s")).toBe(false);
  host.close();
});

it("gates FakeHost botChannels behind enableBotChannelsScene()", async () => {
  const host = new FakeHost(demoWorld(), { now: () => "2026-01-01T00:00:00Z" });
  const frames: HostFrame[] = [];
  const waiters: Array<() => void> = [];
  host.onFrame((frame) => {
    frames.push(frame);
    while (waiters.length > 0) waiters.shift()?.();
  });
  const waitForFrame = async (predicate: (frame: HostFrame) => boolean): Promise<HostFrame> => {
    for (;;) {
      const found = frames.find(predicate);
      if (found) return found;
      await new Promise<void>((resolve) => { waiters.push(resolve); });
    }
  };
  await new Promise<void>((resolve) => {
    if (host.state === "open") { resolve(); return; }
    const stop = host.onState((s) => { if (s === "open") { stop(); resolve(); } });
  });
  host.send({ type: "subscribe_host_status", subId: "s" });
  host.send({ type: "bot_channel", reqId: "r-off", clientRequestId: "ch-off", request: { op: "list_connections" } });
  const offResult = await waitForFrame((f) => f.type === "command_result" && f.reqId === "r-off");
  expect(offResult).toMatchObject({ type: "command_result", reqId: "r-off", ok: false, error: { reason: "not_available", code: "unavailable" } });

  host.enableBotChannelsScene();
  const onStatus = await waitForFrame((f) => f.type === "host_status" && f.subId === "s" && f.botChannels === true);
  expect(onStatus).toMatchObject({ type: "host_status", subId: "s", botChannels: true });
  host.send({ type: "bot_channel", reqId: "r-on", clientRequestId: "ch-on", request: { op: "list_connections" } });
  const onResult = await waitForFrame((f) => f.type === "command_result" && f.reqId === "r-on");
  expect(onResult).toMatchObject({ type: "command_result", reqId: "r-on", ok: true, value: { botChannel: { kind: "connections" } } });
  host.close();
});
