// Live remote human control: exclusive lease, dangerous shortcut guard, held-input cleanup, local-takeover revocation, loopback auth.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { HUMAN_INPUT_CHANNEL } from "../preview/GuestProtocol.ts";
import { createGuestInput } from "../preview/Input.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { readyCdpStub, state } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-live-control";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
const relay = (port: Parameters<typeof serveRequest>[0]) => (n: number, request: Record<string, unknown>) =>
  serveRequest(port, reqId(n), request, 60_000, () => 0);

function liveTab(webContentsId: number, overrides: Partial<AutomationTabSource>) {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, next: DesktopPreviewTabState) => {
    states.set(id, next);
    for (const l of listeners) l(id, next);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        emit(runtimeId, state(runtimeId, { webContentsId, controller: "agent", canGoBack: true, navStatus: { kind: "Success", url, title: "Interactive App" } }));
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => ({
        ...readyCdpStub(),
        send: async (method) => (method === "Page.getLayoutMetrics" ? { cssVisualViewport: { clientWidth: 1280, clientHeight: 800 } } : readyCdpStub().send(method)),
      }),
      ...overrides,
    },
  });
  const port = ports.portFor(THREAD);
  return { states, emit, ports, port, send: relay(port) };
}

test("human_take_control / human_input / human_release_control: exclusive lease, shortcut guard, held-key release, local takeover & disconnect cleanup", async () => {
  const cdpCalls: Array<{ readonly method: string; readonly params?: Record<string, unknown> }> = [];
  const { states, emit, ports, port, send } = liveTab(801, {
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method, params) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        cdpCalls.push({ method, ...(params ? { params } : {}) });
        if (method === "Page.getLayoutMetrics") return { cssVisualViewport: { clientWidth: 1280, clientHeight: 800 } };
        return {};
      },
    }),
  });
  const opened = await send(1, { op: "open", url: "https://app.example/form" });
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;

  assert.deepEqual(await send(2, { op: "human_input", tabRef: ref, event: { type: "text", text: "nope" } }), { kind: "refused", reason: "not_in_control" });
  assert.equal((await send(3, { op: "human_take_control", tabRef: ref })).kind, "ok");
  assert.deepEqual(await send(4, { op: "reload", tabRef: ref }), { kind: "refused", reason: "user_in_control" });
  assert.deepEqual(await send(40, { op: "claim", tabRef: ref }), { kind: "refused", reason: "user_in_control" });

  // Dangerous host shortcuts (Meta+Q, Alt+F4, F12, Cmd+Opt+I, macOS Alt-composed glyphs, code/keyCode spoofs) fail closed.
  for (const badKey of [
    { type: "key", action: "down", key: "q", code: "KeyQ", modifiers: 4 },
    { type: "key", action: "down", key: "F4", code: "F4", modifiers: 1 },
    { type: "key", action: "down", key: "F12", code: "F12", modifiers: 0 },
    { type: "key", action: "down", key: "i", code: "KeyI", modifiers: 5 },
    { type: "key", action: "down", key: "ˆ", code: "KeyI", keyCode: 73, modifiers: 5 },
    { type: "key", action: "down", key: "Unidentified", code: "F12", keyCode: 123, modifiers: 0 },
    { type: "key", action: "down", key: "Unidentified", code: "", keyCode: 115, modifiers: 1 },
  ]) {
    assert.deepEqual(await send(5, { op: "human_input", tabRef: ref, event: badKey }), { kind: "refused", reason: "params_not_allowed" });
  }

  // Held button & key are released on human_release_control.
  assert.equal((await send(8, { op: "human_input", tabRef: ref, event: { type: "mouse", action: "down", x: 50, y: 60, button: "left", buttons: 1, clickCount: 1, modifiers: 0 } })).kind, "ok");
  assert.equal((await send(9, { op: "human_input", tabRef: ref, event: { type: "key", action: "down", key: "Shift", code: "ShiftLeft", keyCode: 16, modifiers: 8 } })).kind, "ok");
  cdpCalls.length = 0;
  assert.equal((await send(11, { op: "human_release_control", tabRef: ref })).kind, "ok");
  assert.ok(cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "ShiftLeft"));
  assert.ok(cdpCalls.some((c) => c.method === "Input.dispatchMouseEvent" && c.params?.["type"] === "mouseReleased" && c.params?.["button"] === "left"));

  // Local desktop takeover revokes remote, bumps generation, releases held keys, and stays sticky until agent re-claims.
  assert.equal((await send(13, { op: "human_take_control", tabRef: ref })).kind, "ok");
  assert.equal((await send(14, { op: "human_input", tabRef: ref, event: { type: "key", action: "down", key: "Control", code: "ControlLeft", modifiers: 2 } })).kind, "ok");
  cdpCalls.length = 0;
  const currentState = states.get(ref.tabId)!;
  emit(ref.tabId, { ...currentState, controller: "human" });
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "ControlLeft"));
  const nextGenRef = { ...ref, generation: ref.generation + 1 };
  assert.deepEqual(await send(16, { op: "human_take_control", tabRef: nextGenRef }), { kind: "refused", reason: "user_in_control" });
  emit(ref.tabId, { ...currentState, controller: "none" });
  assert.deepEqual(await send(17, { op: "human_take_control", tabRef: nextGenRef }), { kind: "refused", reason: "user_in_control" });
  assert.deepEqual(await send(18, { op: "live_frame", tabRef: nextGenRef, allowHumanOwner: true }), { kind: "refused", reason: "user_in_control" });

  // Disposing port (relay drop) releases held remote keys and restores agent ownership.
  assert.equal((await send(19, { op: "claim", tabRef: nextGenRef })).kind, "ok");
  assert.equal((await send(20, { op: "human_take_control", tabRef: nextGenRef })).kind, "ok");
  assert.equal((await send(21, { op: "human_input", tabRef: nextGenRef, event: { type: "key", action: "down", key: "Alt", code: "AltLeft", modifiers: 1 } })).kind, "ok");
  cdpCalls.length = 0;
  port.dispose();
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "AltLeft"));
  const reconnectedPort = ports.portFor(THREAD);
  assert.equal((await serveRequest(reconnectedPort, reqId(22), { op: "status", tabRef: nextGenRef }, 60_000, () => 0)).kind, "ok");
  ports.destroy();
});

