// A guest that must keep running while hidden (an agent owns or drives its tab, or its page shows a dialog) is never
// throttled, frozen or closed for idleness, and is woken before agent input or a capture reaches it.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it, mock } from "node:test";
import { createControlSessions } from "./ControlSession.ts";
import { createGuestInput } from "./Input.ts";
import { createScreencast } from "./Screencast.ts";
import { createTabLife, createTabStore } from "./TabLife.ts";
import { flush, makeListenedWebContents, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const lifecycleStates = (wc: ReturnType<typeof makeTestPreviewWebContents>) =>
  wc.debugger.sendCommand.mock.calls
    .filter(({ arguments: args }) => args[0] === "Page.setWebLifecycleState")
    .map(({ arguments: args }) => (args[1] as { state: string }).state);

function controlSetup(awake: { value: boolean }) {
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
  // The desktop store says "none" for an agent's tab: agent ownership lives in automation, not in this field.
  store.set("tab", { tabId: "tab", webContentsId: wc.id, navStatus: { kind: "Idle" }, controller: "none", capturing: false, audible: false, downloading: false, pictureInPicture: false, colorScheme: "system" } as never);
  const control = createControlSessions({ port, store, mustStayAwake: () => awake.value });
  return { wc, control, drop: () => { attached = false; listeners.get("detach")?.(); } };
}

it("does not throttle or freeze a hidden tab that must stay awake, and freezes it again once it may sleep", async () => {
  const awake = { value: true };
  const { wc, control } = controlSetup(awake);
  const window = Object.assign(new EventEmitter(), { isDestroyed: () => false });
  const guest = new EventEmitter();
  const throttle = mock.fn();
  Object.assign(wc, { on: guest.on.bind(guest), off: guest.off.bind(guest), setBackgroundThrottling: throttle });
  await control.restoreControlSession("tab", wc as never);
  const dispose = control.attachGuestLifecycle("tab", wc as never, () => window as never);
  window.emit("minimize"); await flush();
  assert.deepEqual(lifecycleStates(wc), []);
  assert.equal(throttle.mock.callCount(), 0);
  window.emit("restore"); await flush();
  awake.value = false;
  window.emit("minimize"); await flush();
  assert.deepEqual(lifecycleStates(wc), ["frozen"]);
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [true]);
  dispose();
});

it("throttles and freezes a tab the agent gave back when it is still hidden, and leaves a visible one alone", async () => {
  const awake = { value: true };
  const { wc, control } = controlSetup(awake);
  const throttle = mock.fn();
  Object.assign(wc, { setBackgroundThrottling: throttle });
  await control.restoreControlSession("tab", wc as never);
  await control.setTabHidden("tab", wc as never, true);
  control.settleHidden("tab", wc as never); await flush();
  assert.deepEqual(lifecycleStates(wc), [], "the agent still holds it");
  awake.value = false;
  control.settleHidden("tab", wc as never); await flush();
  assert.deepEqual(lifecycleStates(wc), ["frozen"]);
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [true]);
  await control.setTabHidden("tab", wc as never, false);
  control.settleHidden("tab", wc as never); await flush();
  assert.deepEqual(lifecycleStates(wc), ["frozen", "active"]);
});

it("brings a dropped debugger back at once for a hidden tab that must stay awake", async () => {
  const awake = { value: true };
  const { wc, control, drop } = controlSetup(awake);
  await control.restoreControlSession("tab", wc as never);
  await control.setTabHidden("tab", wc as never, true);
  drop();
  await flush();
  assert.ok(control.get(wc.id), "an agent's hidden tab must not wait for the next show to get its debugger back");
});

function tabLifeSetup(deps: { isAgentTab?: () => boolean; mustStayAwake?: () => boolean; keepFromIdleClose?: () => boolean; onIdleClose?: (tabId: string) => void }) {
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents();
  const throttle = mock.fn();
  Object.assign(guest.webContents, { setBackgroundThrottling: throttle, isCurrentlyAudible: () => false, isLoadingMainFrame: () => false });
  kit.setFromId(() => guest.webContents);
  const control = { attachGuestLifecycle: () => () => {}, restoreControlSession: async () => {}, detachControlSession: async () => {} };
  const life = createTabLife({
    port: kit.port, store, control: control as never, input: { attach: () => () => {} } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => {}, withIdleSession: async <A>(_tabId: string, work: () => A) => work() } as never,
    mainWindow: () => undefined,
    ...(deps.isAgentTab ? { isAgentTab: deps.isAgentTab } : {}),
    ...(deps.mustStayAwake ? { mustStayAwake: deps.mustStayAwake } : {}),
    ...(deps.keepFromIdleClose ? { keepFromIdleClose: deps.keepFromIdleClose } : {}),
    ...(deps.onIdleClose ? { onIdleClose: deps.onIdleClose } : {}),
  });
  return { life, store, guest, throttle };
}

