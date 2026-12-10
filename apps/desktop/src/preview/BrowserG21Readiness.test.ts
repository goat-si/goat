import assert from "node:assert/strict";
import { it } from "node:test";
import { createControlSessions } from "./ControlSession.ts";
import { createTabLife, createTabStore } from "./TabLife.ts";
import { makeListenedWebContents, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

it("B029/B031: registerWebview awaits bounded restoreControlSession before emitting registered state for agent tabs", async () => {
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents();
  kit.setFromId(() => guest.webContents);
  const events: string[] = [];
  let releaseRestore!: () => void;
  const restorePending = new Promise<void>((resolve) => {
    releaseRestore = () => {
      events.push("restore-done");
      resolve();
    };
  });
  const control = {
    attachGuestLifecycle: () => () => {},
    restoreControlSession: async () => {
      events.push("restore-start");
      await restorePending;
    },
    restoreControlSessionBounded: async () => {
      events.push("restore-start");
      await restorePending;
    },
    detachControlSession: async () => {},
  };
  store.subscribe((_tabId, state) => {
    if (state.webContentsId === guest.webContents.id) events.push("store-emit-registered");
  });
  const life = createTabLife({
    port: kit.port,
    store,
    control: control as never,
    input: { attach: () => () => {} } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => {},
      withIdleSession: async <A>(_tabId: string, work: () => A) => work(),
    } as never,
    isAgentTab: () => true,
    mainWindow: () => undefined,
  });

  await life.createTab("tab-b029");
  const registering = life.registerWebview("tab-b029", guest.webContents.id);
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(events, ["restore-start"], "registerWebview must await restoreControlSession before emitting registered");
  releaseRestore();
  await registering;
  assert.deepEqual(events, ["restore-start", "restore-done", "store-emit-registered"]);
});

it("B029/B031: restoreControlSessionBounded resolves cleanly when debugger attach stalls past timeout", async () => {
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const wc = makeTestPreviewWebContents(77);
  wc.debugger.sendCommand.mock.mockImplementation(() => new Promise(() => undefined));
  store.set("tab-stuck", {
    tabId: "tab-stuck",
    webContentsId: 77,
    navStatus: { kind: "Idle" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "2026-12-10T00:00:00.000Z",
  });
  const control = createControlSessions({ port: kit.port, store });
  let resolved = false;
  const bounded = control.restoreControlSessionBounded("tab-stuck", wc as never, 1_500).then(() => {
    resolved = true;
  });
  await Promise.resolve();
  assert.equal(resolved, false);
  kit.clock.advance(1_500);
  await bounded;
  assert.equal(resolved, true);
});
