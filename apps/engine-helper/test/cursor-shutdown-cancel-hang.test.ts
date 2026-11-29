import assert from "node:assert/strict";
import { test } from "node:test";
import { catalogServer, openSession } from "./cursor-shutdown-support.ts";

// Review finding: cancelling a run that started during shutdown must be bounded, or the turn never settles.
test("a hanging cancel of a run started during shutdown still settles the turn as unknown", { timeout: 20_000 }, async () => {
  const catalog = await catalogServer(false);
  try {
    const { session, startTurn, fake } = await openSession(catalog.url, null);
    let release!: () => void;
    fake.hooks.sendGate = new Promise<void>((resolve) => { release = resolve; });
    fake.hooks.cancelHangs = true;
    const sending = new Promise<void>((resolve) => { fake.hooks.sendReached = resolve; });
    const pending = startTurn("send-held");
    await sending;
    // The session has no active run yet, so shutdown itself does not cancel anything.
    await session.shutdown();
    release();
    const result = await pending;
    assert.equal(result.status, "unknown");
    assert.equal(fake.hooks.cancelledRuns.length, 1);
  } finally { await catalog.close(); }
});
