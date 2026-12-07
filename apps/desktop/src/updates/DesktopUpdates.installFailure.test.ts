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
