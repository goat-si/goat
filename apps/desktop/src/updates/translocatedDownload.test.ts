import assert from "node:assert/strict";
import { test } from "node:test";
import { DESKTOP_TEXT_EN } from "../i18n/desktopText.ts";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";

class IdleWork implements RunningWorkPort {
  count(): number { return 0; }
  subscribe(): () => void { return () => undefined; }
}

test("a translocated macOS installation fails fast pre-download with actionable notice and zero download calls", async () => {
  const feed = new FakeUpdateFeed();
  let downloadCalls = 0;
  feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
  feed.download = async () => {
    downloadCalls += 1;
    feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.dmg" });
  };
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0",
    channel: "latest",
    updater: feed,
    runningWork: new IdleWork(),
    storage: new FakeUpdateStorage(),
    askInstall: async () => "now",
    autoDownload: false,
    installationNotice: DESKTOP_TEXT_EN.updateInstallTranslocated,
  });
  try {
    updates.configure();
    await updates.check();
    assert.equal(updates.getState().status, "available");
    const result = await updates.download();
    assert.equal(downloadCalls, 0, "translocated build must never download an update it cannot apply");
    assert.equal(result.completed, false);
    assert.equal(result.state.status, "error_translocated_or_readonly");
    assert.equal(result.state.canRetry, false);
    assert.match(result.state.message ?? "", /Move GOAT to Applications/i);
  } finally {
    updates.dispose();
  }
});
