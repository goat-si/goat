import { expect, it } from "vitest";
import { FakeHost } from "./fakeHost.ts";
import { demoWorld } from "./demoWorld.ts";
import type { ClientFrame, HostFrame } from "./wire.ts";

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