it("unthrottles an agent tab's guest at registration and never reserves it for an idle close", async () => {
  const { life, store, guest, throttle } = tabLifeSetup({ isAgentTab: () => true });
  await life.createTab("tab");
  await life.registerWebview("tab", guest.webContents.id);
  assert.equal(store.get().get("tab")?.controller, "none");
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [false]);
  assert.equal(await life.reserveIdleTabClose("tab", guest.webContents.id, 1), null);
  assert.equal(store.get().get("tab")?.webContentsId, guest.webContents.id);
});

// An agent tab the agent has left may hibernate (AutomationAgentTabSleep.ts): it still runs unthrottled while hidden, but
// keepFromIdleClose decides the idle close, and onIdleClose runs while the tab is still in the store, before it goes.
it("closes an agent tab for idleness once keepFromIdleClose lets it go, telling onIdleClose first", async () => {
  const keep = { value: true };
  const order: string[] = [];
  const holder: { store?: ReturnType<typeof tabLifeSetup>["store"] } = {};
  const setup = tabLifeSetup({ isAgentTab: () => true, mustStayAwake: () => true, keepFromIdleClose: () => keep.value, onIdleClose: (tabId) => order.push("idle-close " + tabId + " in-store=" + String(holder.store?.get().has(tabId))) });
  holder.store = setup.store;
  const { life, store, guest, throttle } = setup;
  await life.createTab("tab");
  await life.registerWebview("tab", guest.webContents.id);
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [false]);
  assert.equal(await life.reserveIdleTabClose("tab", guest.webContents.id, 1), null);
  keep.value = false;
  const id = await life.reserveIdleTabClose("tab", guest.webContents.id, 2);
  assert.ok(id);
  assert.equal(await life.beginIdleTabCleanup("tab", id, 2), true);
  assert.equal(await life.finishIdleTabClose("tab", id, 2), true);
  assert.deepEqual(order, ["idle-close tab in-store=true"]);
  assert.equal(store.get().has("tab"), false);
});

it("never idle-closes a tab whose controller is the agent, whatever keepFromIdleClose says", async () => {
  const { life, store, guest } = tabLifeSetup({ isAgentTab: () => true, keepFromIdleClose: () => false });
  await life.createTab("tab");
  await life.registerWebview("tab", guest.webContents.id);
  store.set("tab", { ...store.get().get("tab")!, controller: "agent" });
  assert.equal(await life.reserveIdleTabClose("tab", guest.webContents.id, 1), null);
});

it("refuses to finish an idle close when the tab must stay awake after the reservation began", async () => {
  const awake = { value: false };
  const { life, store, guest, throttle } = tabLifeSetup({ mustStayAwake: () => awake.value });
  await life.createTab("tab");
  await life.registerWebview("tab", guest.webContents.id);
  assert.equal(throttle.mock.callCount(), 0);
  const id = await life.reserveIdleTabClose("tab", guest.webContents.id, 1);
  assert.ok(id);
  assert.equal(await life.beginIdleTabCleanup("tab", id, 1), true);
  // Agent input starts, or the page opens a dialog, while the web side is stopping a recording.
  awake.value = true;
  assert.equal(await life.finishIdleTabClose("tab", id, 1), false);
  await life.cancelIdleTabClose("tab", id, 1);
  assert.equal(store.get().get("tab")?.webContentsId, guest.webContents.id);
  assert.equal(life.isClosing("tab"), false);
});

function screencastSetup(awake: { value: boolean }, wakeFails = false) {
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const wc = makeTestPreviewWebContents();
  const throttle = mock.fn();
  Object.assign(wc, { setBackgroundThrottling: throttle });
  kit.setFromId(() => wc as never);
  store.set("tab", { tabId: "tab", webContentsId: wc.id, navStatus: { kind: "Idle" }, controller: "none", capturing: false, audible: false, downloading: false, pictureInPicture: false, colorScheme: "system" } as never);
  const order: string[] = [];
  const wake = mock.fn(async () => {
    order.push(`wake capturing=${String(store.get().get("tab")?.capturing)}`);
    if (wakeFails) throw new Error("the page stayed frozen");
  });
  const window = { isDestroyed: () => false, webContents: { isDestroyed: () => false, setBackgroundThrottling: () => {}, getBackgroundThrottling: () => true } };
  const screencast = createScreencast({
    port: kit.port, store, control: { get: () => undefined, wake }, artifacts: undefined,
    mainWindow: () => window as never, requireWebContents: () => wc as never, isClosing: () => false,
    mustStayAwake: () => awake.value,
  });
  return { screencast, store, throttle, order };
}

