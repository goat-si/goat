// Ports of the slice-1 cases of GOAT v1 apps/desktop/src/preview/Manager.guestEvents.test.ts @ 916b5ccc1b2 on
// node:test. v1's load-failure cases read the server relay's lines; here they read the published navStatus (no
// relay in GOAT 2 yet), which is what the browser tab shows.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import type { PreviewNavStatus } from "./Manager.ts";
import { FIRST_PAINT_CHANNEL, REQUEST_PAINT_CHANNEL } from "./GuestProtocol.ts";
import { calls, flush, makeListenedWebContents, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

describe("PreviewManager guest events", () => {
  it("disposes an active idle reservation even when renderer cleanup never replies", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    await manager.createTab("tab_dispose_reserved");
    await manager.registerWebview("tab_dispose_reserved", 42);
    const id = await manager.reserveIdleTabClose("tab_dispose_reserved", 42, 1);
    assert.ok(id);
    assert.equal(await manager.beginIdleTabCleanup("tab_dispose_reserved", id, 1), true);
    const destroyed = manager.destroy();
    const done = await Promise.race([destroyed.then(() => true), new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 100))]);
    assert.equal(done, true);
  });
  it("cancels a reservation when its guest crashes before cleanup begins", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeListenedWebContents();
    let destroyed = false;
    Object.assign(guest.webContents, { isDestroyed: () => destroyed });
    setFromId(() => guest.webContents);
    await manager.createTab("tab_crash_reserved");
    await manager.prepareWebview(guest.webContents as never);
    await manager.registerWebview("tab_crash_reserved", 42);
    const id = await manager.reserveIdleTabClose("tab_crash_reserved", 42, 1);
    assert.ok(id);
    destroyed = true;
    guest.listeners.get("destroyed")!();
    await flush(100);
    assert.equal(await manager.beginIdleTabCleanup("tab_crash_reserved", id, 1), false);
    await manager.destroy();
  });
  it("releases an active reservation when its guest is destroyed", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeListenedWebContents();
    let destroyed = false;
    Object.assign(guest.webContents, { isDestroyed: () => destroyed });
    setFromId(() => guest.webContents);
    await manager.createTab("tab_crash_active");
    await manager.prepareWebview(guest.webContents as never);
    await manager.registerWebview("tab_crash_active", 42);
    const id = await manager.reserveIdleTabClose("tab_crash_active", 42, 1);
    assert.ok(id);
    assert.equal(await manager.beginIdleTabCleanup("tab_crash_active", id, 1), true);
    destroyed = true;
    guest.listeners.get("destroyed")!();
    await flush();
    const replacement = makeListenedWebContents();
    setFromId(() => replacement.webContents);
    await manager.createTab("tab_crash_active");
    await manager.registerWebview("tab_crash_active", 43);
    const closing = manager.closeTab("tab_crash_active");
    const closed = await Promise.race([closing.then(() => true), new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 100))]);
    assert.equal(closed, true);
    await manager.destroy();
  });
  it("tracks renderer unresponsiveness and the loading watchdog independently", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    const states: Array<{ unresponsive?: boolean; slowLoading?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_stall");
    await manager.registerWebview("tab_stall", 42);
    assert.equal(states.at(-1)?.unresponsive, false);
    guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
    clock.advance(9_999);
    assert.equal(states.at(-1)?.slowLoading, false);
    clock.advance(1);
    assert.equal(states.at(-1)?.slowLoading, true);
    assert.equal(states.at(-1)?.unresponsive, false);
    guest.listeners.get("unresponsive")!();
    assert.equal(states.at(-1)?.unresponsive, true);
    guest.listeners.get("responsive")!();
    assert.equal(states.at(-1)?.unresponsive, false);
    assert.equal(states.at(-1)?.slowLoading, true);
    guest.listeners.get("did-stop-loading")!();
    assert.equal(states.at(-1)?.unresponsive, false);
    assert.equal(states.at(-1)?.slowLoading, false);
    await manager.destroy();
  });
  it("clears canceled provisional navigation and ignores iframe-only loads", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    let loadingMain = false;
    Object.assign(guest.webContents, { isLoadingMainFrame: () => loadingMain });
    setFromId(() => guest.webContents);
    const states: Array<{ slowLoading?: boolean; unresponsive?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_canceled_paint");
    await manager.registerWebview("tab_canceled_paint", 42);
    const start = () => guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
    const fail = (main: boolean) => guest.listeners.get("did-fail-provisional-load")!(
      {} as never, -3 as never, "ERR_ABORTED" as never, "https://example.com" as never, main as never,
    );
    start();
    clock.advance(10_000);
    assert.equal(states.at(-1)?.slowLoading, true);
    fail(false);
    assert.equal(states.at(-1)?.slowLoading, true);
    fail(true);
    assert.equal(states.at(-1)?.slowLoading, false);
    guest.listeners.get("did-start-navigation")!({ isMainFrame: false, isSameDocument: false } as never);
    guest.listeners.get("did-start-loading")!();
    clock.advance(15_000);
    assert.equal(states.at(-1)?.slowLoading, false);
    assert.equal(states.at(-1)?.unresponsive, false);

    // A canceled predecessor must not cancel a newer load that is already in progress.
    start();
    loadingMain = true;
    fail(true);
    clock.advance(10_000);
    assert.equal(states.at(-1)?.slowLoading, true);
    loadingMain = false;
    guest.listeners.get("did-stop-loading")!();
    assert.equal(states.at(-1)?.slowLoading, false);
    clock.advance(15_000);
    assert.equal(states.at(-1)?.slowLoading, false);
    await manager.destroy();
  });
  it("clears an unpainted completed main frame and a crashed renderer", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    const states: Array<{ slowLoading?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_finished_paint");
    await manager.registerWebview("tab_finished_paint", 42);
    const start = () => guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
    start();
    clock.advance(10_000);
    assert.equal(states.at(-1)?.slowLoading, true);
    guest.listeners.get("did-frame-finish-load")!({} as never, false as never);
    assert.equal(states.at(-1)?.slowLoading, true);
    guest.listeners.get("did-frame-finish-load")!({} as never, true as never);
    assert.equal(states.at(-1)?.slowLoading, false);
    start();
    clock.advance(10_000);
    assert.equal(states.at(-1)?.slowLoading, true);
    guest.listeners.get("render-process-gone")!();
    assert.equal(states.at(-1)?.slowLoading, false);
    clock.advance(15_000);
    assert.equal(states.at(-1)?.slowLoading, false);
    await manager.destroy();
  });
  it("arms the slow-load notice when loading began before guest registration", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    Object.assign(guest.webContents, { isLoadingMainFrame: () => true });
    setFromId(() => guest.webContents);
    const states: Array<{ unresponsive?: boolean; slowLoading?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_initially_loading");
    await manager.prepareWebview(guest.webContents as never);
    guest.listeners.get("did-start-loading")?.();

    clock.advance(6_000);
    await manager.registerWebview("tab_initially_loading", 42);
    clock.advance(3_999);
    assert.equal(states.at(-1)?.slowLoading, false);
    clock.advance(1);
    assert.equal(states.at(-1)?.slowLoading, true);
    assert.equal(states.at(-1)?.unresponsive, false);
    await manager.destroy();
  });
  it("clears on paint even with a slow subresource, then tracks a new main-frame navigation", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    let url = "https://example.com/one";
    Object.assign(guest.webContents, { getURL: () => url });
    setFromId(() => guest.webContents);
    const states: Array<{ slowLoading?: boolean; unresponsive?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_paint");
    await manager.prepareWebview(guest.webContents as never);
    await manager.registerWebview("tab_paint", 42);
    const start = () => guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
    const commit = () => guest.listeners.get("did-navigate")!({} as never, url as never);
    const request = () => calls(guest.webContents.send).filter(([channel]) => channel === REQUEST_PAINT_CHANNEL).at(-1)![1] as number;
    const paint = (token: number, senderFrame: unknown = guest.webContents.mainFrame) =>
      guest.ipcListeners.get(FIRST_PAINT_CHANNEL)!({ senderFrame } as never, { name: "first-contentful-paint", request: token } as never);

    start();
    commit();
    const firstRequest = request();
    clock.advance(500);
    paint(firstRequest);
    // did-stop-loading is deliberately absent: a subresource is still loading.
    clock.advance(15_000);
    assert.equal(states.at(-1)?.slowLoading, false);
    assert.equal(states.at(-1)?.unresponsive, false);

    url = "https://example.com/two";
    start();
    commit();
    const secondRequest = request();
    paint(firstRequest); // A queued report from the previous document must not clear this load.
    paint(secondRequest, {}); // Nor may a subframe report paint for the main frame.
    clock.advance(10_000);
    assert.equal(states.at(-1)?.slowLoading, true);
    assert.equal(states.at(-1)?.unresponsive, false);
    paint(secondRequest);
    assert.equal(states.at(-1)?.slowLoading, false);
    start(); // Reloading the same URL is a new document, too.
    commit();
    const reloadRequest = request();
    paint(secondRequest);
    clock.advance(10_000);
    assert.equal(states.at(-1)?.slowLoading, true);
    paint(reloadRequest);
    assert.equal(states.at(-1)?.slowLoading, false);
    await manager.destroy();
    assert.ok(calls(guest.webContents.ipc.off).some(([channel]) => channel === FIRST_PAINT_CHANNEL));
  });
  it("retains a paint received before registration and requests buffered paint", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    const states: Array<{ slowLoading?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_early_paint");
    await manager.prepareWebview(guest.webContents as never);
    guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
    guest.listeners.get("did-navigate")!({} as never, "https://example.com" as never);
    const token = calls(guest.webContents.send).filter(([channel]) => channel === REQUEST_PAINT_CHANNEL).at(-1)![1];
    guest.ipcListeners.get(FIRST_PAINT_CHANNEL)!({ senderFrame: guest.webContents.mainFrame } as never,
      { name: "first-paint", request: token } as never);
    await manager.registerWebview("tab_early_paint", 42);
    clock.advance(15_000);
    assert.equal(states.at(-1)?.slowLoading, false);
    assert.ok(calls(guest.webContents.send).some(([channel]) => channel === REQUEST_PAINT_CHANNEL));
    await manager.destroy();
  });
  it("cancels a pending paint watchdog when a guest is closed", async () => {
    const { manager, setFromId, clock } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    const states: Array<{ slowLoading?: boolean }> = [];
    manager.subscribeStateChanges((_id, state) => states.push(state));
    await manager.createTab("tab_cleanup_paint");
    await manager.registerWebview("tab_cleanup_paint", 42);
    guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
    await manager.closeTab("tab_cleanup_paint");
    const count = states.length;
    clock.advance(20_000);
    assert.equal(states.length, count);
    assert.ok(calls(guest.webContents.ipc.off).some(([channel]) => channel === FIRST_PAINT_CHANNEL));
    await manager.destroy();
  });
  // v1 :237.
  it("keeps mouse back and forward buttons inside the preview tab", async () => {
    const { manager, setFromId } = makeTestManager();
    const preview = makeListenedWebContents();
    const goBack = mock.fn();
    const goForward = mock.fn();
    const send = mock.fn();
    let canGoBack = false;
    Object.assign(preview.webContents, {
      navigationHistory: { canGoBack: () => canGoBack, canGoForward: () => true, goBack, goForward },
      getZoomFactor: () => 2,
      send,
    });
    setFromId(() => preview.webContents);
    await manager.createTab("tab_mouse_navigation");
    await manager.registerWebview("tab_mouse_navigation", 42);

    // Electron reports thumb buttons as "back"/"forward" for every frame of the guest, iframes included.
    const beforeMouse = preview.listeners.get("before-mouse-event");
    assert.ok(beforeMouse, "guest has no before-mouse-event listener");
    const press = (type: "mouseDown" | "mouseUp", button: string) => {
      const preventDefault = mock.fn();
      beforeMouse({ preventDefault } as never, { type, button, x: 10, y: 10 } as never);
      return preventDefault.mock.callCount();
    };

    // At the start of tab history the press is still swallowed, or the host app goes back instead.
    assert.equal(press("mouseDown", "back"), 1);
    assert.equal(press("mouseUp", "back"), 1);
    assert.equal(goBack.mock.callCount(), 0);

    canGoBack = true;
    assert.equal(press("mouseDown", "back"), 1);
    assert.equal(goBack.mock.callCount(), 0);
    assert.equal(press("mouseUp", "back"), 1);
    assert.equal(goBack.mock.callCount(), 1);
    assert.equal(press("mouseDown", "forward"), 1);
    assert.equal(press("mouseUp", "forward"), 1);
    assert.equal(goForward.mock.callCount(), 1);
    for (const button of ["left", "right"]) {
      assert.equal(press("mouseDown", button), 0);
      assert.equal(press("mouseUp", button), 0);
    }
    assert.equal(goBack.mock.callCount(), 1);
    assert.equal(goForward.mock.callCount(), 1);
    // The guest replays dropped presses for human input and recordings, in CSS px.
    assert.deepEqual(
      calls(send).filter(([channel]) => channel === "preview:thumb-press"),
      [
        ["preview:thumb-press", "down", 5, 5, 3],
        ["preview:thumb-press", "up", 5, 5, 3],
        ["preview:thumb-press", "down", 5, 5, 3],
        ["preview:thumb-press", "up", 5, 5, 3],
        ["preview:thumb-press", "down", 5, 5, 4],
        ["preview:thumb-press", "up", 5, 5, 4],
      ],
    );
  });

  // v1 :300, without the agent-led half (no agent-driven guest in GOAT 2 yet).
  it("turns a new-tab link into an open-link event and keeps popups native", async () => {
    const { manager, setFromId } = makeTestManager();
    const contents = makeTestPreviewWebContents(42);
    setFromId(() => contents);
    const openLinks: unknown[] = [];
    manager.subscribeOpenLinks((event) => openLinks.push(event));
    await manager.createTab("tab_1");
    await manager.registerWebview("tab_1", 42);
    const openWindow = calls(contents.setWindowOpenHandler)[0]![0] as (
      details: Partial<Electron.HandlerDetails>,
    ) => Electron.WindowOpenHandlerResponse;

    assert.deepEqual(openWindow({ url: "https://example.com/next", disposition: "foreground-tab" }), { action: "deny" });
    assert.deepEqual(openWindow({ url: "https://example.com/bg", disposition: "background-tab" }), { action: "deny" });
    assert.deepEqual(openWindow({ url: "file:///etc/passwd", disposition: "foreground-tab" }), { action: "deny" });
    assert.deepEqual(openLinks, [
      { tabId: "tab_1", url: "https://example.com/next", background: false },
      { tabId: "tab_1", url: "https://example.com/bg", background: true },
    ]);
    // A scripted popup stays a native child window with the opener (PopupLifecycle).
    const popup = openWindow({ url: "https://accounts.example.com/auth", disposition: "new-window" });
    assert.equal(popup.action, "allow");
  });

  // v1 :365, read from navStatus.
  it("reports early and subsequent load failures for the current guest", async () => {
    const { manager, setFromId } = makeTestManager();
    const makeGuest = (id: number) => {
      const listeners = new Map<string, Array<(...args: unknown[]) => void>>();
      const wc = Object.assign(makeTestPreviewWebContents(id), {
        on: (event: string, listener: (...args: unknown[]) => void) => {
          listeners.set(event, [...(listeners.get(event) ?? []), listener]);
        },
      });
      const emit = (event: string, ...args: unknown[]) => {
        for (const listener of listeners.get(event) ?? []) listener(...args);
      };
      return {
        wc,
        emit,
        fail: (url: string) => emit("did-fail-load", {}, -202, "ERR_CERT_AUTHORITY_INVALID", url, true),
      };
    };
    const initial = makeGuest(42);
    const replacement = makeGuest(43);
    const statuses: PreviewNavStatus[] = [];
    manager.subscribeStateChanges((_tabId, state) => statuses.push(state.navStatus));
    const failure = (url: string) => ({
      kind: "LoadFailed",
      url,
      title: "Example",
      code: -202,
      description: "ERR_CERT_AUTHORITY_INVALID",
    });
    await manager.createTab("tab_1");
    await manager.prepareWebview(initial.wc as never);
    await manager.prepareWebview(replacement.wc as never);
    initial.fail("https://first.local/");
    initial.emit("did-start-navigation", { isMainFrame: false, isSameDocument: false });
    initial.emit("did-start-loading");
    replacement.fail("https://second.local/");

    setFromId(() => initial.wc);
    await manager.registerWebview("tab_1", 42);
    assert.deepEqual(statuses.at(-1), failure("https://first.local/"));

    setFromId(() => replacement.wc);
    await manager.registerWebview("tab_1", 43);
    assert.deepEqual(statuses.at(-1), failure("https://second.local/"));

    // A callback queued by the old guest must not report a failure for its replacement.
    initial.fail("https://stale.local/");
    replacement.fail("https://current.local/");
    assert.deepEqual(statuses.at(-1), failure("https://current.local/"));
    assert.equal(statuses.some((status) => status.kind === "LoadFailed" && status.url === "https://stale.local/"), false);

    const retried = makeGuest(44);
    await manager.prepareWebview(retried.wc as never);
    retried.fail("https://retry.local/");
    retried.emit("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    setFromId(() => retried.wc);
    await manager.registerWebview("tab_1", 44);
    assert.equal(statuses.at(-1)?.kind, "Success");
  });

  it("tells a page that was cut off after it committed from one that never arrived", async () => {
    const { manager, setFromId } = makeTestManager();
    const listeners = new Map<string, Array<(...args: unknown[]) => void>>();
    const wc = Object.assign(makeTestPreviewWebContents(42), {
      on: (event: string, listener: (...args: unknown[]) => void) => {
        listeners.set(event, [...(listeners.get(event) ?? []), listener]);
      },
    });
    const emit = (event: string, ...args: unknown[]) => {
      for (const listener of listeners.get(event) ?? []) listener(...args);
    };
    const start = () => emit("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    const fail = (code: number) => emit("did-fail-load", {}, code, "", "https://cut.local/", true);
    const failed = (code: number) => ({ kind: "LoadFailed", url: "https://cut.local/", title: "Example", code, description: "" });
    const statuses: PreviewNavStatus[] = [];
    manager.subscribeStateChanges((_tabId, state) => statuses.push(state.navStatus));
    await manager.createTab("tab_cut");
    await manager.prepareWebview(wc as never);
    // Before the tab knows its guest, then on a tab that has it.
    start();
    emit("did-navigate");
    fail(-354);
    setFromId(() => wc);
    await manager.registerWebview("tab_cut", 42);
    assert.deepEqual(statuses.at(-1), { ...failed(-354), committed: true });
    start();
    fail(-102);
    assert.deepEqual(statuses.at(-1), failed(-102), "the earlier page does not count for the next load");
    start();
    emit("did-navigate");
    fail(-354);
    emit("did-stop-loading");
    assert.deepEqual(statuses.at(-1), { ...failed(-354), committed: true });
  });

  // GOAT 2 case for v1 Manager.ts:1008-1015: did-stop-loading follows did-fail-load without proving success.
  it("keeps a load failure through did-stop-loading until a navigation commits", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeListenedWebContents();
    setFromId(() => guest.webContents);
    const statuses: PreviewNavStatus[] = [];
    manager.subscribeStateChanges((_tabId, state) => statuses.push(state.navStatus));
    await manager.createTab("tab_fail");
    await manager.registerWebview("tab_fail", 42);
    guest.listeners.get("did-fail-load")!({} as never, -105 as never, "ERR_NAME_NOT_RESOLVED" as never, "https://nope.invalid/" as never, true as never);
    guest.listeners.get("did-stop-loading")!();
    assert.deepEqual(statuses.at(-1), {
      kind: "LoadFailed",
      url: "https://nope.invalid/",
      title: "Example",
      code: -105,
      description: "ERR_NAME_NOT_RESOLVED",
    });
    // An aborted (-3) or subframe failure is not the page's failure.
    guest.listeners.get("did-navigate")!();
    assert.deepEqual(statuses.at(-1), { kind: "Success", url: "https://example.com", title: "Example" });
    const before = statuses.length;
    guest.listeners.get("did-fail-load")!({} as never, -3 as never, "ERR_ABORTED" as never, "https://x/" as never, true as never);
    guest.listeners.get("did-fail-load")!({} as never, -105 as never, "x" as never, "https://x/" as never, false as never);
    assert.equal(statuses.length, before);
  });

  // GOAT 2 case for v1 ensureControlSession :760-929 and openDevTools :1957-1972.
  it("opens the control session with an opaque default background and hands the debugger to DevTools", async () => {
    const { manager, setFromId } = makeTestManager();
    const guest = makeListenedWebContents();
    let attached = false;
    const debuggerListeners = new Map<string, (...args: unknown[]) => void>();
    Object.assign(guest.webContents.debugger, {
      isAttached: () => attached,
      attach: mock.fn(() => {
        attached = true;
      }),
      detach: mock.fn(() => {
        attached = false;
      }),
      on: mock.fn((event: string, listener: (...args: unknown[]) => void) => debuggerListeners.set(event, listener)),
    });
    setFromId(() => guest.webContents);
    await manager.createTab("tab_control", { colorScheme: "dark" });
    await manager.registerWebview("tab_control", 42);
    await flush();
    const commands = () => calls(guest.webContents.debugger.sendCommand);
    assert.deepEqual(calls(guest.webContents.debugger.attach), [["1.3"]]);
    assert.deepEqual(commands().slice(0, 3), [
      ["Page.enable"],
      ["Emulation.setDefaultBackgroundColorOverride", { color: { r: 255, g: 255, b: 255, a: 1 } }],
      ["Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] }],
    ]);
    // Console objects are released so the debugger does not keep page objects alive.
    debuggerListeners.get("message")!({}, "Runtime.consoleAPICalled", {});
    await flush();
    assert.deepEqual(commands().at(-1), ["Runtime.releaseObjectGroup", { objectGroup: "console" }]);

    await manager.openDevTools("tab_control");
    assert.equal(attached, false);
    assert.deepEqual(calls(guest.webContents.openDevTools), [[{ mode: "detach" }]]);
    assert.equal(manager.controlSession(42), undefined);
    guest.listeners.get("devtools-closed")!();
    await flush();
    assert.equal(attached, true);
    assert.ok(manager.controlSession(42));
  });

  // GOAT 2 case: v1 refuses to take a guest's debugger while DevTools or another debugger holds it.
  it("does not open a control session while DevTools is open", async () => {
    const { manager, logs } = makeTestManager();
    const guest = Object.assign(makeTestPreviewWebContents(42), { isDevToolsOpened: () => true });
    await manager.prepareWebview(guest as never);
    assert.equal(guest.debugger.attach.mock.callCount(), 0);
    assert.match(logs.at(-1) ?? "", /Close preview DevTools before using agent browser control/u);
  });
});
