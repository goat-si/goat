// Per-tab incognito: each incognito tab's own id selects its own in-memory partition, so two incognito tabs share no
// cookie or storage, and releasing one tab's partition wipes it without touching the other.
import assert from "node:assert/strict";
import { it } from "node:test";
import {
  createBrowserSessionManager,
  isBrowserPartition,
  resolvePartitionScope,
  type BrowserSessionLike,
} from "./BrowserSession.ts";
import { partitionMatchesProfile } from "./automation/AutomationLeapfrogActions.ts";
import { previewWebviewConfig } from "./ipc.ts";
import { GOAT2_BROWSER_PARTITION } from "./previewContracts.ts";

const THREAD = "goat2-local:thread-1";

interface CountingSession extends BrowserSessionLike {
  readonly partition: string;
  wiped: number;
}
const makeSession = (partition: string): CountingSession => {
  const fake: CountingSession = {
    partition,
    storagePath: null,
    wiped: 0,
    async clearStorageData() { fake.wiped += 1; },
    async clearCache() {},
    async closeAllConnections() {},
  };
  return fake;
};

it("gives every incognito tab its own in-memory partition and leaves the other profiles alone", () => {
  const shared = resolvePartitionScope("goat2-local", "incognito", true);
  const a = resolvePartitionScope("goat2-local", "incognito", true, "tab-a");
  const b = resolvePartitionScope("goat2-local", "incognito", true, "tab-b");
  assert.notEqual(a.partition, b.partition);
  assert.notEqual(a.partition, shared.partition);
  assert.deepEqual(resolvePartitionScope("goat2-local", "incognito", true, "tab-a"), a, "the same tab resolves the same partition");
  for (const scope of [a, b]) {
    assert.equal(scope.persistent, false);
    assert.equal(scope.incognito, true);
    assert.equal(isBrowserPartition(scope.partition), true);
    assert.equal(scope.partition.startsWith("persist:"), false);
  }
  assert.equal(resolvePartitionScope("goat2-local", undefined, undefined, "tab-a").partition, GOAT2_BROWSER_PARTITION);
  assert.equal(
    resolvePartitionScope("goat2-local", "work", undefined, "tab-a").partition,
    resolvePartitionScope("goat2-local", "work").partition,
    "a named profile ignores the tab nonce",
  );
  assert.equal(previewWebviewConfig({ environmentId: "goat2-local", profileId: "incognito", tabNonce: "tab-a" }).partition, a.partition);
});

it("accepts an agent incognito tab only in that tab's own partition", () => {
  const own = resolvePartitionScope("goat2-local", "incognito", true, "tab-a").partition;
  const other = resolvePartitionScope("goat2-local", "incognito", true, "tab-b").partition;
  assert.equal(partitionMatchesProfile(own, THREAD, { incognito: true }, "tab-a"), true);
  assert.equal(partitionMatchesProfile(other, THREAD, { incognito: true }, "tab-a"), false, "another incognito tab's partition is refused");
  assert.equal(partitionMatchesProfile(GOAT2_BROWSER_PARTITION, THREAD, { incognito: true }, "tab-a"), false);
});

it("keeps two incognito tabs in separate sessions and wipes one without touching the other", async () => {
  const created: CountingSession[] = [];
  const manager = createBrowserSessionManager({
    fromPartition: (partition) => { const s = makeSession(partition); created.push(s); return s; },
    showMessageBox: async () => ({ response: 1 }),
    showErrorBox: () => undefined,
  });
  const a = await manager.getSession({ environmentId: "goat2-local", profileId: "incognito", tabNonce: "tab-a" });
  const b = await manager.getSession({ environmentId: "goat2-local", profileId: "incognito", tabNonce: "tab-b" });
  assert.notEqual(a, b);
  assert.equal(created.length, 2);
  const partitionA = manager.resolvePartition({ environmentId: "goat2-local", profileId: "incognito", tabNonce: "tab-a" }).partition;
  assert.equal(await manager.releaseEphemeralSession(partitionA), true);
  assert.equal(a.wiped, 1, "the closed tab's storage is cleared");
  assert.equal(b.wiped, 0, "the other incognito tab keeps its storage");
  assert.equal(manager.getSessionByPartition(partitionA), undefined);
  assert.equal(manager.listPartitions().includes(b.partition), true);
});
