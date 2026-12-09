// #4262: the Windows installer's reason for an update that did not apply, as the restarted app keeps it.
import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";

class Work implements RunningWorkPort {
  count() { return 0; }
  subscribe() { return () => {}; }
}

test("#4262: the Windows installer's reason for the last update that did not apply stays shown until the next install", async () => {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage(); const work = new Work();
  storage.notApplied = "1.1.0";
  storage.installerFailure = { installerExitCode: 6, folder: "C:\\Users\\Jane\\AppData\\Local\\Programs\\GOAT 2 (Nightly).update-old" };
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check(); await updates.download();
  // The startup check and the download clear message; the installer's reason survives them.
  assert.deepEqual(updates.getState().lastInstallFailure, { version: "1.1.0", ...storage.installerFailure });
  assert.equal((await updates.install()).completed, true);
  assert.equal(updates.getState().lastInstallFailure, undefined);
  updates.dispose();
});

test("an installer result without an update that did not apply is not shown", async () => {
  const storage = new FakeUpdateStorage();
  storage.installerFailure = { installerExitCode: 6, folder: "C:\\x.update-old" };
  const updates = new DesktopUpdates({ currentVersion: "1.1.0", channel: "latest", updater: new FakeUpdateFeed(), storage, runningWork: new Work(), askInstall: async () => "now", autoDownload: false });
  updates.configure(); await updates.check();
  assert.equal(updates.getState().lastInstallFailure, undefined);
  updates.dispose();
});

const blocked = { installerExitCode: null, folder: null, helperExitCode: 2, reason: "blocked", blocker: "goat2-host (pid 4242)" } as const;
// discipline-allow: test-fixed-sleep no child process or deadline: proves an install does NOT start within 6x the 5 ms idle delay
const settle = (ms = 30) => new Promise((resolve) => setTimeout(resolve, ms));
/** Polls (bounded, 2 s) until the condition holds. */
async function until(condition: () => boolean): Promise<void> {
  const deadline = Date.now() + 2_000;
  while (!condition() && Date.now() < deadline) await new Promise((resolve) => setImmediate(resolve));
}

function restartedAfterFailure(offered: string, installPolicy: "restart-when-idle" | "install-on-quit" = "restart-when-idle") {
  const feed = new FakeUpdateFeed(); const storage = new FakeUpdateStorage();
  storage.notApplied = "1.1.0";
  storage.installerFailure = blocked;
  feed.check = async () => feed.emit("update-available", { version: offered });
  feed.download = async () => feed.emit("update-downloaded", { version: offered, downloadedFile: "/update.zip" });
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", installPolicy, updater: feed, storage, runningWork: new Work(), askInstall: async () => "now", autoDownload: false, idleInstallDelayMs: 5, awayRecheckMs: 5 });
  updates.configure();
  return { feed, storage, updates, installs: () => feed.calls.filter((call) => call === "install").length };
}

test("the app never restarts on its own into the version whose install just failed, and says why", async (t) => {
  const { updates, installs } = restartedAfterFailure("1.1.0");
  t.after(() => updates.dispose());
  await updates.check(); await updates.download();
  await settle();
  assert.equal(installs(), 0, "an automatic restart would run the same failing install again");
  assert.equal(updates.getState().status, "downloaded");
  assert.equal(updates.getState().notAppliedVersion, "1.1.0");
  assert.deepEqual(updates.getState().lastInstallFailure, { version: "1.1.0", ...blocked });
  // The person read the reason and asks again: that install runs.
  assert.equal((await updates.install()).completed, true);
  assert.equal(installs(), 1);
});

test("the loop stops even when the helper left no reason (an older helper, or it was ended)", async (t) => {
  const { storage, updates, installs } = restartedAfterFailure("1.1.0");
  storage.installerFailure = null;
  t.after(() => updates.dispose());
  await updates.check(); await updates.download();
  await settle();
  assert.equal(installs(), 0);
  assert.equal(updates.getState().notAppliedVersion, "1.1.0");
});

test("a newer version than the one that failed restarts on its own again", async (t) => {
  const { updates, installs } = restartedAfterFailure("1.2.0");
  t.after(() => updates.dispose());
  await updates.check(); await updates.download();
  await until(() => installs() > 0);
  assert.equal(installs(), 1);
});

test("install-on-quit does not run the install that just failed again at every quit", async (t) => {
  const { updates, installs } = restartedAfterFailure("1.1.0", "install-on-quit");
  t.after(() => updates.dispose());
  await updates.check(); await updates.download();
  assert.equal(await updates.installOnQuit(), false);
  assert.equal(installs(), 0);
});

test("switching channels away and back keeps the version that did not install from restarting on its own", async (t) => {
  const { updates, installs } = restartedAfterFailure("1.1.0");
  t.after(() => updates.dispose());
  await updates.setChannel("nightly");
  await updates.setChannel("latest");
  assert.equal(updates.getState().notAppliedVersion, "1.1.0");
  assert.deepEqual(updates.getState().lastInstallFailure, { version: "1.1.0", ...blocked });
  await updates.download();
  await settle();
  assert.equal(installs(), 0);
});
