import { describe, expect, it, vi } from "vite-plus/test";

import { createWidgetPresenceGate } from "../connection/background-ergonomics";
import { createGatedWidgetPublisher } from "./gatedWidgetPublisher";

/** Lets in-memory promise chains settle (no timers, no waiting on a child). */
async function settle(): Promise<void> {
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
}

function setup(installedAtFirst: boolean) {
  let installed = installedAtFirst;
  const queryInstalled = vi.fn(async (_name: string) => installed);
  const gate = createWidgetPresenceGate({ queryInstalled, now: () => 0 });
  const write = vi.fn(async (_snapshot: { readonly n: number }) => {});
  const publish = createGatedWidgetPublisher("SubscriptionUsage", write, gate);
  return { gate, write, publish, queryInstalled, place: () => (installed = true) };
}

describe("widget publishing behind the presence gate (P9-3 battery wiring)", () => {
  it("writes to a placed widget", async () => {
    const t = setup(true);
    await t.publish({ n: 1 });
    expect(t.write.mock.calls).toEqual([[{ n: 1 }]]);
    expect(t.queryInstalled).toHaveBeenCalledWith("SubscriptionUsage");
  });

  it("holds the newest snapshot while no widget is placed and writes it once the gate reads again", async () => {
    const t = setup(false);
    await t.publish({ n: 1 });
    await t.publish({ n: 2 });
    expect(t.write).not.toHaveBeenCalled();

    t.place();
    // Coming back to the foreground invalidates the gate; the held snapshot goes out without a new change.
    t.gate.invalidate();
    await vi.waitFor(() => expect(t.write.mock.calls).toEqual([[{ n: 2 }]]));
  });

  it("never writes an older held snapshot over a newer published one", async () => {
    const t = setup(false);
    await t.publish({ n: 1 });
    t.place();
    t.gate.invalidate("SubscriptionUsage");
    await vi.waitFor(() => expect(t.write).toHaveBeenCalledTimes(1));
    await t.publish({ n: 3 });
    t.gate.invalidate();
    await settle();
    expect(t.write.mock.calls).toEqual([[{ n: 1 }], [{ n: 3 }]]);
  });

  it("ignores another widget's invalidation", async () => {
    const t = setup(false);
    await t.publish({ n: 1 });
    t.place();
    t.gate.invalidate("AgentActivity");
    await settle();
    expect(t.write).not.toHaveBeenCalled();
  });
});
