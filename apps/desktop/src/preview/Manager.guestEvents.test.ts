// Ports of the slice-1 cases of GOAT v1 apps/desktop/src/preview/Manager.guestEvents.test.ts @ 916b5ccc1b2 on
// node:test. v1's load-failure cases read the server relay's lines; here they read the published navStatus (no
// relay in GOAT 2 yet), which is what the browser tab shows.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { FIRST_PAINT_CHANNEL } from "./GuestProtocol.ts";
import { calls, flush, makeListenedWebContents, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

async function watchGuest(tabId: string, overrides: Partial<ReturnType<typeof makeTestPreviewWebContents>> = {}) {
  const { manager, setFromId, clock } = makeTestManager();
  const guest = makeListenedWebContents();
  Object.assign(guest.webContents, overrides);
  setFromId(() => guest.webContents);
  const states: Array<{ slowLoading?: boolean; unresponsive?: boolean }> = [];
  manager.subscribeStateChanges((_id, state) => states.push(state));
  await manager.createTab(tabId);
  const start = () => guest.listeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false } as never);
  return { manager, guest, states, clock, start };
}

describe("PreviewManager guest events", () => {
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
  it("clears canceled provisional navigation and ignores iframe-only loads", async () => {
    let loadingMain = false;
    const { manager, guest, clock, states, start } = await watchGuest("tab_canceled_paint", { isLoadingMainFrame: () => loadingMain });
    await manager.registerWebview("tab_canceled_paint", 42);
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
  it("cancels a pending paint watchdog when a guest is closed", async () => {
    const { manager, guest, clock, states, start } = await watchGuest("tab_cleanup_paint");
    await manager.registerWebview("tab_cleanup_paint", 42);
    start();
    await manager.closeTab("tab_cleanup_paint");
    const count = states.length;
    clock.advance(20_000);
    assert.equal(states.length, count);
    assert.ok(calls(guest.webContents.ipc.off).some(([channel]) => channel === FIRST_PAINT_CHANNEL));
    await manager.destroy();
  });

  // GOAT 2 case for v1 ensureControlSession :760-929 and openDevTools :1957-1972.
  it("releases console objects and hands the debugger to DevTools and back", async () => {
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
});
