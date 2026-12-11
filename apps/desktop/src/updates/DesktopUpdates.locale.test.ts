import { test } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";

class Work implements RunningWorkPort {
  count() { return 0; }
  subscribe() { return () => {}; }
}

test("installation guidance follows the active native catalog and unsubscribes on dispose", async () => {
  const { DESKTOP_TEXT_EN, setDesktopUiStrings } = await import("../i18n/desktopText.ts");
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: new FakeUpdateFeed(), runningWork: new Work(), storage: new FakeUpdateStorage(), askInstall: async () => "now", installationNotice: DESKTOP_TEXT_EN.updateInstallReadOnly });
  const seen: string[] = [];
  updates.subscribe((state) => { if (state.installationNotice) seen.push(state.installationNotice); });
  try {
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateInstallReadOnly: "읽기 전용 디스크예요" } }), true);
    assert.equal(updates.getState().installationNotice, "읽기 전용 디스크예요");
    updates.dispose();
    setDesktopUiStrings({ locale: "en", strings: {} });
    assert.deepEqual(seen, ["읽기 전용 디스크예요"]);
  } finally { updates.dispose(); setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("a retained update failure follows a later native language change", async () => {
  const { setDesktopUiStrings } = await import("../i18n/desktopText.ts");
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: new Work(), storage: new FakeUpdateStorage(), askInstall: async () => "now", autoDownload: false, detectBundleSwap: async () => true });
  try {
    updates.configure();
    feed.check = async () => feed.emit("update-available", { version: "1.1.0" });
    feed.download = async () => feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
    await updates.check();
    await updates.download();
    await updates.install();
    assert.match(updates.getState().message ?? "", /unexpected bundle or artifact swap/i);
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateArtifactSwap: "업데이트 파일이 바뀌어 중단했어요." } }), true);
    assert.equal(updates.getState().message, "업데이트 파일이 바뀌어 중단했어요.");
  } finally { updates.dispose(); setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("an authored updater diagnostic and its outer message both follow a later locale", async () => {
  const { setDesktopUiStrings } = await import("../i18n/desktopText.ts");
  const { UpdateDiagnostic } = await import("./UpdateDiagnostic.ts");
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: new Work(), storage: new FakeUpdateStorage(), askInstall: async () => "now", autoDownload: false });
  try {
    updates.configure();
    feed.check = async () => { throw new UpdateDiagnostic("updateUrlMalformed"); };
    await updates.check();
    assert.match(updates.getState().message ?? "", /Update URL is malformed/);
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateUrlMalformed: "업데이트 URL이 잘못됐어요.", updateCheckReason: "업데이트를 확인하지 못했어요: {reason}" } }), true);
    assert.equal(updates.getState().message, "업데이트를 확인하지 못했어요: Error: 업데이트 URL이 잘못됐어요.");
  } finally { updates.dispose(); setDesktopUiStrings({ locale: "en", strings: {} }); }
});

test("retained authored diagnostics retranslate variables but preserve external errors", async () => {
  const { setDesktopUiStrings } = await import("../i18n/desktopText.ts");
  const { UpdateDiagnostic } = await import("./UpdateDiagnostic.ts");
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({ currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: new Work(), storage: new FakeUpdateStorage(), askInstall: async () => "now", autoDownload: false });
  try {
    updates.configure();
    feed.check = async () => { throw new UpdateDiagnostic("updateDiagnostic08", { v1: "linux", v2: "arm64" }); };
    await updates.check();
    assert.equal(setDesktopUiStrings({ locale: "ko", strings: { updateDiagnostic08: "{v1}-{v2}용 파일이 없어요.", updateCheckReason: "업데이트 실패: {reason}" } }), true);
    assert.equal(updates.getState().message, "업데이트 실패: Error: linux-arm64용 파일이 없어요.");
    feed.check = async () => { throw new Error("third-party diagnostic"); };
    await updates.check();
    assert.equal(setDesktopUiStrings({ locale: "ja", strings: { updateCheckReason: "更新失敗: {reason}" } }), true);
    assert.equal(updates.getState().message, "更新失敗: Error: third-party diagnostic");
  } finally { updates.dispose(); setDesktopUiStrings({ locale: "en", strings: {} }); }
});
