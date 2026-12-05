import { expect, it } from "vitest";
import { HostCapabilityFeed } from "./computerUsePermissions.ts";
import type { HostFrame } from "./wire.ts";

it("enables missed firing display only when the host advertises it", () => {
  const seen: Array<boolean | null> = [];
  const feed = new HostCapabilityFeed(() => {}, () => "sub");
  feed.onOpen();
  const stop = feed.watch((value) => seen.push(value), "routineMissed");
  feed.onFrame({ type: "host_status", subId: "sub", routineMissed: true } as unknown as HostFrame);
  feed.onFrame({ type: "host_status", subId: "sub" } as HostFrame);
  feed.onClosed();
  expect(seen).toEqual([null, true, false, null]);
  stop();
});