test("R2-P1-1: GuestInput + TabStore absorbs async remote CDP echoes while real local clicks mid-dispatch immediately revoke takeover", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const input = createGuestInput({ port: kit.port, store });
  const guest = makeListenedWebContents(901);
  kit.setFromId(() => guest.webContents);

  let runtimeTabId = "";
  let detachInput: () => void = () => undefined;
  let releasePendingMove: () => void = () => undefined;
  let moveStartedResolve: () => void = () => undefined;
  const moveStarted = new Promise<void>((resolve) => { moveStartedResolve = resolve; });

  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId)!;
        runtimeTabId = id;
        const initial = state(id, { webContentsId: 901, navStatus: { kind: "Success", url, title: "Docs" }, updatedAt: store.nowIso() });
        store.set(id, initial);
        detachInput = input.attach(id, guest.webContents as unknown as Electron.WebContents);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      noteRemoteInput: (id, echo) => input.noteRemoteInput(id, echo),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({
        send: async (method, params) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "Page.getLayoutMetrics") return { cssVisualViewport: { clientWidth: 1024, clientHeight: 768 } };
          if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mousePressed") {
            kit.clock.advance(400);
            const x = Number(params["x"]), y = Number(params["y"]);
            queueMicrotask(() => {
              kit.clock.advance(30);
              guest.ipcListeners.get(HUMAN_INPUT_CHANNEL)?.({} as never, { kind: "pointer", x, y, button: 0 } as never);
            });
          }
          if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mouseMoved") {
            moveStartedResolve();
            await new Promise<void>((resolve) => { releasePendingMove = resolve; });
          }
          return {};
        },
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      }),
      observeSources: async () => "unavailable",
    },
  });

  const send = relay(ports.portFor(THREAD));
  const opened = await send(101, { op: "open", url: "https://docs.example/" });
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;
  assert.equal((await send(102, { op: "human_take_control", tabRef: ref })).kind, "ok");

  // Slow remote click echo is absorbed without flipping TabStore to human.
  assert.equal((await send(103, { op: "human_input", tabRef: ref, event: { type: "mouse", action: "down", x: 120, y: 240, button: "left", buttons: 1, clickCount: 1, modifiers: 0 } })).kind, "ok");
  await Promise.resolve();
  assert.equal(store.get().get(runtimeTabId)?.controller, "none");
  assert.equal((await send(104, { op: "human_input", tabRef: ref, event: { type: "mouse", action: "up", x: 120, y: 240, button: "left", buttons: 0, clickCount: 1, modifiers: 0 } })).kind, "ok");
  assert.equal((await send(105, { op: "human_release_control", tabRef: ref })).kind, "ok");

  // Real local click arriving during in-flight remote mouseMoved revokes takeover immediately.
  assert.equal((await send(107, { op: "human_take_control", tabRef: ref })).kind, "ok");
  const inFlightMove = send(108, { op: "human_input", tabRef: ref, event: { type: "mouse", action: "move", x: 200, y: 200, button: "none", buttons: 0, clickCount: 0, modifiers: 0 } });
  await moveStarted;
  guest.ipcListeners.get(HUMAN_INPUT_CHANNEL)?.({} as never, { kind: "pointer", x: 500, y: 300, button: 0 } as never);
  assert.equal(store.get().get(runtimeTabId)?.controller, "human");
  releasePendingMove();
  await inFlightMove;
  assert.deepEqual(await send(109, { op: "human_input", tabRef: ref, event: { type: "text", text: "blocked" } }), { kind: "refused", reason: "stale_generation" });
  assert.deepEqual(await send(110, { op: "human_take_control", tabRef: { ...ref, generation: ref.generation + 1 } }), { kind: "refused", reason: "user_in_control" });
  detachInput();
  ports.destroy();
});

