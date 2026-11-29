import assert from "node:assert/strict";
import { test } from "node:test";
import { catalogServer, openSession } from "./cursor-shutdown-support.ts";

// Review finding: a turn waiting for the Cursor catalog must not start a run after shutdown.
test("shutdown while a turn waits for the catalog declines the turn and sends nothing", async () => {
  const catalog = await catalogServer(true);
  try {
    const { session, startTurn, events, fake } = await openSession(catalog.url, null);
    const pending = startTurn("after-shutdown");
    await catalog.modelsRequested;
    await session.shutdown();
    catalog.release();
    assert.equal((await pending).status, "declined");
    assert.deepEqual(fake.sent.filter((message: string) => message.includes("after-shutdown")), []);
    assert.deepEqual(events, []);
  } finally { await catalog.close(); }
});