it("resumes a frozen guest once a capture holds it, and leaves an awake guest unthrottled when the capture ends", async () => {
  const awake = { value: true };
  const { screencast, throttle, order } = screencastSetup(awake);
  const consumer = Symbol("still");
  await screencast.startFrameCapture("tab", consumer);
  assert.deepEqual(order, ["wake capturing=true"]);
  await screencast.stopFrameCapture("tab", consumer);
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [false]);
  awake.value = false;
  await screencast.startFrameCapture("tab", consumer);
  await screencast.stopFrameCapture("tab", consumer);
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [false, false, true]);
});

it("fails a capture start and gives its hold back when the guest stays frozen", async () => {
  const { screencast, store, throttle, order } = screencastSetup({ value: false }, true);
  const consumer = Symbol("still");
  await assert.rejects(screencast.startFrameCapture("tab", consumer), /stayed frozen/);
  assert.deepEqual(order, ["wake capturing=true"]);
  assert.equal(store.get().get("tab")?.capturing, false);
  assert.deepEqual(throttle.mock.calls.map(({ arguments: args }) => args[0]), [false, true]);
  // The failed start left no session behind: the next start begins a fresh one.
  await assert.rejects(screencast.startFrameCapture("tab", consumer), /stayed frozen/);
  assert.equal(order.length, 2);
});

it("throws from wake when the page stays frozen", async () => {
  const { wc, control } = controlSetup({ value: false });
  await control.restoreControlSession("tab", wc as never);
  await control.setTabHidden("tab", wc as never, true);
  assert.deepEqual(lifecycleStates(wc), ["frozen"]);
  const send = wc.debugger.sendCommand.mock;
  send.mockImplementation(async (method: string, params?: unknown) => {
    if (method === "Page.setWebLifecycleState" && (params as { state: string }).state === "active") throw new Error("refused");
    return undefined;
  });
  await assert.rejects(control.wake(wc as never), /wakeGuest/);
  send.mockImplementation(async () => undefined);
  await control.wake(wc as never);
  await control.wake(wc as never);
  assert.deepEqual(lifecycleStates(wc), ["frozen", "active", "active"]);
});

it("fails agent input without dispatching when the guest cannot be woken", async () => {
  const { port } = makeTestPort();
  const store = createTabStore(port);
  const guest = makeListenedWebContents();
  const dispatch = mock.fn(async () => undefined);
  const input = createGuestInput({ port, store, wakeForAgentInput: async () => { throw new Error("the page stayed frozen"); } });
  await assert.rejects(input.withAgentInputInjection("tab", dispatch, { wc: guest.webContents as never }), /stayed frozen/);
  assert.equal(dispatch.mock.callCount(), 0);
  assert.equal(input.isAgentInjectingInput("tab"), false);
});

it("wakes the guest before agent input is dispatched", async () => {
  const { port } = makeTestPort();
  const store = createTabStore(port);
  const guest = makeListenedWebContents();
  const order: string[] = [];
  let release = () => {};
  const input = createGuestInput({
    port, store,
    wakeForAgentInput: async (tabId) => {
      order.push(`wake ${tabId} injecting=${String(input.isAgentInjectingInput(tabId))}`);
      await new Promise<void>((resolve) => { release = resolve; });
      order.push("woken");
    },
  });
  const done = input.withAgentInputInjection("tab", async () => { order.push("dispatch"); }, { wc: guest.webContents as never });
  await flush();
  assert.deepEqual(order, ["wake tab injecting=true"]);
  release();
  await done;
  assert.deepEqual(order, ["wake tab injecting=true", "woken", "dispatch"]);
  assert.equal(input.isAgentInjectingInput("tab"), false);
});

