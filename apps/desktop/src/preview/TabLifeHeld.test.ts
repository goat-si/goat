import assert from "node:assert/strict";
import { it, mock } from "node:test";

it("a navigation whose agent lost the tab while it waited leaves the person's page alone", async () => {
  const { createTabLife, createTabStore } = await import("./TabLife.ts");
  const { makeListenedWebContents, makeTestPort } = await import("../test-fixtures/previewTestkit.ts");
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const loadURL = mock.fn(async () => undefined);
  const guest = makeListenedWebContents(77);
  const reload = mock.fn();
  Object.assign(guest.webContents, { loadURL, reload, getURL: () => "https://example.com/mine" });
  kit.setFromId(() => guest.webContents);
  const held = { value: true };
  const life = createTabLife({
    port: kit.port, store,
    control: {
      attachGuestLifecycle: () => () => {}, restoreControlSession: async () => {}, detachControlSession: async () => {},
      leaveBusyPage: async () => { held.value = false; }, resumeIfFrozen: async () => { held.value = false; },
    } as never,
    input: { attach: () => () => {} } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {}, withIdleSession: async <A>(_tabId: string, work: () => A) => work() } as never,
    mainWindow: () => undefined,
  });
  await life.createTab("tab");
  await life.registerWebview("tab", 77);
  const before = store.get().get("tab")?.navStatus;
  for (const act of [
    () => life.navigate("tab", "https://example.com/agent", undefined, () => held.value),
    () => life.reloadAndWait("tab", false, undefined, () => held.value),
    () => life.goBack("tab", undefined, () => held.value),
  ]) {
    held.value = true;
    await assert.rejects(act(), { name: "DispatchExpiredError" });
  }
  assert.equal(loadURL.mock.callCount(), 0);
  assert.equal(reload.mock.callCount(), 0);
  assert.deepEqual(store.get().get("tab")?.navStatus, before);
});
