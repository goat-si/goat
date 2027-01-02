// discipline-allow: test-bloat-ratio One option of Manager.ts reaches four modules that freeze or slow down a page. Hiding the window and an idle agent are tried with it and without it.
// A guest that must keep running while hidden (an agent owns or drives its tab, or its page shows a dialog) is never
// throttled, frozen or closed for idleness, and is woken before agent input or a capture reaches it.
import assert from "node:assert/strict";
import { it, mock } from "node:test";
import { AGENT_TAB_IDLE_MS } from "./automation/AutomationAgentTabSleep.ts";
import { runtimeTabIdFor } from "./automation/AutomationPortsContract.ts";
import { createGuestInput } from "./Input.ts";
import { createPreviewManager } from "./Manager.ts";
import { createScreencast } from "./Screencast.ts";
import { createTabLife, createTabStore } from "./TabLife.ts";
import { flush, makeAttachingGuest, makeTestPort, makeListenedWebContents, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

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

for (const staysAwake of [true, false]) {
  const setup = () => {
    const kit = makeTestPort();
    const guest = makeAttachingGuest(42), host = makeTestPreviewWebContents(1);
    const throttle = mock.fn();
    Object.assign(guest.wc, { hostWebContents: host, setBackgroundThrottling: throttle, isCurrentlyAudible: () => false, isLoadingMainFrame: () => false });
    kit.setFromId(() => guest.wc as never);
    const manager = createPreviewManager(kit.port, { egress: { dnsCheck: false }, staysAwake, browserPartitions: { partitionOf: () => "persist:goat2-browser", has: () => true } });
    const window = new Map<string, () => void>();
    manager.setMainWindow({ isDestroyed: () => false, webContents: host, on: (event: string, heard: () => void) => window.set(event, heard), off: () => {}, once: () => {} } as never);
    const isSlow = () => throttle.mock.calls.at(-1)?.arguments[0] === true;
    return { kit, guest, manager, window, isSlow };
  };

  it("a window that is hidden " + (staysAwake ? "leaves the page of an app running" : "freezes a tab of the person"), async () => {
    const { guest, manager, window, isSlow } = setup();
    await manager.createTab("tab");
    await manager.registerWebview("tab", 42);
    await flush();
    window.get("hide")!();
    await flush();
    assert.equal(guest.sendCommand.mock.calls.some(({ arguments: [method, params] }) => method === "Page.setWebLifecycleState" && (params as { state: string }).state === "frozen"), !staysAwake);
    assert.equal(isSlow(), !staysAwake);
    await manager.destroy();
  });

  it("an agent that is idle " + (staysAwake ? "leaves the page of an app at its speed" : "lets its tab rest"), async () => {
    const { kit, manager, isSlow } = setup();
    manager.subscribeAgentTabRequests((request) => {
      const tab = runtimeTabIdFor(request.threadKey, request.tabId)!;
      if (request.action === "open") void manager.createTab(tab).then(() => manager.registerWebview(tab, 42));
    });
    // This page answers no navigation, and the tab is the agent's all the same.
    await manager.automation.portFor("env-1:thr").openAgentTab({ requestId: manager.automation.epoch + ".host0123456789abcdef-1:1", url: "https://example.com/" });
    kit.clock.advance(AGENT_TAB_IDLE_MS * 2);
    await flush();
    assert.equal(isSlow(), !staysAwake);
    await manager.destroy();
  });
}
