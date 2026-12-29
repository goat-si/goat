import assert from "node:assert/strict";
import { it } from "node:test";
import { createControlSessions } from "./ControlSession.ts";
import { createTabStore } from "./TabLife.ts";
import { makeTestPort, makeTestPreviewWebContents, flush } from "../test-fixtures/previewTestkit.ts";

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

it("freezes idle hidden tabs, purges renderer memory on freeze, and resumes on show and demand", async () => {
  const { wc, control } = setup();
  await control.restoreControlSession("tab", wc as never);
  await control.setTabHidden("tab", wc as never, true);
  assert.ok(wc.debugger.sendCommand.mock.calls.some(({ arguments: args }) => args[0] === "Page.setWebLifecycleState" && (args[1] as {state: string}).state === "frozen"));
  assert.ok(wc.debugger.sendCommand.mock.calls.some(({ arguments: args }) => args[0] === "Memory.purgeMemory"));
  await control.setTabHidden("tab", wc as never, false);
  await control.setTabHidden("tab", wc as never, true);
  await control.ensureControlSession(wc as never);
  await control.setTabHidden("tab", wc as never, true);
  await control.leaveBusyPage(wc as never);
  assert.equal(wc.debugger.sendCommand.mock.calls.filter(({ arguments: args }) => args[0] === "Page.setWebLifecycleState" && (args[1] as {state: string}).state === "active").length, 3);
  assert.equal(wc.debugger.sendCommand.mock.calls.filter(({ arguments: args }) => args[0] === "Memory.purgeMemory").length, 3);
});

it("does not freeze busy tabs and restores a dropped hidden debugger lazily", async () => {
  const { wc, store, control, drop } = setup();
  await control.restoreControlSession("tab", wc as never);
  for (const patch of [{ audible: true }, { capturing: true }, { controller: "human" }, { navStatus: { kind: "Loading" } }]) {
    store.update("tab", patch as never);
    await control.setTabHidden("tab", wc as never, true);
    store.update("tab", { audible: false, capturing: false, controller: "none", navStatus: { kind: "Idle" } });
  }
  assert.equal(wc.debugger.sendCommand.mock.calls.filter(({ arguments: args }) => args[0] === "Page.setWebLifecycleState").length, 0);
  drop();
  await flush();
  assert.equal(control.get(wc.id), undefined);
  await control.setTabHidden("tab", wc as never, false);
  assert.ok(control.get(wc.id));
});

it("recovers visible sessions eagerly and hidden sessions on demand", async () => {
  const { wc, control, drop } = setup();
  await control.restoreControlSession("tab", wc as never);
  drop();
  await flush();
  assert.ok(control.get(wc.id));
  await control.setTabHidden("tab", wc as never, true);
  drop();
  await flush();
  assert.equal(control.get(wc.id), undefined);
  await control.ensureControlSession(wc as never);
  assert.ok(control.get(wc.id));
});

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

it("wires window and guest visibility and removes all lifecycle listeners", async () => {
  const { EventEmitter } = await import("node:events");
  const { mock } = await import("node:test");
  const { wc, control } = setup();
  const window = Object.assign(new EventEmitter(), { isDestroyed: () => false });
  const guest = new EventEmitter();
  const throttle = mock.fn();
  Object.assign(wc, { on: guest.on.bind(guest), off: guest.off.bind(guest), setBackgroundThrottling: throttle });
  let visibility = "hidden";
  wc.debugger.sendCommand.mock.mockImplementation(async (method: string) => method === "Runtime.evaluate" ? { result: { value: visibility } } : undefined);
  await control.restoreControlSession("tab", wc as never);
  const dispose = control.attachGuestLifecycle("tab", wc as never, () => window as never);
  const states = () => wc.debugger.sendCommand.mock.calls.filter(({ arguments: args }) => args[0] === "Page.setWebLifecycleState").map(({ arguments: args }) => (args[1] as { state: string }).state);
  for (const [hide, show] of [["hide", "show"], ["minimize", "restore"]] as const) {
    window.emit(hide); await flush();
    window.emit(show); await flush();
  }
  visibility = "visible";
  guest.emit("blur"); await flush();
  assert.deepEqual(states(), ["frozen", "active", "frozen", "active"]);
  visibility = "hidden";
  guest.emit("blur"); await flush();
  guest.emit("focus"); await flush();
  assert.deepEqual(states(), ["frozen", "active", "frozen", "active", "frozen", "active"]);
  assert.equal(throttle.mock.callCount(), 3);
  assert.ok(throttle.mock.calls.every(({ arguments: args }) => args[0] === true));
  dispose();
  for (const event of ["hide", "show", "minimize", "restore"]) assert.equal(window.listenerCount(event), 0);
  for (const event of ["focus", "blur"]) assert.equal(guest.listenerCount(event), 0);
  window.emit("hide"); window.emit("show"); await flush();
  assert.equal(states().length, 6);
});
