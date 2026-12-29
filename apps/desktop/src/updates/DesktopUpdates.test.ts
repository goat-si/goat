// Adapted from apps/desktop/src/updates/DesktopUpdates.test.ts, DesktopUpdates.automatic.test.ts, DesktopUpdates.channel.test.ts, DesktopUpdates.downloadFailure.test.ts, DesktopUpdates.refresh.test.ts and DesktopUpdates.releaseNotes.test.ts @ 916b5ccc1b2; running-work choices are GOAT 2-specific.
import { test, type TestContext } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type DesktopUpdatesOptions, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { checkForUpdatesFromMenu, type MenuUpdateCheckDeps } from "./menuUpdateCheck.ts";
import { DESKTOP_TEXT_EN, setDesktopUiStrings } from "../i18n/desktopText.ts";

class Work implements RunningWorkPort {
  value = 0; listeners = new Set<() => void>();
  count() { return this.value; }
  subscribe(listener: () => void) { this.listeners.add(listener); return () => this.listeners.delete(listener); }
  set(value: number) { this.value = value; for (const listener of this.listeners) listener(); }
}
function setup(options: Partial<Omit<DesktopUpdatesOptions, "updater" | "storage">> = {}) {
  const feed = new FakeUpdateFeed();
  const work = new Work();
  const storage = new FakeUpdateStorage();
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work,
    askInstall: async () => "now", autoDownload: false, ...options,
  });
  updates.configure();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  return { feed, work, storage, updates };
}

async function downloaded(t: TestContext, options: Parameters<typeof setup>[0] = {}) {
  const fixture = setup(options);
  t.after(() => fixture.updates.dispose());
  await fixture.updates.check();
  assert.equal((await fixture.updates.download()).completed, true);
  return fixture;
}

for (const offer of [false, true]) {
  test(`manual check joins a pending poll with ${offer ? "an offer" : "no update"}`, async (t) => {
    const { feed, updates } = setup(); t.after(() => updates.dispose());
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    feed.check = async () => { await pending; if (offer) feed.emit("update-available", { version: "1.1.0" }); else feed.emit("update-not-available"); };
    const poll = updates.check("poll");
    await new Promise<void>((resolve) => setImmediate(resolve));
    const manual = updates.check();
    finish();
    const results = await Promise.all([poll, manual]);
    for (const result of results) {
      assert.equal(result.checked, true);
      assert.equal(result.state.status, offer ? "available" : "up-to-date");
    }
    assert.equal(feed.calls.filter((call) => call === "check").length, 1);
  });
}

test("a joined manual check answers when the feed did, not after the automatic download it starts", async (t) => {
  const { feed, updates } = setup({ autoDownload: true, sleep: async () => {} }); t.after(() => updates.dispose());
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => { finish = resolve; });
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  let downloadStarted = false;
  feed.check = async () => { await pending; feed.emit("update-available", { version: "1.1.0" }); };
  feed.download = async () => { downloadStarted = true; await held; feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
  const poll = updates.check("poll");
  await new Promise<void>((resolve) => setImmediate(resolve));
  const manual = updates.check();
  finish();
  // The download is held open: a join that waited for it would lose this race.
  // discipline-allow: test-fixed-sleep failure bound only: a join waiting on the held download never resolves; success never waits on it.
  const joined = await Promise.race([manual, new Promise<null>((resolve) => setTimeout(() => resolve(null), 1_000))]);
  assert.ok(joined, "the joined check waited for the automatic download");
  assert.equal(joined.checked, true);
  assert.equal(joined.state.availableVersion, "1.1.0");
  release();
  await poll;
  assert.equal(downloadStarted, true, "the poll that started the check went on to download");
  assert.equal(feed.calls.filter((call) => call === "check").length, 1);
});

test("menu check during a poll reports the completed result", async (t) => {
  const { feed, updates } = setup(); t.after(() => updates.dispose());
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => { finish = resolve; });
  feed.check = async () => { await pending; feed.emit("update-not-available"); };
  const poll = updates.check("poll");
  await new Promise<void>((resolve) => setImmediate(resolve));
  const titles: string[] = [];
  const menu = checkForUpdatesFromMenu({ displayName: "GOAT", updates, showMessageBox: async (options) => { titles.push(options.title ?? ""); return { response: 0 }; } });
  await new Promise<void>((resolve) => setImmediate(resolve));
  finish();
  await Promise.all([poll, menu]);
  assert.deepEqual(titles, ["You're up to date!"]);
});

