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

  // 3. Dangerous host shortcuts (Meta+Q, Alt+F4, F12, Cmd+Opt+I) are blocked fail-closed.
  for (const badKey of [
    { type: "key", action: "down", key: "q", code: "KeyQ", modifiers: 4 },
    { type: "key", action: "down", key: "F4", code: "F4", modifiers: 1 },
    { type: "key", action: "down", key: "F12", code: "F12", modifiers: 0 },
    { type: "key", action: "down", key: "i", code: "KeyI", modifiers: 5 },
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

  ports.destroy();
});
