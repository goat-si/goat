import { test } from "node:test";
import { strict as assert } from "node:assert";
import { createHostCoreStatus } from "./hostCoreStatus.ts";
import type { DesktopHostCoreState } from "./updateMachine.ts";

test("a stale host is reported with its waiting runs, and polled only while it is stale", () => {
  const listeners = new Set<() => void>();
  let busy: number | null = null;
  let stale: { running: string; shipped: string; replaceQueued: boolean } | null = null;
  const published: Array<DesktopHostCoreState | null> = [];
  const last = () => published.at(-1);
  const status = createHostCoreStatus({
    source: { stale: () => stale },
    runningWork: { count: () => busy ?? 1, reportedCount: () => busy, subscribe: (l) => { listeners.add(l); return () => listeners.delete(l); } },
    publish: (state) => published.push(state),
  });
  assert.deepEqual(published, [null]);
  assert.equal(listeners.size, 0);
  stale = { running: "goat2-v0.2.0-nightly.20261223.1", shipped: "goat2-v0.2.0-nightly.20261224.1", replaceQueued: true };
  status.refresh();
  status.refresh();
  assert.equal(listeners.size, 1);
  assert.deepEqual(published.at(-1), {
    runningVersion: "v0.2.0-nightly.20261223.1", shippedVersion: "v0.2.0-nightly.20261224.1", replaceQueued: true, busyThreads: null,
  });
  busy = 4;
  for (const listener of listeners) listener();
  assert.equal(last()?.busyThreads, 4);
  stale = null;
  status.refresh();
  assert.equal(last(), null);
  assert.equal(listeners.size, 0);
  stale = { running: "goat2-v1.0.0", shipped: "goat2-v1.1.0", replaceQueued: false };
  status.dispose();
  status.refresh();
  assert.equal(listeners.size, 0);
});