test("Later in the menu never starts a download or restarts a downloaded app", async (t) => {
  const { feed, updates } = setup();
  t.after(() => updates.dispose());
  const later = () => checkForUpdatesFromMenu({
    displayName: "GOAT",
    updates,
    showMessageBox: async () => ({ response: 1 }),
  });
  await later();
  assert.equal(updates.getState().status, "available");
  assert.equal(feed.calls.includes("download"), false);
  await updates.download();
  await later();
  assert.equal(updates.getState().status, "downloaded");
  assert.ok(!feed.calls.includes("install"));
});

test("a translocated app blocks menu downloads across locale changes and unsubscribes on dispose", async (t) => {
  const { feed, updates } = setup({ installationNotice: DESKTOP_TEXT_EN.updateInstallTranslocated });
  t.after(() => {
    updates.dispose();
    setDesktopUiStrings({ locale: "en", strings: {} });
  });
  const boxes: Parameters<MenuUpdateCheckDeps["showMessageBox"]>[0][] = [];
  const check = () => checkForUpdatesFromMenu({
    displayName: "GOAT",
    updates: {
      check: () => updates.check(),
      download: () => assert.fail("a blocked offer cannot download"),
      install: () => assert.fail("a blocked offer cannot install"),
    },
    showMessageBox: async (options) => { boxes.push(options); return { response: 0 }; },
  });
  await check();
  assert.equal(boxes.length, 1);
  assert.equal(boxes[0]?.title, "Update available");
  assert.match(boxes[0]?.detail ?? "", /Move GOAT to Applications/i);
  assert.deepEqual(boxes[0]?.buttons, ["OK"]);

  feed.check = async () => feed.emit("update-not-available");
  await check();
  assert.match(boxes[1]?.detail ?? "", /Move GOAT to Applications/i);

  const notice = "GOAT가 다운로드한 위치에서 실행 중이라 자체 업데이트를 할 수 없어요.";
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateInstallTranslocated: notice, ok: "확인" } }), true);
  assert.equal(updates.getState().installationNotice, notice);
  await check();
  assert.deepEqual(boxes[2]?.buttons, ["확인"]);
  assert.deepEqual(feed.calls.filter((call) => call === "check"), ["check", "check", "check"]);

  const seen: string[] = [];
  updates.subscribe((state) => { if (state.installationNotice) seen.push(state.installationNotice); });
  setDesktopUiStrings({ locale: "en", strings: {} });
  updates.dispose();
  setDesktopUiStrings({ locale: "ko", strings: { updateInstallTranslocated: notice } });
  assert.deepEqual(seen, [DESKTOP_TEXT_EN.updateInstallTranslocated]);
});

test("retained update failures follow locale changes without rewriting external errors", async (t) => {
  const { UpdateDiagnostic } = await import("./UpdateDiagnostic.ts");
  t.after(() => { setDesktopUiStrings({ locale: "en", strings: {} }); });
  const swapped = await downloaded(t, { detectBundleSwap: async () => true });
  await swapped.updates.install();
  const { feed, updates } = setup();
  t.after(() => updates.dispose());
  feed.check = async () => { throw new UpdateDiagnostic("updateDiagnostic08", { v1: "linux", v2: "arm64" }); };
  await updates.check();
  setDesktopUiStrings({ locale: "ko", strings: {
    updateArtifactSwap: "업데이트 파일이 바뀌어 중단했어요.",
    updateDiagnostic08: "{v1}-{v2}용 파일이 없어요.",
    updateCheckReason: "업데이트 실패: {reason}",
  } });
  assert.equal(swapped.updates.getState().message, "업데이트 파일이 바뀌어 중단했어요.");
  assert.equal(updates.getState().message, "업데이트 실패: Error: linux-arm64용 파일이 없어요.");
  feed.check = async () => { throw new Error("external diagnostic"); };
  await updates.check();
  setDesktopUiStrings({ locale: "ja", strings: { updateCheckReason: "更新失敗: {reason}" } });
  assert.equal(updates.getState().message, "更新失敗: Error: external diagnostic");
});

