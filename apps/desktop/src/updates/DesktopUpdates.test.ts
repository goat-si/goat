// Adapted from apps/desktop/src/updates/DesktopUpdates.test.ts, DesktopUpdates.automatic.test.ts, DesktopUpdates.channel.test.ts, DesktopUpdates.downloadFailure.test.ts, DesktopUpdates.refresh.test.ts and DesktopUpdates.releaseNotes.test.ts @ 916b5ccc1b2; running-work choices are GOAT 2-specific.
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort, type InstallChoice } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";

class Work implements RunningWorkPort {
  value = 0; listeners = new Set<() => void>();
  count() { return this.value; }
  subscribe(listener: () => void) { this.listeners.add(listener); return () => this.listeners.delete(listener); }
  set(value: number) { this.value = value; for (const listener of this.listeners) listener(); }
}
function setup(choice: InstallChoice = "now", autoDownload = false) {
  const feed = new FakeUpdateFeed(); const work = new Work();
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: work, storage: new FakeUpdateStorage(), askInstall: async () => choice, autoDownload, sleep: async () => {} });
  updates.configure();
  feed.check = async () => { feed.emit("update-available", { version: "1.1.0", releaseNotes: "- first\n- second" }); };
  feed.download = async () => { feed.emit("download-progress", { percent: 45 }); feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
  return { feed, work, updates };
}

test("Dev never touches updater even when configured, checked, downloaded, installed or disposed", async () => {
  const feed = new FakeUpdateFeed(); const work = new Work();
  const updates = new DesktopUpdates({currentVersion: "1.0.0-dev.1", channel: "dev", updater: feed, runningWork: work, storage: new FakeUpdateStorage(), askInstall: async () => "now"});
  updates.configure(); assert.equal((await updates.check()).checked, false); assert.equal((await updates.download()).accepted, false); assert.equal((await updates.install()).accepted, false); updates.dispose();
  assert.equal(updates.getState().status, "disabled"); assert.deepEqual(feed.calls, []);
});

test("check, notes, progress, download and immediate install", async () => {
  const { feed, updates } = setup(); const states: string[] = [];
  updates.subscribe(s => states.push(`${s.status}:${s.downloadPercent}`));
  assert.equal((await updates.check()).state.status, "available");
  assert.deepEqual(updates.getState().releaseNotes[0]?.items, ["second", "first"]);
  assert.equal((await updates.download()).completed, true);
  assert.ok(states.includes("downloading:45")); assert.equal(updates.getState().downloadedVersion, "1.1.0");
  assert.equal((await updates.install()).completed, true); assert.ok(feed.calls.includes("install")); updates.dispose();
});

test("automatic retry retries transient failures and confirms matching download", async () => {
  const { feed, updates } = setup("now", true); let tries = 0;
  feed.download = async () => { if (++tries < 3) throw Object.assign(new Error("connection reset"), { code: "ECONNRESET" }); feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
  await updates.check(); assert.equal(tries, 3); assert.equal(updates.getState().status, "downloaded"); updates.dispose();
});

test("download rejects missing or mismatched downloaded event", async () => {
  const { feed, updates } = setup(); await updates.check();
  feed.download = async () => { feed.emit("update-downloaded", { version: "1.2.0", downloadedFile: "/update.zip" }); };
  const result = await updates.download(); assert.equal(result.completed, false); assert.equal(result.state.errorContext, "download"); assert.equal(result.state.downloadedVersion, null); updates.dispose();
});

test("busy work defers install until count is zero, only once", async () => {
  const { feed, work, updates } = setup("when-work-finishes"); await updates.check(); await updates.download(); work.set(2);
  assert.equal((await updates.install()).completed, false); assert.equal(updates.getState().pendingRestartReason, "running-work");
  work.set(1); assert.equal(feed.calls.filter(x => x === "install").length, 0);
  work.set(0); await new Promise(resolve => setImmediate(resolve)); work.set(0);
  assert.equal(feed.calls.filter(x => x === "install").length, 1); updates.dispose();
});

test("later does not install after work finishes", async () => {
  const { feed, work, updates } = setup("later"); await updates.check(); await updates.download(); work.set(1);
  await updates.install(); work.set(0); await new Promise(resolve => setImmediate(resolve));
  assert.equal(feed.calls.filter(x => x === "install").length, 0); updates.dispose();
});

test("channel change permits downgrade only during check and rejects wrong-channel offers", async () => {
  const { feed, updates } = setup(); let downgrade = false;
  feed.check = async () => { downgrade = feed.allowDowngrade; feed.emit("update-available", { version: "1.1.0-nightly.20260828.1213" }); };
  await updates.setChannel("nightly"); assert.equal(downgrade, true); assert.equal(feed.allowDowngrade, false); assert.equal(feed.allowPrerelease, true); assert.equal(updates.getState().status, "available");
  feed.check = async () => { feed.emit("update-available", { version: "1.2.0" }); };
  await updates.check(); assert.equal(updates.getState().status, "error"); updates.dispose();
});

test("check failure retains an existing downloaded version", async () => {
  const { feed, updates } = setup(); await updates.check(); await updates.download(); feed.check = async () => { throw new Error("offline"); };
  await updates.check(); assert.equal(updates.getState().status, "downloaded"); assert.equal(updates.getState().downloadedVersion, "1.1.0"); updates.dispose();
});

test("restart restores pending update through a fresh check and download", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  storage.pending = { version: "1.1.0", channel: "latest", downloadedAt: "2026-12-01T00:00:00Z" };
  storage.notApplied = "1.1.0";
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check();
  assert.equal(updates.getState().status, "downloaded"); assert.equal(updates.getState().notAppliedVersion, "1.1.0"); assert.equal(updates.getState().recoveryStatus, null); updates.dispose();
});

