import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates } from "./DesktopUpdates.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { DESKTOP_TEXT_EN } from "../i18n/desktopText.ts";

const work = { count: () => 0, subscribe: () => () => {} };

test("channel changes preserve the installation notice and the download block", async (t) => {
  const feed = new FakeUpdateFeed();
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  const notice = DESKTOP_TEXT_EN.updateInstallReadOnly;
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage: new FakeUpdateStorage(), runningWork: work, askInstall: async () => "now", autoDownload: false, installationNotice: notice });
  t.after(() => updates.dispose());
  updates.configure();
  await updates.setChannel("nightly");
  assert.equal(updates.getState().installationNotice, notice);
  await updates.download();
  assert.equal(feed.calls.includes("download"), false);
});

test("failed install retains its typed error even when record cleanup fails", async (t) => {
  const feed = new FakeUpdateFeed();
  const storage = new FakeUpdateStorage();
  storage.files.add("update.zip");
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "update.zip" });
  feed.install = () => { throw Object.assign(new Error("disk full"), { code: "ENOSPC" }); };
  storage.removeInstallRecord = async () => { throw new Error("cleanup failed"); };
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, storage, runningWork: work, askInstall: async () => "now", autoDownload: false });
  t.after(() => updates.dispose());
  updates.configure(); await updates.check(); await updates.download();
  const result = await updates.install();
  assert.equal(result.state.errorDetail?.code, "ENOSPC");
  assert.equal(result.state.status, "error_disk_space");
  assert.equal((await updates.check()).checked, true);
});
