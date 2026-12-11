import { strict as assert } from "node:assert";
import { test } from "node:test";
import { HUMAN_INPUT_CHANNEL } from "../preview/GuestProtocol.ts";
import { createGuestInput } from "../preview/Input.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-live-control";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

test("human_take_control / human_input / human_release_control: exclusive lease, agent block, shortcut guard, probe, and held-key/button release", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const cdpCalls: Array<{ readonly method: string; readonly params?: Record<string, unknown> }> = [];
  let editableAtPoint = true;
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of listeners) l(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        emit(runtimeId, {
          tabId: runtimeId,
          webContentsId: 801,
          navStatus: { kind: "Success", url, title: "Interactive App" },
          canGoBack: true,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          controller: "agent",
          capturing: false,
          updatedAt: "2026-12-06T00:00:00.000Z",
        });
        return true;
      },
      close() {
        return true;
      },
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => {
        cdpCalls.push({ method: "tabs.goBack" });
      },
      goForward: async () => {
        cdpCalls.push({ method: "tabs.goForward" });
      },
      cdp: async () => ({
        send: async (method, params) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          cdpCalls.push({ method, ...(params ? { params } : {}) });
          if (method === "Page.getLayoutMetrics") {
            return { cssVisualViewport: { clientWidth: 1280, clientHeight: 800 } };
          }
          if (method === "Page.getFrameTree") {
            return { frameTree: { frame: { id: "frame-main" } } };
          }
          if (method === "Page.createIsolatedWorld") {
            return { executionContextId: 42 };
          }
          if (method === "Runtime.evaluate") {
            return { result: { value: editableAtPoint } };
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

  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(1), { op: "open", url: "https://app.example/form" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;

  // 1. human_input BEFORE human_take_control is refused not_in_control.
  assert.deepEqual(
    await serveRequest(
      port,
      reqId(2),
      { op: "human_input", tabRef: ref, event: { type: "text", text: "nope" } },
      60_000,
      () => 0,
    ),
    { kind: "refused", reason: "not_in_control" },
  );

  // 2. human_take_control acquires takeover, returns CSS viewport, and blocks agent ops with user_in_control.
  const taken = await serveRequest(port, reqId(3), { op: "human_take_control", tabRef: ref }, 60_000, () => 0);
  assert.equal(taken.kind, "ok");
  assert.deepEqual(taken.value, { viewportWidth: 1280, viewportHeight: 800 });

  assert.deepEqual(
    await serveRequest(port, reqId(4), { op: "reload", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );
  // P0-1: agent tab.claim() must ALSO be refused user_in_control while remote takeover is active.
  assert.deepEqual(
    await serveRequest(port, reqId(40), { op: "claim", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );

  // 3. Dangerous host shortcuts (Meta+Q, Alt+F4, F12, Cmd+Opt+I, macOS Alt-composed glyphs, and code/keyCode spoofs) are blocked fail-closed.
  for (const badKey of [
    { type: "key", action: "down", key: "q", code: "KeyQ", modifiers: 4 },
    { type: "key", action: "down", key: "F4", code: "F4", modifiers: 1 },
    { type: "key", action: "down", key: "F12", code: "F12", modifiers: 0 },
    { type: "key", action: "down", key: "i", code: "KeyI", modifiers: 5 },
    // P1-3: macOS Cmd+Opt+I/J/C emit composed characters ("ˆ", "∆", "ç") and Unidentified/code spoofs.
    { type: "key", action: "down", key: "ˆ", code: "KeyI", keyCode: 73, modifiers: 5 },
    { type: "key", action: "down", key: "∆", code: "KeyJ", keyCode: 74, modifiers: 5 },
    { type: "key", action: "down", key: "Unidentified", code: "F12", keyCode: 123, modifiers: 0 },
    { type: "key", action: "down", key: "Unidentified", code: "KeyQ", keyCode: 81, modifiers: 4 },
    { type: "key", action: "down", key: "Unidentified", code: "", keyCode: 115, modifiers: 1 },
  ]) {
    assert.deepEqual(
      await serveRequest(port, reqId(5), { op: "human_input", tabRef: ref, event: badKey }, 60_000, () => 0),
      { kind: "refused", reason: "params_not_allowed" },
    );
  }

  // 4. Probe returns isolated-world boolean editable status; mouse/wheel/key/text/history dispatch cleanly.
  editableAtPoint = true;
  const probeTrue = await serveRequest(
    port,
    reqId(6),
    { op: "human_input", tabRef: ref, event: { type: "probe", x: 100, y: 200 } },
    60_000,
    () => 0,
  );
  assert.deepEqual(probeTrue, { kind: "ok", value: { editable: true } });

  editableAtPoint = false;
  const probeFalse = await serveRequest(
    port,
    reqId(7),
    { op: "human_input", tabRef: ref, event: { type: "probe", x: 10, y: 10 } },
    60_000,
    () => 0,
  );
  assert.deepEqual(probeFalse, { kind: "ok", value: { editable: false } });

  // Hold down Shift key and left mouse button without releasing them, plus insert UTF-8 CJK text.
  assert.equal(
    (
      await serveRequest(
        port,
        reqId(8),
        {
          op: "human_input",
          tabRef: ref,
          event: { type: "mouse", action: "down", x: 50, y: 60, button: "left", buttons: 1, clickCount: 1, modifiers: 0 },
        },
        60_000,
        () => 0,
      )
    ).kind,
    "ok",
  );
  assert.equal(
    (
      await serveRequest(
        port,
        reqId(9),
        {
          op: "human_input",
          tabRef: ref,
          event: { type: "key", action: "down", key: "Shift", code: "ShiftLeft", keyCode: 16, modifiers: 8 },
        },
        60_000,
        () => 0,
      )
    ).kind,
    "ok",
  );
  assert.equal(
    (
      await serveRequest(
        port,
        reqId(10),
        { op: "human_input", tabRef: ref, event: { type: "text", text: "안녕하세요" } },
        60_000,
        () => 0,
      )
    ).kind,
    "ok",
  );
  assert.ok(cdpCalls.some((c) => c.method === "Input.insertText" && c.params?.["text"] === "안녕하세요"));

  // 5. human_release_control releases held Shift + left mouse button and restores agent control.
  cdpCalls.length = 0;
  const released = await serveRequest(port, reqId(11), { op: "human_release_control", tabRef: ref }, 60_000, () => 0);
  assert.equal(released.kind, "ok");
  assert.ok(
    cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "ShiftLeft"),
    "release must synthesize keyUp for held keys",
  );
  assert.ok(
    cdpCalls.some((c) => c.method === "Input.dispatchMouseEvent" && c.params?.["type"] === "mouseReleased" && c.params?.["button"] === "left"),
    "release must synthesize mouseReleased for held buttons",
  );

  // Subsequent human_input is refused again; agent ops succeed again.
  assert.deepEqual(
    await serveRequest(
      port,
      reqId(12),
      { op: "human_input", tabRef: ref, event: { type: "text", text: "after" } },
      60_000,
      () => 0,
    ),
    { kind: "refused", reason: "not_in_control" },
  );

  // P0-3a: Local desktop user taking control while remote holds takeover revokes remote, bumps generation, and releases held input.
  assert.equal((await serveRequest(port, reqId(13), { op: "human_take_control", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.equal(
    (
      await serveRequest(
        port,
        reqId(14),
        { op: "human_input", tabRef: ref, event: { type: "key", action: "down", key: "Control", code: "ControlLeft", modifiers: 2 } },
        60_000,
        () => 0,
      )
    ).kind,
    "ok",
  );
  cdpCalls.length = 0;
  const currentState = states.get(ref.tabId)!;
  emit(ref.tabId, { ...currentState, controller: "human" });
  // Allow async local-takeover held-key cleanup to settle.
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(
    cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "ControlLeft"),
    "local desktop takeover must release held remote keys",
  );
  // Stale remote ref is now rejected, and fresh generation is refused user_in_control (cannot hijack local user).
  assert.equal(
    (await serveRequest(port, reqId(15), { op: "human_input", tabRef: ref, event: { type: "text", text: "stale" } }, 60_000, () => 0)).kind,
    "refused",
  );
  const nextGenRef = { ...ref, generation: ref.generation + 1 };
  assert.deepEqual(
    await serveRequest(port, reqId(16), { op: "human_take_control", tabRef: nextGenRef }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );
  // Even after live desktop indicator goes idle ("none"), sticky local human ownership still refuses remote takeover AND live_frame.
  emit(ref.tabId, { ...currentState, controller: "none" });
  assert.deepEqual(
    await serveRequest(port, reqId(17), { op: "human_take_control", tabRef: nextGenRef }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(18), { op: "live_frame", tabRef: nextGenRef, allowHumanOwner: true }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );

  // P1-2: Re-claim by agent, re-take remote control, hold a key, then dispose port (ScreenRelay WS drop) -> held key released & agent restored.
  assert.equal((await serveRequest(port, reqId(19), { op: "claim", tabRef: nextGenRef }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(20), { op: "human_take_control", tabRef: nextGenRef }, 60_000, () => 0)).kind, "ok");
  assert.equal(
    (
      await serveRequest(
        port,
        reqId(21),
        { op: "human_input", tabRef: nextGenRef, event: { type: "key", action: "down", key: "Alt", code: "AltLeft", modifiers: 1 } },
        60_000,
        () => 0,
      )
    ).kind,
    "ok",
  );
  cdpCalls.length = 0;
  port.dispose();
  await new Promise((r) => setTimeout(r, 10));
  assert.ok(
    cdpCalls.some((c) => c.method === "Input.dispatchKeyEvent" && c.params?.["type"] === "keyUp" && c.params?.["code"] === "AltLeft"),
    "port.dispose() must release held remote keys",
  );
  // A fresh port after ScreenRelay reconnect sees tab restored to agent ownership (not stuck in human).
  const reconnectedPort = ports.portFor(THREAD);
  assert.equal((await serveRequest(reconnectedPort, reqId(22), { op: "status", tabRef: nextGenRef }, 60_000, () => 0)).kind, "ok");

  ports.destroy();
});

test("R2-P1-1: end-to-end GuestInput + TabStore absorbs async remote CDP echoes while real local clicks during in-flight remote input immediately revoke takeover", async () => {
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const input = createGuestInput({ port: kit.port, store });
  const guest = makeListenedWebContents(901);
  kit.setFromId(() => guest.webContents);

  let runtimeTabId = "";
  let detachInput: () => void = () => undefined;
  let releasePendingMove: () => void = () => undefined;
  let moveStartedResolve: () => void = () => undefined;
  const moveStarted = new Promise<void>((resolve) => {
    moveStartedResolve = resolve;
  });

  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId)!;
        runtimeTabId = id;
        const initial: DesktopPreviewTabState = {
          tabId: id,
          webContentsId: 901,
          navStatus: { kind: "Success", url, title: "Docs" },
          canGoBack: false,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          controller: "none",
          capturing: false,
          updatedAt: store.nowIso(),
        };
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
          if (method === "Page.getLayoutMetrics") {
            return { cssVisualViewport: { clientWidth: 1024, clientHeight: 768 } };
          }
          // Simulate a slow page taking 400ms to process remote mousePressed before CDP replies,
          // and guestPreload firing async HUMAN_INPUT_CHANNEL IPC 30ms later.
          if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mousePressed") {
            kit.clock.advance(400);
            const x = Number(params["x"]);
            const y = Number(params["y"]);
            queueMicrotask(() => {
              kit.clock.advance(30);
              const handler = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
              handler?.({} as never, { kind: "pointer", x, y, button: 0 } as never);
            });
          }
          // Pause an in-flight mouseMoved so we can inject a real local click mid-dispatch.
          if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mouseMoved") {
            moveStartedResolve();
            await new Promise<void>((resolve) => {
              releasePendingMove = resolve;
            });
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

  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(101), { op: "open", url: "https://docs.example/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;

  assert.equal((await serveRequest(port, reqId(102), { op: "human_take_control", tabRef: ref }, 60_000, () => 0)).kind, "ok");

  // 1. Slow remote click (>400ms in flight + 30ms async IPC) is absorbed by Input.ts: TabStore
  // NEVER flips controller="human", Loading nav doesn't self-revoke, and Give back restores agent.
  const clicked = await serveRequest(
    port,
    reqId(103),
    {
      op: "human_input",
      tabRef: ref,
      event: { type: "mouse", action: "down", x: 120, y: 240, button: "left", buttons: 1, clickCount: 1, modifiers: 0 },
    },
    60_000,
    () => 0,
  );
  assert.equal(clicked.kind, "ok");
  await Promise.resolve();
  assert.equal(store.get().get(runtimeTabId)?.controller, "none");

  const cur = store.get().get(runtimeTabId)!;
  const loading: DesktopPreviewTabState = {
    ...cur,
    navStatus: { kind: "Loading", url: "https://docs.example/next", title: "Next" },
  };
  store.set(runtimeTabId, loading);
  store.emitIfCurrent(runtimeTabId, loading);

  const mouseUp = await serveRequest(
    port,
    reqId(104),
    {
      op: "human_input",
      tabRef: ref,
      event: { type: "mouse", action: "up", x: 120, y: 240, button: "left", buttons: 0, clickCount: 1, modifiers: 0 },
    },
    60_000,
    () => 0,
  );
  assert.equal(mouseUp.kind, "ok", "remote click + navigation must not self-revoke takeover");

  // Tapping "Give back" immediately restores agent control.
  const released = await serveRequest(port, reqId(105), { op: "human_release_control", tabRef: ref }, 60_000, () => 0);
  assert.equal(released.kind, "ok");
  assert.equal((await serveRequest(port, reqId(106), { op: "status", tabRef: ref }, 60_000, () => 0)).kind, "ok");

  // 2. P1-1 regression: a REAL local desktop click arriving DURING an in-flight remote mouseMoved
  // MUST immediately flip TabStore to "human", revoke remote takeover, bump generation, and refuse
  // both further remote input AND re-taking control while the local desktop user is active!
  assert.equal((await serveRequest(port, reqId(107), { op: "human_take_control", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  const inFlightMove = serveRequest(
    port,
    reqId(108),
    {
      op: "human_input",
      tabRef: ref,
      event: { type: "mouse", action: "move", x: 200, y: 200, button: "none", buttons: 0, clickCount: 0, modifiers: 0 },
    },
    60_000,
    () => 0,
  );
  await moveStarted;

  // Local desktop user clicks at (500, 300) WHILE remote mouseMoved is still in flight!
  const humanInput = guest.ipcListeners.get(HUMAN_INPUT_CHANNEL);
  assert.ok(humanInput);
  humanInput({} as never, { kind: "pointer", x: 500, y: 300, button: 0 } as never);
  assert.equal(store.get().get(runtimeTabId)?.controller, "human");

  releasePendingMove();
  await inFlightMove;

  // Old ref is stale (generation bumped), and fresh generation refuses remote takeover (user_in_control).
  assert.deepEqual(
    await serveRequest(port, reqId(109), { op: "human_input", tabRef: ref, event: { type: "text", text: "blocked" } }, 60_000, () => 0),
    { kind: "refused", reason: "stale_generation" },
  );
  const nextGenRef = { ...ref, generation: ref.generation + 1 };
  assert.deepEqual(
    await serveRequest(port, reqId(110), { op: "human_take_control", tabRef: nextGenRef }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );

  detachInput();
  ports.destroy();
});

test("human_navigate navigates in-place without releasing remote takeover or hijacking local desktop user", async () => {
  const navigated: Array<{ tabId: string; url: string }> = [];
  const reloads: Array<{ tabId: string; ignoreCache: boolean }> = [];
  const cdpMethods: string[] = [];
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let activeRuntimeTabId = "";
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of listeners) l(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    tabs: {
      state: (tabId) => states.get(tabId) ?? null,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      navigate: async (tabId, url) => {
        navigated.push({ tabId, url });
      },
      reload: async (tabId, ignoreCache) => {
        reloads.push({ tabId, ignoreCache });
      },
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({
        send: async (method: string) => {
          cdpMethods.push(method);
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "Page.getLayoutMetrics") {
            return { cssVisualViewport: { clientWidth: 1280, clientHeight: 800 } };
          }
          return {};
        },
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      }),
      observeSources: async () => "unavailable",
    },
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        activeRuntimeTabId = runtimeId;
        emit(runtimeId, {
          tabId: runtimeId,
          webContentsId: 901,
          controller: "agent",
          navStatus: { kind: "Success", url, title: "Init" },
          canGoBack: false,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          capturing: false,
          updatedAt: "2026-12-10T00:00:00.000Z",
        });
        return true;
      },
      close: () => true,
    },
  });
  const port = ports.portFor(THREAD);
  const openOutcome = await serveRequest(
    port,
    reqId(201),
    { op: "open", url: "https://example.com" },
    60_000,
    () => 0,
  );
  assert.equal(openOutcome.kind, "ok");
  const tabRef = openOutcome.tabRef!;

  // Take remote human control, then call human_navigate -> navigates in-place while keeping control!
  assert.equal(
    (await serveRequest(port, reqId(202), { op: "human_take_control", tabRef }, 60_000, () => 0)).kind,
    "ok",
  );
  const navOutcome = await serveRequest(
    port,
    reqId(203),
    { op: "human_navigate", tabRef, url: "https://docs.rs/tokio" },
    60_000,
    () => 0,
  );
  assert.equal(navOutcome.kind, "ok");
  assert.deepEqual(navigated, [{ tabId: activeRuntimeTabId, url: "https://docs.rs/tokio" }]);

  // Remote takeover is still active: human_input still succeeds after human_navigate!
  const reloadOutcome = await serveRequest(
    port,
    reqId(204),
    { op: "human_input", tabRef, event: { type: "reload" } },
    60_000,
    () => 0,
  );
  assert.equal(reloadOutcome.kind, "ok");
  // The live-view reload goes to the guest's own reload: a CDP Page.reload on a <webview> guest reloads the window.
  assert.deepEqual(reloads, [{ tabId: activeRuntimeTabId, ignoreCache: false }]);
  assert.ok(!cdpMethods.includes("Page.reload"));

  // Local desktop user taking control blocks human_navigate fail-closed (never hijacks local user).
  const current = states.get(activeRuntimeTabId)!;
  emit(activeRuntimeTabId, { ...current, controller: "human" });
  const bumpedRef = { ...tabRef, generation: tabRef.generation + 1 };
  const refusedOutcome = await serveRequest(
    port,
    reqId(205),
    { op: "human_navigate", tabRef: bumpedRef, url: "https://example.org" },
    60_000,
    () => 0,
  );
  assert.deepEqual(refusedOutcome, { kind: "refused", reason: "user_in_control" });
  ports.destroy();
});

test("human_navigate updates authorizedLoopbackOrigin and inFlightAgentNavOrigin for localhost and clears them when leaving localhost", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  let activeRuntimeTabId = "";
  const navSnapshots: Array<{ url: string; allowed: string | null; explicit: boolean }> = [];
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of listeners) l(id, state);
  };
  let portsRef: ReturnType<typeof createAutomationPorts> | null = null;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    tabs: {
      state: (tabId) => states.get(tabId) ?? null,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      navigate: async (tabId, url) => {
        navSnapshots.push({
          url,
          allowed: portsRef?.authorizedLoopbackOrigin(tabId) ?? null,
          explicit: portsRef?.isExplicitAgentLoopbackNav(tabId, url) ?? false,
        });
      },
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({
        send: async (method: string) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "Page.getLayoutMetrics") {
            return { cssVisualViewport: { clientWidth: 1280, clientHeight: 800 } };
          }
          return {};
        },
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      }),
      observeSources: async () => "unavailable",
    },
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        activeRuntimeTabId = runtimeId;
        emit(runtimeId, {
          tabId: runtimeId,
          webContentsId: 902,
          controller: "agent",
          navStatus: { kind: "Success", url, title: "Init" },
          canGoBack: false,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          capturing: false,
          updatedAt: "2026-12-10T00:00:00.000Z",
        });
        return true;
      },
      close: () => true,
    },
  });
  portsRef = ports;
  const port = ports.portFor(THREAD);
  const openOutcome = await serveRequest(port, reqId(301), { op: "open", url: "https://example.com" }, 60_000, () => 0);
  assert.equal(openOutcome.kind, "ok");
  const tabRef = openOutcome.tabRef!;
  assert.equal(ports.authorizedLoopbackOrigin(activeRuntimeTabId), null);

  // Navigate existing external tab to localhost:3000 -> loopback origin authorized during & after nav, in-flight cleared after.
  const toLocal = await serveRequest(
    port,
    reqId(302),
    { op: "human_navigate", tabRef, url: "http://localhost:3000/app" },
    60_000,
    () => 0,
  );
  assert.equal(toLocal.kind, "ok");
  assert.deepEqual(navSnapshots[0], {
    url: "http://localhost:3000/app",
    allowed: "http://localhost:3000",
    explicit: true,
  });
  assert.equal(ports.authorizedLoopbackOrigin(activeRuntimeTabId), "http://localhost:3000");
  assert.equal(ports.isExplicitAgentLoopbackNav(activeRuntimeTabId, "http://localhost:3000/app"), false);

  // Navigate away from localhost to external URL -> authorizedLoopbackOrigin is cleared BEFORE tabs.navigate runs.
  const toExternal = await serveRequest(
    port,
    reqId(303),
    { op: "human_navigate", tabRef, url: "https://docs.example.com/" },
    60_000,
    () => 0,
  );
  assert.equal(toExternal.kind, "ok");
  assert.deepEqual(navSnapshots[1], {
    url: "https://docs.example.com/",
    allowed: null,
    explicit: false,
  });
  assert.equal(ports.authorizedLoopbackOrigin(activeRuntimeTabId), null);
  ports.destroy();
});