test("joined checks receive a retryable timeout", async (t) => {
  const feed = new FakeUpdateFeed();
  feed.check = () => new Promise(() => {});
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: new Work(), storage: new FakeUpdateStorage(), askInstall: async () => "now", checkTimeoutMs: 10 });
  updates.configure(); t.after(() => updates.dispose());
  const results = await Promise.all([updates.check("poll"), updates.check()]);
  for (const result of results) {
    assert.equal(result.checked, true);
    assert.equal(result.state.canRetry, true);
    assert.notEqual(result.state.status, "checking");
  }
  assert.equal(feed.calls.filter((call) => call === "check").length, 1);
});

test("Dev never touches updater even when configured, checked, downloaded, installed or disposed", async () => {
  const feed = new FakeUpdateFeed(); const work = new Work();
  const updates = new DesktopUpdates({currentVersion: "1.0.0-dev.1", channel: "dev", updater: feed, runningWork: work, storage: new FakeUpdateStorage(), askInstall: async () => "now"});
  updates.configure(); assert.equal((await updates.check()).checked, false); assert.equal((await updates.download()).accepted, false); assert.equal((await updates.install()).accepted, false); updates.dispose();
  assert.equal(updates.getState().status, "disabled"); assert.deepEqual(feed.calls, []);
});