it("B021/B061: background_agent_tab_holds_rendering_active_and_main_window_throttling_during_steps", async () => {
  const { createPreviewManager } = await import("./Manager.ts");
  const { runtimeTabIdFor } = await import("./automation/AutomationPorts.ts");
  const { createBackgroundThrottlingController } = await import("../window/backgroundThrottling.ts");
  const kit = makeTestPort();
  const bgThrottling = createBackgroundThrottlingController();
  let mainThrottled = true;
  const fakeMainWindow = Object.assign(new EventEmitter(), {
    isDestroyed: () => false,
    webContents: {
      isDestroyed: () => false,
      setBackgroundThrottling: (allowed: boolean) => {
        mainThrottled = allowed;
      },
      getBackgroundThrottling: () => mainThrottled,
    },
  });
  bgThrottling.attachWindow(fakeMainWindow);

  const guest = makeListenedWebContents(888);
  let guestThrottled = true;
  let debuggerAttached = false;
  const page = {
    hostWebContents: fakeMainWindow.webContents,
    setBackgroundThrottling: (allowed: boolean) => { guestThrottled = allowed; },
    isCurrentlyAudible: () => false,
    isLoadingMainFrame: () => false,
    getURL: () => "https://example.com/",
    getTitle: () => "Example",
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    setZoomFactor: () => {},
    setAudioMuted: () => {},
    isDevToolsOpened: () => false,
    debugger: {
      isAttached: () => debuggerAttached,
      attach: () => { debuggerAttached = true; },
      detach: () => { debuggerAttached = false; },
      on: () => {},
      off: () => {},
      sendCommand: async (method: string) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        return {};
      },
    },
  };
  Object.assign(guest.webContents, page);
  const replacement = makeListenedWebContents(889);
  Object.assign(replacement.webContents, page);
  kit.setFromId((id) => (id === 888 ? guest.webContents : id === 889 ? replacement.webContents : undefined));

  const manager = createPreviewManager(kit.port, {
    backgroundThrottling: bgThrottling,
    egress: { dnsCheck: false },
  });
  manager.setMainWindow(fakeMainWindow as never);

  const observedAgentActive: boolean[] = [];
  manager.subscribeStateChanges((_tabId, state) => {
    observedAgentActive.push(state.agentActive === true);
  });

  manager.subscribeAgentTabRequests((req) => {
    if (req.action === "open") {
      const runtimeId = runtimeTabIdFor(req.threadKey, req.tabId)!;
      void manager.createTab(runtimeId).then(() => manager.registerWebview(runtimeId, 888));
    }
  });

  const port = manager.automation.portFor("env-1:thr-1");
  const ref = await port.openAgentTab({ requestId: `${manager.automation.epoch}.bg:1`, url: "https://example.com/" });
  assert.equal("kind" in ref, false);
  if ("kind" in ref) return;

  assert.equal(bgThrottling.isUnthrottled(), false, "idle mainWindow starts throttled");

  const lease = await port.cdp(ref);
  assert.equal("kind" in lease, false);
  if ("kind" in lease) return;

  assert.equal(bgThrottling.isUnthrottled(), true, "active CDP lease holds mainWindow unthrottled");
  assert.equal(mainThrottled, false);
  assert.equal(observedAgentActive.at(-1), true, "active CDP lease marks tab agentActive=true for renderingActive");

  lease.end();
  assert.equal(bgThrottling.isUnthrottled(), false, "ending CDP lease releases mainWindow backgroundThrottling hold");
  assert.equal(mainThrottled, true);
  assert.equal(observedAgentActive.at(-1), true, "agentActive stays true during bounded ~2s post-step grace window");

  // Advance past the 2s grace window -> agentActive drops to false so idle hibernation can proceed
  kit.clock.advance(2_100);
  await flush();
  assert.equal(observedAgentActive.at(-1), false, "agentActive drops to false after bounded post-step grace expires");

  // The agent left the tab: its parked page may be throttled, whatever its thread does, until the next step.
  assert.equal(guestThrottled, false);
  kit.clock.advance(90_000);
  assert.equal(guestThrottled, true, "a tab without a step for the idle time no longer draws off screen");
  const next = await port.cdp(ref);
  assert.equal(guestThrottled, false, "the next step finds the page at full speed");
  if (!("kind" in next)) next.end();

  // Reading is use too: it lifts the throttle, and a tab that is only read is never throttled under the agent.
  kit.clock.advance(90_000);
  assert.equal(guestThrottled, true);
  assert.equal("kind" in (await port.logs(ref, 0)), false);
  assert.equal(guestThrottled, false, "a read finds the page at full speed");
  for (let n = 0; n < 6; n++) {
    kit.clock.advance(60_000);
    await port.logs(ref, 0);
    assert.equal(guestThrottled, false, "a tab the agent keeps reading stays at full speed");
  }

  // The same guest registers again on every page load: a page that reloads itself stays throttled.
  kit.clock.advance(90_000);
  assert.equal(guestThrottled, true);
  await manager.registerWebview(ref.tabId, 888);
  assert.equal(guestThrottled, true);

  // A new guest starts unthrottled; without the agent it is throttled in turn.
  await manager.registerWebview(ref.tabId, 889);
  assert.equal(guestThrottled, false);
  kit.clock.advance(90_000);
  assert.equal(guestThrottled, true);

  await manager.destroy();
});
