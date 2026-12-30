import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { state } from "./automation/testing/automationPorts.test.harness.ts";
import { createControlSessions } from "./ControlSession.ts";
import { createTabLife, createTabStore } from "./TabLife.ts";
import { calls, makeListenedWebContents, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

type Guest = ReturnType<typeof makeListenedWebContents>;
type Options = Pick<Parameters<typeof createTabLife>[0], "isAgentTab" | "onBeforeUnload">;
function tabs(guests: Guest[], control = {}, options: Options = {}, window?: object) {
  const { port, setFromId } = makeTestPort();
  const store = createTabStore(port);
  setFromId(id => guests.find(g => g.webContents.id === id)?.webContents);
  const life = createTabLife({
    port, store, ...options, mainWindow: () => window as Electron.BrowserWindow | undefined,
    control: {
      attachGuestLifecycle: () => () => {}, restoreControlSession: async () => {},
      detachControlSession: async () => {}, ensureControlSession: async () => ({}), ...control,
    } as never,
    input: { attach: () => () => {}, syncMenuShortcuts: () => {} } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => {},
      withIdleSession: async <A>(_id: string, work: () => A) => work(),
    } as never,
  });
  return { store, life };
}

it("a navigation whose agent lost the tab while it waited leaves the person's page alone", async () => {
  const guest = makeListenedWebContents(77);
  guest.webContents.getURL = () => "https://example.com/mine";
  let held = true;
  const loseTab = async () => { held = false; };
  const { life, store } = tabs([guest], { leaveBusyPage: loseTab, resumeIfFrozen: loseTab });
  await life.createTab("tab");
  await life.registerWebview("tab", 77);
  const before = store.get().get("tab")?.navStatus;
  for (const act of [
    () => life.navigate("tab", "https://example.com/agent", undefined, () => held),
    () => life.reloadAndWait("tab", false, undefined, () => held),
    () => life.goBack("tab", undefined, () => held),
  ]) {
    held = true;
    await assert.rejects(act(), { name: "DispatchExpiredError" });
  }
  assert.equal(guest.webContents.loadURL.mock.callCount(), 0);
  assert.equal(guest.webContents.reload.mock.callCount(), 0);
  assert.deepEqual(store.get().get("tab")?.navStatus, before);
});

it("#5783: person tabs and their popups ask onBeforeUnload whatever has focus; agent tabs leave without asking until a person takes over", async () => {
  const host = {};
  const unfocused = (id: number, url = "http://127.0.0.1:48991/beforeunload?human=1") => {
    const guest = makeListenedWebContents(id);
    Object.assign(guest.webContents, {
      removeAllListeners: mock.fn(), isFocused: () => false, getURL: () => url, hostWebContents: host,
    });
    return guest;
  };
  const person = unfocused(301);
  const agent = unfocused(302);
  let leave = false;
  const asked: Array<{ tabId: string | undefined; webContentsId: number }> = [];
  const { life, store } = tabs([person, agent], {}, {
    isAgentTab: id => id === "tab-agent",
    onBeforeUnload({ tabId, webContentsId }) {
      asked.push({ tabId, webContentsId });
      return leave;
    },
  }, { webContents: host, isDestroyed: () => false, isMinimized: () => false, isVisible: () => true, isFocused: () => false });
  for (const [tab, guest] of [["tab-person", person], ["tab-agent", agent]] as const) {
    await life.createTab(tab);
    await life.registerWebview(tab, guest.webContents.id);
  }
  const unload = (guest: Guest) => {
    const preventDefault = mock.fn();
    guest.listeners.get("will-prevent-unload")?.({ preventDefault } as never);
    return preventDefault.mock.callCount();
  };
  assert.equal(unload(person), 0, "Cancel keeps the person's dirty page");
  leave = true;
  assert.equal(unload(person), 1, "Leave navigates");
  assert.equal(unload(agent), 1, "an agent tab leaves without asking");
  const prompt = { tabId: "tab-person", webContentsId: 301 };
  assert.deepEqual(asked, [prompt, prompt]);

  store.update("tab-agent", { controller: "human" });
  leave = false;
  assert.equal(unload(agent), 0, "after a takeover the person decides");
  assert.deepEqual(asked.at(-1), { tabId: "tab-agent", webContentsId: 302 });

  const open = calls(person.webContents.setWindowOpenHandler).at(-1)?.[0];
  assert.ok(typeof open === "function");
  const url = "http://127.0.0.1:48991/editor";
  open({ url, disposition: "new-window", features: "width=500,height=600" });
  const popup = unfocused(401, url);
  person.listeners.get("did-create-window")?.({
    webContents: popup.webContents, isDestroyed: () => false, destroy: mock.fn(),
    once: mock.fn(), off: mock.fn(), show: mock.fn(),
  } as never);
  const before = asked.length;
  assert.equal(unload(popup), 0, "Cancel keeps the popup's page");
  assert.equal(asked.length, before + 1, "the popup asked the person");
  assert.equal(asked.at(-1)?.webContentsId, 401);
});

it("B029/B031: registerWebview awaits bounded restoreControlSession before emitting registered state for agent tabs", async () => {
  const guest = makeListenedWebContents();
  const events: string[] = [];
  const { promise, resolve } = Promise.withResolvers<void>();
  const restore = async () => {
    events.push("restore-start");
    await promise;
  };
  const { life, store } = tabs([guest], {
    restoreControlSession: restore, restoreControlSessionBounded: restore,
  }, { isAgentTab: () => true });
  store.subscribe((_tabId, state) => {
    if (state.webContentsId === guest.webContents.id) events.push("store-emit-registered");
  });
  await life.createTab("tab-b029");
  const registering = life.registerWebview("tab-b029", guest.webContents.id);
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(events, ["restore-start"], "registerWebview must await restoreControlSession before emitting registered");
  events.push("restore-done");
  resolve();
  await registering;
  assert.deepEqual(events, ["restore-start", "restore-done", "store-emit-registered"]);
});

it("B029/B031: restoreControlSessionBounded resolves cleanly when debugger attach stalls past timeout", async () => {
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const wc = makeTestPreviewWebContents(77);
  wc.debugger.sendCommand.mock.mockImplementation(() => new Promise(() => undefined));
  store.set("tab-stuck", state("tab-stuck", { webContentsId: 77, updatedAt: "2026-12-10T00:00:00.000Z" }));
  const control = createControlSessions({ port: kit.port, store });
  const resolved = mock.fn();
  const bounded = control.restoreControlSessionBounded("tab-stuck", wc as never, 1_500).then(resolved);
  await Promise.resolve();
  assert.equal(resolved.mock.callCount(), 0);
  kit.clock.advance(1_500);
  await bounded;
  assert.equal(resolved.mock.callCount(), 1);
});
