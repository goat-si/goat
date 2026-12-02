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

test("nightly-to-latest downgrade guard allows stable switch from nightly and blocks unexpected downgrades", async (t) => {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  const work = new Work();
  const updates = new DesktopUpdates({
    currentVersion: "1.2.0-nightly.20261201.5",
    channel: "nightly",
    updater: feed,
    runningWork: work,
    storage,
    askInstall: async () => "now",
    autoDownload: false,
  });
  t.after(() => updates.dispose());
  updates.configure();

  // Same-channel nightly downgrade is strictly blocked.
  feed.check = async () => feed.emit("update-available", { version: "1.2.0-nightly.20261201.1" });
  await updates.check();
  assert.equal(updates.getState().status, "up-to-date");
  assert.equal(updates.getState().availableVersion, null);

  // Switching nightly -> latest allows installing the latest stable release (1.1.0).
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => {
    feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
    return ["/update.zip"];
  };
  await updates.setChannel("latest");
  assert.equal(updates.getState().status, "available");
  assert.equal(updates.getState().availableVersion, "1.1.0");
  assert.equal((await updates.download()).completed, true);
  assert.equal((await updates.install()).completed, true);
  assert.equal(storage.installTarget, "1.1.0");

  // Switching latest -> older nightly is strictly blocked.
  const stableFeed = new FakeUpdateFeed();
  const stableUpdates = new DesktopUpdates({
    currentVersion: "1.2.0",
    channel: "latest",
    updater: stableFeed,
    runningWork: new Work(),
    storage: new FakeUpdateStorage(),
    askInstall: async () => "now",
    autoDownload: false,
  });
  t.after(() => stableUpdates.dispose());
  stableUpdates.configure();
  stableFeed.check = async () => stableFeed.emit("update-available", { version: "1.1.0-nightly.20261201.1" });
  await stableUpdates.setChannel("nightly");
  assert.equal(stableUpdates.getState().status, "up-to-date");
  assert.equal(stableUpdates.getState().availableVersion, null);
});

test("post-download runningWork refresh catches work starting during download before install", async (t) => {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  let liveCount = 0;
  let refreshes = 0;
  const work: RunningWorkPort = {
    count: () => liveCount,
    subscribe: () => () => undefined,
    async refresh() {
      refreshes += 1;
      return liveCount;
    },
  };
  let asked = 0;
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    updater: feed,
    runningWork: work,
    storage,
    askInstall: async () => {
      asked += 1;
      return "later";
    },
    autoDownload: false,
  });
  t.after(() => updates.dispose());
  updates.configure();

  let offered = "1.1.0";
  feed.check = async () => feed.emit("update-available", { version: offered });
  feed.download = async () => {
    if (offered === "1.2.0") {
      // Work starts during re-download without emitting a push event!
      liveCount = 2;
    }
    feed.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  };
  await updates.check();
  await updates.download();
  offered = "1.2.0";

  const res = await updates.install();
  assert.equal(res.completed, false);
  assert.ok(refreshes >= 2, "must refresh runningWork after download");
  assert.equal(asked, 1);
  assert.equal(feed.calls.includes("install"), false);
  assert.equal(storage.installTarget, null, "must not leave install record behind");
});

test("bundleSwapDetection aborts install, cleans install record, and never calls quitAndInstall", async (t) => {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  const work = new Work();
  let swapChecked = false;
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    updater: feed,
    runningWork: work,
    storage,
    askInstall: async () => "now",
    autoDownload: false,
    detectBundleSwap: async () => {
      swapChecked = true;
      return true;
    },
  });
  t.after(() => updates.dispose());
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  await updates.check();
  await updates.download();

  const res = await updates.install();
  assert.equal(swapChecked, true);
  assert.equal(res.completed, false);
  assert.equal(feed.calls.includes("install"), false);
  assert.equal(storage.installTarget, null);
  assert.match(res.state.message ?? "", /bundle or artifact swap/i);
});

test("answering now with running work does not double-prompt unless work count increases during refresh", async (t) => {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  const work = new Work();
  let askCount = 0;
  let nextChoice: InstallChoice = "now";
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    updater: feed,
    runningWork: work,
    storage,
    askInstall: async () => {
      askCount += 1;
      return nextChoice;
    },
    autoDownload: false,
  });
  t.after(() => updates.dispose());
  updates.configure();

  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  await updates.check();
  await updates.download();

  // Case 1: initialWork = 2, user chooses "now", work stays 2 during refresh -> askInstall called ONCE.
  work.set(2);
  const res1 = await updates.install();
  assert.equal(res1.completed, true);
  assert.equal(askCount, 1);
  assert.equal(feed.calls.filter((c) => c === "install").length, 1);

  // Case 2: initialWork = 1, user chooses "now", work increases to 2 during refresh -> re-prompts.
  const feed2 = new FakeUpdateFeed();
  const work2 = new Work();
  let offered = "1.2.0";
  feed2.check = async () => feed2.emit("update-available", { version: offered });
  feed2.download = async () => feed2.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  work2.set(1);
  let calls = 0;
  const updates2 = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    updater: feed2,
    runningWork: work2,
    storage: new FakeUpdateStorage(),
    askInstall: async () => {
      calls += 1;
      return calls === 1 ? "now" : "later";
    },
    autoDownload: false,
  });
  t.after(() => updates2.dispose());
  updates2.configure();
  await updates2.check();
  await updates2.download();
  offered = "1.3.0";
  feed2.download = async () => {
    work2.set(2);
    feed2.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  };
  const res2 = await updates2.install();
  assert.equal(res2.completed, false);
  assert.equal(calls, 2);
  assert.equal(feed2.calls.includes("install"), false);
});