test("automatic retry retries transient failures and confirms matching download", async () => {
  const { feed, updates } = setup({ autoDownload: true, sleep: async () => {} }); let tries = 0;
  feed.download = async () => { if (++tries < 3) throw Object.assign(new Error("connection reset"), { code: "ECONNRESET" }); feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
  await updates.check(); assert.equal(tries, 3); assert.equal(updates.getState().status, "downloaded"); updates.dispose();
});

// GOAT 1 parity: automatic downloads are refused while installs are paused (v1 DesktopUpdates.ts:552-557 @ 916b5ccc1b2)
// and resume when the policy is turned back on (v1 :1366-1371). The Update dialog's automatic switch maps on/off to
// restart-when-idle/paused, so "off" means the app neither downloads nor installs on its own.
test("automatic download waits while installs are paused and starts when they are turned back on", async () => {
  const { feed, updates } = setup({ autoDownload: true, installPolicy: "paused", idleInstallDelayMs: 60_000 });
  await updates.check();
  assert.equal(updates.getState().status, "available");
  assert.equal(feed.calls.includes("download"), false);
  const downloaded = new Promise<void>((resolve) => { updates.subscribe((state) => { if (state.status === "downloaded") resolve(); }); });
  updates.setInstallPolicy("restart-when-idle");
  await downloaded;
  assert.equal(updates.getState().downloadedVersion, "1.1.0");
  assert.equal(feed.calls.filter((call) => call === "download").length, 1);
  updates.dispose();
});

test("pausing again right after resuming keeps the automatic download from starting", async () => {
  const { feed, updates } = setup({ autoDownload: true, installPolicy: "paused" });
  await updates.check();
  updates.setInstallPolicy("restart-when-idle");
  updates.setInstallPolicy("paused");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(updates.getState().status, "available");
  assert.equal(feed.calls.includes("download"), false);
  updates.dispose();
});

test("download rejects missing or mismatched downloaded event", async () => {
  const { feed, updates } = setup(); await updates.check();
  feed.download = async () => { feed.emit("update-downloaded", { version: "1.2.0", downloadedFile: "/update.zip" }); };
  const result = await updates.download(); assert.equal(result.completed, false); assert.equal(result.state.errorContext, "download"); assert.equal(result.state.downloadedVersion, null); updates.dispose();
});

test("busy work defers install until count is zero, only once", async () => {
  const { feed, work, updates } = setup({ askInstall: async () => "when-work-finishes" }); await updates.check(); await updates.download(); work.set(2);
  assert.equal((await updates.install()).completed, false); assert.equal(updates.getState().pendingRestartReason, "running-work");
  work.set(1); assert.equal(feed.calls.filter(x => x === "install").length, 0);
  work.set(0); await new Promise(resolve => setImmediate(resolve)); work.set(0);
  assert.equal(feed.calls.filter(x => x === "install").length, 1); updates.dispose();
});

test("later does not install after work finishes", async () => {
  const { feed, work, updates } = setup({ askInstall: async () => "later" }); await updates.check(); await updates.download(); work.set(1);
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
  const { feed, storage, updates } = setup();
  let offered = "1.1.0";
  feed.check = async () => feed.emit("update-available", { version: offered });
  feed.download = async () => feed.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  await updates.check(); await updates.download(); offered = "1.2.0";
  assert.equal((await updates.install()).completed, true); assert.equal(storage.installTarget, "1.2.0"); assert.equal(storage.pending?.version, "1.2.0"); assert.equal(feed.calls.filter(c => c === "download").length, 2); updates.dispose();
});

test("missing downloaded file is downloaded again before install", async () => {
  const { feed, storage, updates } = setup();
  let downloads = 0;
  feed.download = async () => { if (++downloads === 2) storage.files.add("/cache/update.zip"); feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/cache/update.zip" }); };
  await updates.check(); await updates.download(); await updates.install();
  assert.equal(feed.calls.filter(c => c === "download").length, 2); assert.equal(storage.installTarget, "1.1.0"); updates.dispose();
});

test("failed pending persistence does not publish a downloaded state or install", async () => {
  const { storage, updates } = setup();
  storage.writePendingUpdate = async () => { throw new Error("disk full"); };
  await updates.check(); const result = await updates.download();
  assert.equal(result.completed, false); assert.equal(result.state.downloadedVersion, null); assert.equal(result.state.errorContext, "download"); assert.equal((await updates.install()).accepted, false); updates.dispose();
});

test("unavailable feed clears a pending recovery record", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  storage.pending = { version: "1.1.0", channel: "latest", downloadedAt: "2026-12-01" };
  feed.check = async () => feed.emit("update-not-available");
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now" });
  updates.configure(); await updates.check(); assert.equal(storage.pending, null); assert.equal(updates.getState().recoveryStatus, null); updates.dispose();
});

test("install failure clears the install record and retains the download and redacted cause", async (t) => {
  const { feed, storage, updates } = await downloaded(t);
  feed.install = async () => { throw new Error("installer failed"); };
  const result = await updates.install();
  assert.equal(result.completed, false);
  assert.equal(result.state.errorContext, "install");
  assert.equal(storage.installTarget, null);
  assert.equal(result.state.downloadedVersion, "1.1.0");
  assert.match(result.state.message ?? "", /installer failed/);
});

test("failed ordinary refresh keeps and installs the retained download", async (t) => {
  const { feed, storage, updates } = await downloaded(t);
  feed.check = async () => { throw new Error("offline"); };
  assert.equal((await updates.install()).completed, true);
  assert.equal(storage.installTarget, "1.1.0");
});

test("review: old offer cannot be downloaded or installed", async (t) => {
  const { feed, updates } = setup(); t.after(() => updates.dispose());
  feed.check = async () => feed.emit("update-available", { version: "0.9.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "0.9.0", downloadedFile: "/update.zip" });
  await updates.check(); await updates.download(); await updates.install();
  assert.equal(feed.calls.includes("download"), false); assert.equal(feed.calls.includes("install"), false);
});

test("review: work starting during refresh asks before installing", async (t) => {
  const { feed, work, updates } = setup({ askInstall: async () => "later" }); t.after(() => updates.dispose());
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
  const { feed, work, updates } = setup({ askInstall: async () => "when-work-finishes" }); t.after(() => updates.dispose());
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
  const { feed, storage, updates } = setup({ currentVersion: "1.2.0-nightly.20261201.5", channel: "nightly" });
  t.after(() => updates.dispose());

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
  const { feed: stableFeed, updates: stableUpdates } = setup({ currentVersion: "1.2.0" });
  t.after(() => stableUpdates.dispose());
  stableFeed.check = async () => stableFeed.emit("update-available", { version: "1.1.0-nightly.20261201.1" });
  await stableUpdates.setChannel("nightly");
  assert.equal(stableUpdates.getState().status, "up-to-date");
  assert.equal(stableUpdates.getState().availableVersion, null);
});

test("post-download runningWork refresh catches work starting during download before install", async (t) => {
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
  const { feed, storage, updates } = setup({
    runningWork: work,
    askInstall: async () => { asked += 1; return "later"; },
  });
  t.after(() => updates.dispose());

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
  let swapChecked = false;
  const { feed, storage, updates } = await downloaded(t, {
    detectBundleSwap: async () => { swapChecked = true; return true; },
  });

  const res = await updates.install();
  assert.equal(swapChecked, true);
  assert.equal(res.completed, false);
  assert.equal(feed.calls.includes("install"), false);
  assert.equal(storage.installTarget, null);
  assert.match(res.state.message ?? "", /bundle or artifact swap/i);
});

test("answering now with running work does not double-prompt unless work count increases during refresh", async (t) => {
  let askCount = 0;
  const { feed, work, updates } = await downloaded(t, {
    askInstall: async () => { askCount += 1; return "now"; },
  });

  // Case 1: initialWork = 2, user chooses "now", work stays 2 during refresh -> askInstall called ONCE.
  work.set(2);
  const res1 = await updates.install();
  assert.equal(res1.completed, true);
  assert.equal(askCount, 1);
  assert.equal(feed.calls.filter((c) => c === "install").length, 1);

  // Case 2: initialWork = 1, user chooses "now", work increases to 2 during refresh -> re-prompts.
  let calls = 0;
  const { feed: feed2, work: work2, updates: updates2 } = setup({
    askInstall: async () => ++calls === 1 ? "now" : "later",
  });
  t.after(() => updates2.dispose());
  let offered = "1.2.0";
  feed2.check = async () => feed2.emit("update-available", { version: offered });
  feed2.download = async () => feed2.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  work2.set(1);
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
  const { feed, work, updates } = setup({ askInstall: async () => "when-work-finishes" }); t.after(() => updates.dispose());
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
  const options = { installPolicy: "restart-when-idle", idleInstallDelayMs: 5 } as const;
  const { work, feed, updates } = setup(options);
  t.after(() => updates.dispose());
  work.set(1);
  await updates.check();
  await updates.download();
  // Because work is running at download finish, restart-when-idle defers until work drops to 0.
  assert.equal(updates.getState().pendingRestartReason, "running-work");
  assert.equal(feed.calls.filter(c => c === "install").length, 0);

  work.set(0);
  await new Promise(resolve => setTimeout(resolve, 15));
  assert.equal(feed.calls.filter(c => c === "install").length, 1);

  // Also prove idle timer installs when work is already 0 at download completion.
  const { feed: idleFeed } = await downloaded(t, options);
  await new Promise(resolve => setTimeout(resolve, 25));
  assert.equal(idleFeed.calls.filter(c => c === "install").length, 1);
});

test("installOnQuit installs only when policy is install-on-quit and a verified file is downloaded", async (t) => {
  const { feed, storage, updates } = await downloaded(t, { installPolicy: "paused" });

  assert.equal(await updates.installOnQuit(), false);
  assert.equal(feed.calls.filter(c => c === "install").length, 0);

  updates.setInstallPolicy("install-on-quit");
  assert.equal(await updates.installOnQuit(), true);
  assert.equal(storage.installTarget, "1.1.0");
  assert.equal(feed.calls.filter(c => c === "install").length, 1);
});

test("installOnQuit aborts and cleans up on bundle swap via option or updater hook", async (t) => {
  for (const source of ["option", "updater"]) {
    const checks: unknown[] = [];
    const { feed, storage, updates } = setup({
      installPolicy: "install-on-quit",
      ...(source === "option" && {
        detectBundleSwap: (file: string) => { checks.push(file); return true; },
      }),
    });
    t.after(() => updates.dispose());
    if (source === "updater") {
      Object.assign(feed, { detectBundleSwap: () => { checks.push("hook"); return true; } });
    }
    await updates.check();
    await updates.download();
    assert.equal(await updates.installOnQuit(), false);
    assert.deepEqual(checks, [source === "option" ? "/update.zip" : "hook"]);
    assert.equal(feed.calls.includes("install"), false);
    assert.equal(storage.installTarget, null);
    const state = updates.getState();
    assert.equal(state.status, "available");
    assert.equal(state.downloadedVersion, null);
    assert.equal(state.errorContext, "install");
    assert.equal(state.canRetry, true);
    assert.match(state.message ?? "", /bundle or artifact swap/i);
  }
});

test("installOnQuit allows nightly-to-latest transition and still blocks ordinary latest downgrades", async (t) => {
  // Nightly -> latest switch (1.2.0-nightly.20261201.1 -> 1.1.0 on channel "latest") must succeed.
  const { feed: nightlyFeed, storage: nightlyStorage, updates: nightlyUpdates } = await downloaded(t, {
    currentVersion: "1.2.0-nightly.20261201.1", installPolicy: "install-on-quit",
  });

  assert.equal(await nightlyUpdates.installOnQuit(), true);
  assert.equal(nightlyStorage.installTarget, "1.1.0");
  assert.equal(nightlyFeed.calls.filter(c => c === "install").length, 1);

  // Ordinary latest -> latest downgrade (1.2.0 -> 1.1.0) must remain blocked.
  const { feed: stableFeed, storage: stableStorage, updates: stableUpdates } = await downloaded(t, {
    installPolicy: "install-on-quit",
  });
  // Simulate currentVersion being newer than the downloaded latest artifact.
  stableUpdates.getState().currentVersion = "1.2.0";

  assert.equal(await stableUpdates.installOnQuit(), false);
  assert.equal(stableStorage.installTarget, null);
  assert.equal(stableFeed.calls.includes("install"), false);
});

test("explicit when-work-finishes completes under install-on-quit and paused policies without deadlock, and policy switch cancels it", async (t) => {
  for (const policy of ["install-on-quit", "paused"] as const) {
    let askCount = 0;
    const { feed, work, updates } = await downloaded(t, {
      installPolicy: policy,
      askInstall: async () => { askCount += 1; return "when-work-finishes"; },
    });

    work.set(1);
    const res = await updates.install();
    assert.equal(res.completed, false);
    assert.equal(askCount, 1);
    assert.equal(updates.getState().pendingRestartReason, "running-work");
    assert.equal(feed.calls.filter(c => c === "install").length, 0);

    work.set(0);
    await new Promise(resolve => setTimeout(resolve, 10));
    assert.equal(feed.calls.filter(c => c === "install").length, 1, `explicit defer must complete under ${policy}`);
    assert.equal(askCount, 1, `explicit defer retry under ${policy} must not re-prompt`);
  }

  // Switching to paused AFTER an explicit defer under install-on-quit still cancels it.
  const { feed: cancelFeed, work: cancelWork, updates: cancelUpdates } = await downloaded(t, {
    installPolicy: "install-on-quit",
    askInstall: async () => "when-work-finishes",
  });

  cancelWork.set(1);
  await cancelUpdates.install();
  assert.equal(cancelUpdates.getState().pendingRestartReason, "running-work");
  cancelUpdates.setInstallPolicy("paused");
  assert.equal(cancelUpdates.getState().pendingRestartReason, "paused");
  cancelWork.set(0);
  await new Promise(resolve => setTimeout(resolve, 10));
  assert.equal(cancelFeed.calls.includes("install"), false);
});

test("scheduleRestartWhenIdle never calls askInstall when refresh sees work or work starts mid-install, and never tight-loops", async (t) => {
  // Case 1: cached count() is 0 when idle timer fires, but refresh() returns > 0 (and count() stays stale 0).
  const listeners1 = new Set<() => void>();
  let liveWork1 = 1;
  let refreshCalls1 = 0;
  let askCalls1 = 0;
  const work1: RunningWorkPort = {
    count: () => 0,
    subscribe(listener) {
      listeners1.add(listener);
      return () => listeners1.delete(listener);
    },
    async refresh() {
      refreshCalls1 += 1;
      return liveWork1;
    },
  };
  const { feed: feed1, updates: updates1 } = await downloaded(t, {
    installPolicy: "restart-when-idle", runningWork: work1, idleInstallDelayMs: 5,
    askInstall: async () => { askCalls1 += 1; return "now"; },
  });

  await new Promise(resolve => setTimeout(resolve, 30));
  assert.equal(askCalls1, 0, "idle restart must never invoke askInstall");
  assert.equal(feed1.calls.includes("install"), false);
  assert.equal(updates1.getState().pendingRestartReason, "running-work");
  assert.equal(refreshCalls1, 1, "must not tight-loop when cached count() is stale 0");

  // Once work actually drops to 0 and notifies subscribers, install completes without askInstall.
  liveWork1 = 0;
  for (const listener of listeners1) listener();
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(askCalls1, 0);
  assert.equal(feed1.calls.filter(c => c === "install").length, 1);

  // Case 2: work starts mid-install (post-download AND pre-quit refresh() > 0) during idle restart.
  const listeners2 = new Set<() => void>();
  let liveWork2 = 0;
  let refreshCalls2 = 0;
  let askCalls2 = 0;
  let phase: "post-download" | "pre-quit" | "idle" = "post-download";
  const work2: RunningWorkPort = {
    count: () => 0,
    subscribe(listener) {
      listeners2.add(listener);
      return () => listeners2.delete(listener);
    },
    async refresh() {
      refreshCalls2 += 1;
      if (phase === "pre-quit" && storage2.installTarget !== null) {
        return 1;
      }
      return liveWork2;
    },
  };
  const { feed: feed2, storage: storage2, updates: updates2 } = setup({
    installPolicy: "restart-when-idle", runningWork: work2, idleInstallDelayMs: 5,
    askInstall: async () => { askCalls2 += 1; return "now"; },
  });
  t.after(() => updates2.dispose());
  let checkCount = 0;
  feed2.check = async () => {
    checkCount += 1;
    if (checkCount === 2 && phase === "post-download") {
      // Work starts during pre-install feed refresh/download!
      liveWork2 = 2;
    }
    feed2.emit("update-available", { version: "1.1.0" });
  };
  await updates2.check();
  await updates2.download();

  // Wait for idle timer to trigger post-download deferral without askInstall or tight loop.
  await new Promise(resolve => setTimeout(resolve, 30));
  assert.equal(askCalls2, 0);
  assert.equal(feed2.calls.includes("install"), false);
  assert.equal(updates2.getState().pendingRestartReason, "running-work");
  assert.equal(storage2.installTarget, null);
  const refreshesAfterPostDownload = refreshCalls2;
  assert.equal(refreshesAfterPostDownload, 2, "initial + post-download refresh, no tight loop");

  // Next retry hits pre-quit work detection right after writeInstallRecord -> removes install record, re-defers silently.
  phase = "pre-quit";
  liveWork2 = 0;
  for (const listener of listeners2) listener();
  await new Promise(resolve => setTimeout(resolve, 30));
  assert.equal(askCalls2, 0);
  assert.equal(feed2.calls.includes("install"), false);
  assert.equal(storage2.installTarget, null, "pre-quit re-defer must remove install record");
  assert.equal(updates2.getState().pendingRestartReason, "running-work");
  assert.equal(refreshCalls2, refreshesAfterPostDownload + 3, "initial + post-download + finalWork refresh, no tight loop");

  // Finally work is genuinely idle -> installs cleanly without askInstall.
  phase = "idle";
  for (const listener of listeners2) listener();
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(askCalls2, 0);
  assert.equal(storage2.installTarget, "1.1.0");
  assert.equal(feed2.calls.filter(c => c === "install").length, 1);
});

// P1-04.3 item 4 (GOAT 1 #3993): an installer's filesystem refusal is explained instead of passed through raw.
for (const [code, expected] of [
  ["EACCES", /denied access/],
  ["EPERM", /denied access/],
  ["EROFS", /read-only file system/],
] as const) {
  test(`an installer ${code} failure explains itself and keeps the download for a retry`, async (t) => {
    const { feed, updates } = await downloaded(t);
    feed.install = async () => { throw Object.assign(new Error(`${code}: operation refused, rename '/Applications/App.app'`), { code }); };
    const result = await updates.install();
    assert.equal(result.state.status, "downloaded"); assert.equal(result.state.errorContext, "install"); assert.equal(result.state.canRetry, true);
    assert.match(result.state.message ?? "", expected);
  });
}
