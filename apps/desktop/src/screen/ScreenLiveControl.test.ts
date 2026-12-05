import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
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

test("R2-P1-1: remote CDP click echoing async controller=human + Loading navigation + Give back within 750ms does not self-revoke or jam release", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const notedEchoes: Array<unknown> = [];
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of listeners) l(id, state);
  };
  let runtimeTabId = "";
  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId)!;
        runtimeTabId = id;
        emit(id, {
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
          controller: "agent",
          capturing: false,
          updatedAt: "2026-12-06T00:00:00.000Z",
        });
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      noteRemoteInput: (_id, echo) => {
        notedEchoes.push(echo);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({
        send: async (method, params) => {
          if (method === "Page.getLayoutMetrics") {
            return { cssVisualViewport: { clientWidth: 1024, clientHeight: 768 } };
          }
          // Simulate Electron guestPreload async microtask echoing controller="human" on CDP mousePressed.
          if (method === "Input.dispatchMouseEvent" && params?.["type"] === "mousePressed") {
            queueMicrotask(() => {
              const cur = states.get(runtimeTabId);
              if (cur) emit(runtimeTabId, { ...cur, controller: "human" });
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

  // Remote click triggers noteRemoteInput AND async microtask controller="human" echo.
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
  assert.deepEqual(notedEchoes, [{ kind: "pointer", x: 120, y: 240, button: 0 }]);

  // Clicking a link triggers navStatus: Loading while TabStore still holds controller="human" (inside 750ms window).
  const cur = states.get(runtimeTabId)!;
  emit(runtimeTabId, { ...cur, controller: "human", navStatus: { kind: "Loading", url: "https://docs.example/next", title: "Next" } });

  // Remote takeover MUST still be alive (not self-revoked, generation unchanged) and accept follow-up input.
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
  assert.equal(mouseUp.kind, "ok", "remote click + navigation echo must not self-revoke takeover");

  // Tapping "Give back" WITHIN the 750ms window (while TabStore.controller is still "human") MUST restore agent control!
  const released = await serveRequest(port, reqId(105), { op: "human_release_control", tabRef: ref }, 60_000, () => 0);
  assert.equal(released.kind, "ok");
  assert.equal((await serveRequest(port, reqId(106), { op: "status", tabRef: ref }, 60_000, () => 0)).kind, "ok");

  // A trailing navStatus: Success still carrying controller="human" from that remote echo MUST NOT flip back to human!
  emit(runtimeTabId, {
    ...states.get(runtimeTabId)!,
    controller: "human",
    navStatus: { kind: "Success", url: "https://docs.example/next", title: "Next" },
  });
  assert.equal((await serveRequest(port, reqId(107), { op: "status", tabRef: ref }, 60_000, () => 0)).kind, "ok");

  // Once the 750ms timer clears to "none", a real local desktop click STILL revokes a subsequent remote takeover.
  emit(runtimeTabId, { ...states.get(runtimeTabId)!, controller: "none" });
  assert.equal((await serveRequest(port, reqId(108), { op: "human_take_control", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  emit(runtimeTabId, { ...states.get(runtimeTabId)!, controller: "human" });
  assert.deepEqual(
    await serveRequest(port, reqId(109), { op: "human_input", tabRef: ref, event: { type: "text", text: "blocked" } }, 60_000, () => 0),
    { kind: "refused", reason: "stale_generation" },
  );

  ports.destroy();
});
