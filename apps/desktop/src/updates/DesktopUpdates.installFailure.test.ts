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
