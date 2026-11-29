import assert from "node:assert/strict";
import { test } from "node:test";
import { catalogServer, openSession } from "./cursor-shutdown-support.ts";

// Review finding: a send already on its way when shutdown comes must not leave an unowned run.
test("a send in flight at shutdown has its run cancelled and the turn is unknown", async () => {
  const catalog = await catalogServer(false);
  try {
    const { session, startTurn, events, fake } = await openSession(catalog.url, null);
    let release!: () => void;
    fake.hooks.sendGate = new Promise<void>((resolve) => { release = resolve; });
    const sending = new Promise<void>((resolve) => { fake.hooks.sendReached = resolve; });
    const pending = startTurn("send-held");
    await sending;
    await session.shutdown();
    release();
    const result = await pending;
    assert.equal(result.status, "unknown");
    assert.equal(fake.hooks.cancelledRuns.length, 1);
    assert.deepEqual(events.filter((event: any) => event.type === "turn_finished" || event.type === "item_completed"), []);
  } finally { await catalog.close(); }
});