test("startup clears a stale pending version instead of allowing a downgrade", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  storage.pending = { version: "0.9.0", channel: "latest", downloadedAt: "2026-12-01" };
  feed.check = async () => feed.emit("update-not-available");
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now" });
  updates.configure(); await updates.check(); assert.equal(storage.pending, null); assert.equal(updates.getState().status, "up-to-date"); updates.dispose();
});

test("pre-install refresh downloads a newer version and records that version", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work(); let offered = "1.1.0";
  feed.check = async () => feed.emit("update-available", { version: offered });
  feed.download = async () => feed.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check(); await updates.download(); offered = "1.2.0";
  assert.equal((await updates.install()).completed, true); assert.equal(storage.installTarget, "1.2.0"); assert.equal(storage.pending?.version, "1.2.0"); assert.equal(feed.calls.filter(c => c === "download").length, 2); updates.dispose();
});

test("missing downloaded file is downloaded again before install", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  let downloads = 0;
  feed.download = async () => { if (++downloads === 2) storage.files.add("/cache/update.zip"); feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/cache/update.zip" }); };
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check(); await updates.download(); await updates.install();
  assert.equal(feed.calls.filter(c => c === "download").length, 2); assert.equal(storage.installTarget, "1.1.0"); updates.dispose();
});

test("failed pending persistence does not publish a downloaded state or install", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  storage.writePendingUpdate = async () => { throw new Error("disk full"); };
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check(); const result = await updates.download();
  assert.equal(result.completed, false); assert.equal(result.state.downloadedVersion, null); assert.equal(result.state.errorContext, "download"); assert.equal((await updates.install()).accepted, false); updates.dispose();
});

test("unavailable feed clears a pending recovery record", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  storage.pending = { version: "1.1.0", channel: "latest", downloadedAt: "2026-12-01" };
  feed.check = async () => feed.emit("update-not-available");
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now" });
  updates.configure(); await updates.check(); assert.equal(storage.pending, null); assert.equal(updates.getState().recoveryStatus, null); updates.dispose();
});

test("install failure clears the install record and retains downloaded state", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  feed.install = async () => { throw new Error("installer failed"); };
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check(); await updates.download(); const result = await updates.install();
  assert.equal(result.completed, false); assert.equal(result.state.errorContext, "install"); assert.equal(storage.installTarget, null); assert.equal(result.state.downloadedVersion, "1.1.0"); updates.dispose();
});

test("failed ordinary refresh keeps and installs the retained download", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check(); await updates.download(); feed.check = async () => { throw new Error("offline"); };
  assert.equal((await updates.install()).completed, true); assert.equal(storage.installTarget, "1.1.0"); updates.dispose();
});

test("review: old offer cannot be downloaded or installed", async (t) => {
  const { feed, updates } = setup(); t.after(() => updates.dispose());
  feed.check = async () => feed.emit("update-available", { version: "0.9.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "0.9.0", downloadedFile: "/update.zip" });
  await updates.check(); await updates.download(); await updates.install();
  assert.equal(feed.calls.includes("download"), false); assert.equal(feed.calls.includes("install"), false);
});

test("review: work starting during refresh asks before installing", async (t) => {
  const { feed, work, updates } = setup("later"); t.after(() => updates.dispose());
  await updates.check(); await updates.download();
  feed.check = async () => { work.set(1); feed.emit("update-available", { version: "1.1.0" }); };
  await updates.install(); assert.equal(feed.calls.includes("install"), false);
});

test("review: a completion without downloaded file is rejected", async (t) => {
  const { feed, updates } = setup(); t.after(() => updates.dispose()); await updates.check();
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0" });
  const result = await updates.download(); assert.equal(result.completed, false); assert.equal(result.state.errorContext, "download");
});

test("review: deferred installation follows the replacement downloaded version", async (t) => {
  const { feed, work, updates } = setup("when-work-finishes"); t.after(() => updates.dispose());
  await updates.check(); await updates.download(); work.set(1); await updates.install();
  feed.check = async () => feed.emit("update-available", { version: "1.2.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.2.0", downloadedFile: "/update.zip" });
  await updates.check(); await updates.download(); work.set(0); await new Promise(resolve => setImmediate(resolve));
  assert.equal(feed.calls.filter(c => c === "install").length, 1);
});

test("review: stale completion file is not accepted for a different download result", async (t) => {
  const { feed, updates } = setup(); t.after(() => updates.dispose()); await updates.check();
  feed.download = async () => { feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/old.zip" }); return ["/new.zip"]; };
  const result = await updates.download(); assert.equal(result.completed, false);
});