test("setInstallPolicy updates autoInstallOnAppQuit, cancels deferred idle install, and survives channel switches", async (t) => {
  const { feed, work, updates } = setup("when-work-finishes"); t.after(() => updates.dispose());
  await updates.check(); await updates.download();
  work.set(1);
  await updates.install();
  assert.equal(updates.getState().pendingRestartReason, "running-work");

  // Switching to paused cancels pending idle auto-install and marks paused
  const paused = updates.setInstallPolicy("paused");
  assert.equal(paused.installPolicy, "paused");
  assert.equal(paused.pendingRestartReason, "paused");
  assert.equal(feed.autoInstallOnAppQuit, false);
  work.set(0);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(feed.calls.filter(c => c === "install").length, 0);

  // Switching to install-on-quit enables autoInstallOnAppQuit and clears paused reason
  const onQuit = updates.setInstallPolicy("install-on-quit");
  assert.equal(onQuit.installPolicy, "install-on-quit");
  assert.equal(onQuit.pendingRestartReason, null);
  assert.equal(feed.autoInstallOnAppQuit, true);

  // Channel change preserves installPolicy
  feed.check = async () => feed.emit("update-not-available");
  await updates.setChannel("nightly");
  assert.equal(updates.getState().installPolicy, "install-on-quit");
  assert.equal(feed.autoInstallOnAppQuit, true);

  // Switching back to restart-when-idle disables autoInstallOnAppQuit
  const idle = updates.setInstallPolicy("restart-when-idle");
  assert.equal(idle.installPolicy, "restart-when-idle");
  assert.equal(feed.autoInstallOnAppQuit, false);
});

test("restart-when-idle automatically installs once running work finishes or after idle delay", async (t) => {
  const feed = new FakeUpdateFeed();
  const work = new Work();
  work.set(1);
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    installPolicy: "restart-when-idle",
    updater: feed,
    runningWork: work,
    storage: new FakeUpdateStorage(),
    askInstall: async () => "now",
    autoDownload: false,
    idleInstallDelayMs: 5,
  });
  t.after(() => updates.dispose());
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });

  await updates.check();
  await updates.download();
  // Because work is running at download finish, restart-when-idle defers until work drops to 0.
  assert.equal(updates.getState().pendingRestartReason, "running-work");
  assert.equal(feed.calls.filter(c => c === "install").length, 0);

  work.set(0);
  await new Promise(resolve => setTimeout(resolve, 15));
  assert.equal(feed.calls.filter(c => c === "install").length, 1);

  // Also prove idle timer installs when work is already 0 at download completion.
  const idleFeed = new FakeUpdateFeed();
  const idleWork = new Work();
  const idleUpdates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    installPolicy: "restart-when-idle",
    updater: idleFeed,
    runningWork: idleWork,
    storage: new FakeUpdateStorage(),
    askInstall: async () => "now",
    autoDownload: false,
    idleInstallDelayMs: 5,
  });
  t.after(() => idleUpdates.dispose());
  idleUpdates.configure();
  idleFeed.check = async () => idleFeed.emit("update-available", { version: "1.2.0" });
  idleFeed.download = async () => idleFeed.emit("update-downloaded", { version: "1.2.0", downloadedFile: "/update.zip" });
  await idleUpdates.check();
  await idleUpdates.download();
  await new Promise(resolve => setTimeout(resolve, 25));
  assert.equal(idleFeed.calls.filter(c => c === "install").length, 1);
});

test("installOnQuit installs only when policy is install-on-quit and a verified file is downloaded", async (t) => {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  const work = new Work();
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    installPolicy: "paused",
    updater: feed,
    runningWork: work,
    storage,
    askInstall: async () => "now",
    autoDownload: false,
  });
  t.after(() => updates.dispose());
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  await updates.check();
  await updates.download();

  assert.equal(await updates.installOnQuit(), false);
  assert.equal(feed.calls.filter(c => c === "install").length, 0);

  updates.setInstallPolicy("install-on-quit");
  assert.equal(await updates.installOnQuit(), true);
  assert.equal(storage.installTarget, "1.1.0");
  assert.equal(feed.calls.filter(c => c === "install").length, 1);
});
