import assert from "node:assert/strict";
import { it } from "node:test";
import { createControlSessions } from "./ControlSession.ts";
import { createTabStore } from "./TabLife.ts";
import { makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

function setup() {
  const { port } = makeTestPort();
  const store = createTabStore(port);
  const wc = makeTestPreviewWebContents();
  let attached = false;
  const listeners = new Map<string, () => void>();
  wc.debugger.isAttached = () => attached;
  wc.debugger.attach = (() => { attached = true; }) as typeof wc.debugger.attach;
  wc.debugger.detach = (() => { attached = false; }) as typeof wc.debugger.detach;
  wc.debugger.on = ((event: string, listener: () => void) => { listeners.set(event, listener); }) as typeof wc.debugger.on;
  wc.debugger.off = ((event: string) => { listeners.delete(event); }) as typeof wc.debugger.off;
  store.set("tab", { tabId: "tab", webContentsId: wc.id, navStatus: { kind: "Idle" }, controller: "none", capturing: false, audible: false, downloading: false, pictureInPicture: false, colorScheme: "system" } as never);
  return { wc, store, control: createControlSessions({ port, store }), drop: () => { attached = false; listeners.get("detach")?.(); } };
}

it("does not freeze when the guest reports audio or main-frame loading", async () => {
  const { wc, control } = setup();
  await control.restoreControlSession("tab", wc as never);
  wc.isCurrentlyAudible = () => true;
  await control.setTabHidden("tab", wc as never, true);
  wc.isCurrentlyAudible = () => false;
  wc.isLoadingMainFrame = () => true;
  await control.setTabHidden("tab", wc as never, true);
  assert.equal(wc.debugger.sendCommand.mock.calls.filter(({ arguments: args }) => args[0] === "Page.setWebLifecycleState").length, 0);
});
