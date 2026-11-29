import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import { apply, emptyState } from "./store.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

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
  await command("unsettle_thread");
  expect(card().settledAt).toBeUndefined();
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
  expect(frames).toContainEqual({ type: "host_status", subId: "s", pressure: { level: "ok", since: "2026-01-01T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null }, disk: { level: "ok", since: "2026-01-01T00:00:00Z", availableBytes: 0, totalBytes: 0 }, admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null } });
  const status = frames.find((frame) => frame.type === "host_status");
  expect(status).toBeDefined();
  if (!status) throw new Error("missing host status");
  const state = emptyState();
  expect(apply(state, status)).toEqual({ state, outgoing: [] });
  host.send({ type: "unsubscribe", subId: "s" });
  expect((host as unknown as { hostStatusSubs: Set<string> }).hostStatusSubs.has("s")).toBe(false);
  host.close();
});
