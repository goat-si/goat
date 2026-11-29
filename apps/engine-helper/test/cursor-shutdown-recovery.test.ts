import assert from "node:assert/strict";
import { test } from "node:test";
import { catalogServer, openSession } from "./cursor-shutdown-support.ts";

// Review finding: recovery of an abandoned run on a resumed session must not send again after shutdown.
test("shutdown while recovery lists abandoned runs declines the turn and never resends", async () => {
  const catalog = await catalogServer(false);
  try {
    const { session, startTurn, events, fake } = await openSession(catalog.url, "cursor-old");
    let release!: () => void;
    fake.hooks.listRunsGate = new Promise<void>((resolve) => { release = resolve; });
    const listing = new Promise<void>((resolve) => { fake.hooks.listRunsReached = resolve; });
    const pending = startTurn("recover");
    await listing;
    await session.shutdown();
    release();
    assert.equal((await pending).status, "declined");
    assert.equal(fake.sent.filter((message: string) => message === "recover").length, 1);
    assert.deepEqual(events, []);
  } finally { await catalog.close(); }
});
