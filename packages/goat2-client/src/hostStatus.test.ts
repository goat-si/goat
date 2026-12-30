// HostStatusFeed: one subscribe_host_status subscription owned by its watchers, replay, reconnect, refusal.
import { describe, expect, it } from "vitest";
import type { ClientFrame, HostFrame } from "@goat2/contracts-rs";
import { readyPoolOwner, HostStatusFeed, type HostStatus, type HostStatusEvent } from "./hostStatus.ts";

function setup() {
  const sent: ClientFrame[] = [];
  let n = 0;
  const feed = new HostStatusFeed((frame) => sent.push(frame), () => `hs-${++n}`);
  const seen: Array<[HostStatus | null, HostStatusEvent]> = [];
  const watcher = (status: HostStatus | null, event: HostStatusEvent) => void seen.push([status, event]);
  return { feed, sent, seen, watcher };
}
const status = (subId: string, fields: Record<string, unknown> = {}) =>
  ({ type: "host_status", subId, ...fields }) as unknown as HostStatus;
const error = (fields: Record<string, unknown>) => ({ type: "error", code: "bad_frame", message: "", ...fields }) as unknown as HostFrame;

describe("HostStatusFeed", () => {
  it("resets on close and subscribes again with a fresh id on reconnect", () => {
    const { feed, sent, seen, watcher } = setup();
    feed.watch(watcher);
    feed.onOpen();
    feed.onFrame(status("hs-1"));
    feed.onClosed();
    expect(seen.at(-1)).toEqual([null, "reset"]);
    expect(feed.onFrame(status("hs-1"))).toBe(false);
    feed.onOpen();
    expect(sent.at(-1)).toEqual({ type: "subscribe_host_status", subId: "hs-2" });
  });

  it("treats an older host's unscoped bad_frame naming subscribe_host_status as a refusal", () => {
    const { feed, seen, watcher } = setup();
    feed.watch(watcher);
    feed.onOpen();
    expect(feed.onFrame(error({ message: "unknown variant `subscribe_host_statusx`" }))).toBe(false);
    expect(feed.onFrame(error({ code: "internal", message: "subscribe_host_status failed" }))).toBe(false);
    expect(feed.onFrame(error({ reqId: "r1", message: "subscribe_host_status" }))).toBe(false);
    expect(feed.onFrame(error({ code: "unknown_frame", message: "unknown variant `subscribe_host_status`" }))).toBe(true);
    expect(seen.at(-1)).toEqual([null, "error"]);
  });
});

it("distinguishes legacy, invalid and ready owners, including a local Hub without poolMain", () => {
  const poolOwner = {
    v: 1, nodeId: "hub", clusterId: "c", generation: "18446744073709551615", rosterRevision: "1",
    phase: "ready", roster: { "origin/goat": "goat-2" },
  };
  expect(readyPoolOwner(status("s"))).toBeNull();
  expect(readyPoolOwner(status("s", { poolOwner }))).toEqual(poolOwner);
  for (const invalid of [
    null, { ...poolOwner, generation: "18446744073709551616" }, { ...poolOwner, generation: "0" },
    { ...poolOwner, phase: "preparing" }, { ...poolOwner, v: 2 },
    { ...poolOwner, roster: { "a/x": "bot", "b/y": "bot" } },
    { ...poolOwner, roster: { "missing-origin": "bot" } },
  ]) expect(readyPoolOwner(status("s", { poolOwner: invalid }))).toBe("waiting");
});
