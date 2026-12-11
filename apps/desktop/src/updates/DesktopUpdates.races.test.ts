import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import type { PendingUpdate } from "./UpdateStoragePort.ts";

class Work implements RunningWorkPort {
  count() { return 0; }
  subscribe() { return () => {}; }
}
const flush = () => new Promise<void>((resolve) => setImmediate(resolve));

function make(storage = new FakeUpdateStorage()) {
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: new Work(), storage,
    askInstall: async () => "now", autoDownload: false, sleep: async () => {},
  });
  updates.configure();
  feed.check = async () => { feed.emit("update-available", { version: "1.1.0" }); };
  feed.download = async () => { feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
  return { feed, updates, storage };
}

test("a channel switch reserves the updater before its first await, so a download cannot start meanwhile", async (t) => {
  const storage = new FakeUpdateStorage();
  let release!: () => void;
  let held: Promise<void> | null = null;
  const write = storage.writePendingUpdate.bind(storage);
  storage.writePendingUpdate = async (record: PendingUpdate | null) => { if (held) await held; return write(record); };
  const { feed, updates } = make(storage);
  t.after(() => updates.dispose());
  await updates.check();
  assert.equal(updates.getState().status, "available");
  held = new Promise<void>((resolve) => { release = resolve; });
  const switching = updates.setChannel("nightly");
  await flush();
  const downloading = updates.download();
  await flush();
  assert.notEqual(updates.getState().status, "downloading", "a download of the old channel's offer started during the channel switch");
  held = null; release();
  assert.equal((await downloading).accepted, false);
  feed.check = async () => { feed.emit("update-available", { version: "1.1.0-nightly.20261212.1" }); };
  const state = await switching;
  assert.equal(state.channel, "nightly");
  assert.equal(state.status, "available");
  assert.equal(state.availableVersion, "1.1.0-nightly.20261212.1");
  assert.equal(feed.calls.filter((call) => call === "download").length, 0);
});

for (const outcome of ["offer", "failure"] as const) {
  test(`an app replaced on disk during a check keeps its restart warning when the check ends with ${outcome === "offer" ? "an offer" : "an error"}`, async (t) => {
    const { feed, updates } = make();
    t.after(() => updates.dispose());
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    feed.check = async () => {
      await pending;
      if (outcome === "failure") throw new Error("feed offline");
      feed.emit("update-available", { version: "1.1.0" });
    };
    const checking = updates.check();
    await flush();
    updates.markBundleUnlinked();
    assert.equal(updates.getState().status, "unlinked_bundle_restart_required");
    finish();
    await checking;
    assert.equal(updates.getState().status, "unlinked_bundle_restart_required");
    assert.equal((await updates.forceQuitAndRelaunch()).accepted, true);
  });
}

test("a startup restore that failed once is retried by the next check", async (t) => {
  const storage = new FakeUpdateStorage();
  let reads = 0;
  storage.readPendingUpdate = async () => { reads += 1; if (reads === 1) throw new Error("EIO"); return null; };
  const { feed, updates } = make(storage);
  t.after(() => updates.dispose());
  await flush();
  assert.equal(updates.getState().status, "error_retryable");
  const result = await updates.check();
  assert.equal(reads, 2, "the failed restore was not retried");
  assert.equal(result.checked, true);
  assert.equal(feed.calls.filter((call) => call === "check").length, 1);
  assert.equal(updates.getState().status, "available");
});

test("an app replaced on disk while a no-update answer clears the pending record keeps its restart warning", async (t) => {
  const storage = new FakeUpdateStorage();
  storage.pending = { version: "1.1.0", channel: "latest", downloadedAt: "2026-12-12T00:00:00.000Z" };
  let release!: () => void;
  let held: Promise<void> | null = null;
  let entered!: () => void;
  const writing = new Promise<void>((resolve) => { entered = resolve; });
  const write = storage.writePendingUpdate.bind(storage);
  storage.writePendingUpdate = async (record: PendingUpdate | null) => { if (held) { entered(); await held; } return write(record); };
  const { feed, updates } = make(storage);
  t.after(() => updates.dispose());
  await flush();
  feed.check = async () => { feed.emit("update-not-available"); };
  held = new Promise<void>((resolve) => { release = resolve; });
  const checking = updates.check();
  await writing;
  updates.markBundleUnlinked();
  held = null; release();
  await checking;
  assert.equal(updates.getState().status, "unlinked_bundle_restart_required");
  assert.equal((await updates.forceQuitAndRelaunch()).accepted, true);
});

test("an app replaced on disk while a failed restore is retried keeps its restart warning", async (t) => {
  const storage = new FakeUpdateStorage();
  let reads = 0;
  let rejectSecond!: (error: Error) => void;
  let secondStarted!: () => void;
  const started = new Promise<void>((resolve) => { secondStarted = resolve; });
  storage.readPendingUpdate = async () => {
    reads += 1;
    if (reads === 1) throw new Error("EIO");
    secondStarted();
    return new Promise<null>((_, reject) => { rejectSecond = reject; });
  };
  const { updates } = make(storage);
  t.after(() => updates.dispose());
  await flush();
  const checking = updates.check();
  await started;
  updates.markBundleUnlinked();
  rejectSecond(new Error("EIO again"));
  await checking;
  assert.equal(updates.getState().status, "unlinked_bundle_restart_required");
  assert.equal((await updates.forceQuitAndRelaunch()).accepted, true);
});