test("human_navigate updates authorizedLoopbackOrigin and clears it before leaving localhost", async () => {
  const navSnapshots: Array<{ url: string; allowed: string | null; explicit: boolean }> = [];
  let portsRef: ReturnType<typeof createAutomationPorts> | null = null;
  const { ports, send } = liveTab(902, {
    navigate: async (tabId, url) => {
      navSnapshots.push({ url, allowed: portsRef?.authorizedLoopbackOrigin(tabId) ?? null, explicit: portsRef?.isExplicitAgentLoopbackNav(tabId, url) ?? false });
    },
  });
  portsRef = ports;
  const opened = await send(301, { op: "open", url: "https://example.com" });
  assert.equal(opened.kind, "ok");
  const tabRef = opened.tabRef!;
  assert.equal(ports.authorizedLoopbackOrigin(tabRef.tabId), null);
  assert.equal((await send(302, { op: "human_navigate", tabRef, url: "http://localhost:3000/app" })).kind, "ok");
  assert.deepEqual(navSnapshots[0], { url: "http://localhost:3000/app", allowed: "http://localhost:3000", explicit: true });
  assert.equal(ports.authorizedLoopbackOrigin(tabRef.tabId), "http://localhost:3000");
  assert.equal(ports.isExplicitAgentLoopbackNav(tabRef.tabId, "http://localhost:3000/app"), false);

  assert.equal((await send(303, { op: "human_navigate", tabRef, url: "https://docs.example.com/" })).kind, "ok");
  assert.deepEqual(navSnapshots[1], { url: "https://docs.example.com/", allowed: null, explicit: false });
  assert.equal(ports.authorizedLoopbackOrigin(tabRef.tabId), null);
  ports.destroy();
});
