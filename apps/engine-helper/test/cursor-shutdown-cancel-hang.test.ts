import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { catalogServer, openSession } from "./cursor-shutdown-support.ts";

const execFileAsync = promisify(execFile);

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

test("P1-6: CursorSession.shutdown bounds a hanging active run.cancel() and still invokes agent.close()", { timeout: 10_000 }, async () => {
  const supportUrl = new URL("./cursor-shutdown-support.ts", import.meta.url).href;
  const script = `
    import assert from "node:assert/strict";
    import { catalogServer, openSession } from ${JSON.stringify(supportUrl)};
    const catalog = await catalogServer(false);
    try {
      const { session, startTurn, fake } = await openSession(catalog.url, null);
      fake.hooks.cancelHangs = true;
      const started = await startTurn("active-hang");
      assert.equal(started.status, "accepted");
      const t0 = Date.now();
      await session.shutdown();
      const elapsed = Date.now() - t0;
      assert.ok(elapsed < 4_500, "shutdown took too long: " + elapsed + "ms");
      assert.equal(fake.hooks.cancelledRuns.length, 1);
      assert.equal(fake.hooks.closedAgents.length, 1, "agent.close() must run even when cancel hangs");
    } catch (err) {
      console.error(err);
      process.exitCode = 1;
    } finally { await catalog.close(); }
  `;
  await execFileAsync(process.execPath, ["--input-type=module", "-e", script], {
    cwd: fileURLToPath(new URL("..", import.meta.url)),
    timeout: 6_000,
  });
});

test("P1-6: CursorSession.shutdown still invokes agent.close() when active run.cancel() rejects", { timeout: 10_000 }, async () => {
  const supportUrl = new URL("./cursor-shutdown-support.ts", import.meta.url).href;
  const script = `
    import assert from "node:assert/strict";
    import { catalogServer, openSession } from ${JSON.stringify(supportUrl)};
    const catalog = await catalogServer(false);
    try {
      const { session, startTurn, fake } = await openSession(catalog.url, null);
      fake.hooks.cancelRejects = true;
      const started = await startTurn("active-hang");
      assert.equal(started.status, "accepted");
      await assert.rejects(session.shutdown(), /Cursor could not close the agent/);
      assert.equal(fake.hooks.cancelledRuns.length, 1);
      assert.equal(fake.hooks.closedAgents.length, 1, "agent.close() must run even when cancel rejects");
    } catch (err) {
      console.error(err);
      process.exitCode = 1;
    } finally { await catalog.close(); }
  `;
  await execFileAsync(process.execPath, ["--input-type=module", "-e", script], {
    cwd: fileURLToPath(new URL("..", import.meta.url)),
    timeout: 6_000,
  });
});
