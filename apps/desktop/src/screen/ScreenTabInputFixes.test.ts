import assert from "node:assert/strict";
import { test } from "node:test";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef, type AutomationPort } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub, state } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { makeListenedWebContents, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-w1";
const reqId = (n: number) => `${EPOCH}.w1:${n}`;

function inputPorts(
  store: ReturnType<typeof createTabStore>,
  webContentsId: number,
  overrides: Partial<AutomationTabSource>,
  attach?: (id: string) => void,
) {
  return createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `input-${webContentsId}`,
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId)!;
        const initial = state(id, { webContentsId, navStatus: { kind: "Success", url, title: "Test Page" } });
        store.set(id, initial);
        attach?.(id);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => readyCdpStub(),
      ...overrides,
    },
  });
}

function action(port: AutomationPort, tabRef: AgentTabRef, n: number, op: string, args: Record<string, unknown>, deadline = 60_000, now = () => 0) {
  return serveExtendedTabOp({
    port, tabRef, op, id: reqId(n), request: { op, tabRef, ...args },
    deadline, now, maxReplyBytes: 65_536,
  });
}

test("HTML5 drag: slow/failing probeDraggable never poisons unknown-effect latch, and dispatchDragEvent failure propagates as unknown", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let failDragEvent = false;
  let probeCalls = 0;
  let evaluateCalls = 0;
  let probeReturn: { readonly draggable: boolean; readonly text: string } | "unavailable" = "unavailable";

  const ports = inputPorts(store, 709, {
    evaluateExpression: async () => {
      evaluateCalls += 1;
      return "expired";
    },
    probeDraggableAtPoint: async () => {
      probeCalls += 1;
      return probeReturn;
    },
    cdp: async () => ({
      ...readyCdpStub(),
      send: async (method) => {
        if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
        if ((method === "Input.dispatchDragEvent" || method === "Runtime.evaluate") && failDragEvent) {
          throw new Error("drag dispatch lost channel");
        }
        return {};
      },
    }),
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(40), url: "https://board.example.test/" })) as AgentTabRef;

  // 1. Slow/unavailable probeDraggable NEVER calls evaluateExpression and NEVER poisons pointer drag.
  const normalDrag = await action(port, ref, 41, "drag", { from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 110, y: 10 } } });
  assert.equal(normalDrag.kind, "ok", "pointer drag must succeed even when draggable probe returns unavailable");
  assert.equal(probeCalls, 1);
  assert.equal(evaluateCalls, 0, "draggable detection must NEVER invoke mutating port.evaluate");

  // 2. When draggable=true is detected and Input.dispatchDragEvent throws, outcome MUST propagate as unknown (never swallowed).
  probeReturn = { draggable: true, text: "Kanban Card" };
  failDragEvent = true;
  const failedDrag = await action(port, ref, 42, "drag", { from: { kind: "point", point: { x: 10, y: 10 } }, to: { kind: "point", point: { x: 110, y: 10 } } });
  assert.equal(failedDrag.kind, "unknown", "failed Input.dispatchDragEvent must propagate as unknown, never ok");

  ports.destroy();
});

test("BR-UNKNOWN-01: per-tab unknown-effect latch blocks new mutating requestIds until observe() or actionProbe() read-back", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let failNextNavigate = true;
  const ports = inputPorts(store, 777, {
    navigate: async () => {
      if (failNextNavigate) {
        failNextNavigate = false;
        throw new Error("lost channel mid-navigation");
      }
    },
    observeSources: async () => ({
      title: "After Nav",
      snapshot: { documents: [], strings: [] },
      ax: [],
      frameTree: { frame: { id: "root", url: "https://example.com/" } },
      cookies: [],
    }),
  });
  const port = ports.portFor(THREAD);
  const opened = await port.openAgentTab({ requestId: reqId(100), url: "https://example.com/" });
  assert.ok("tabId" in opened);
  const ref = opened as AgentTabRef;

  // 1. Mutating navigate throws -> settles as unknown AND latches the tab.
  const first = await port.navigate(reqId(101), ref, "https://example.com/submit");
  assert.equal(first.kind, "unknown");

  // 2. A brand-new requestId trying to replay a mutating action is refused before touching the page.
  const replay = await port.navigate(reqId(102), ref, "https://example.com/submit");
  assert.equal(replay.kind, "refused");
  assert.equal(replay.reason, "unavailable");

  // 3. Read-back via observe() succeeds and clears the unknown-effect latch.
  const observed = await port.observe(ref);
  assert.equal("kind" in observed, false);
  const afterObserve = await port.navigate(reqId(103), ref, "https://example.com/confirmed");
  assert.equal(afterObserve.kind, "dispatched");

  ports.destroy();
});

test("BD-209-R1: clicking a confirm()/prompt() trigger settles in <=1.5s with redacted pendingDialog and skips post-click DOM probe", async () => {
  const { createTabLife } = await import("../preview/TabLife.ts");
  const kit = makeTestPort("darwin");
  const store = createTabStore(kit.port);
  const guest = makeListenedWebContents(811);
  Object.assign(guest.webContents, {
    getURL: () => "https://dialog.example.test/checkout",
    getTitle: () => "Checkout",
    removeAllListeners: () => undefined,
  });
  kit.setFromId((id) => (id === 811 ? (guest.webContents as unknown as Electron.WebContents) : undefined));

  let runtimeTabId = "";
  const life = createTabLife({
    port: kit.port,
    store,
    control: {
      attachGuestLifecycle: () => () => undefined,
      restoreControlSession: async () => undefined,
      detachControlSession: async () => undefined,
      leaveBusyPage: async () => undefined,
      resumeIfFrozen: async () => undefined,
      applyColorScheme: async () => undefined,
      openDevTools: async () => undefined,
      ensureControlSession: async () => undefined,
    } as never,
    input: { attach: () => () => undefined, syncMenuShortcuts: () => undefined } as never,
    screencast: {
      keepFrameCaptureWebContentsUnthrottled: async () => undefined,
      restoreRecordingCursor: () => undefined,
      withIdleSession: async (_id: string, fn: () => unknown) => fn(),
    } as never,
    mainWindow: () => undefined,
    isAgentTab: (id) => id === runtimeTabId,
  });

  const dialogCallbacks: Array<[boolean, string]> = [];
  let releaseBlockedClick: (() => void) | null = null;
  let probeElementCallsWhileDialogOpen = 0;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-bd209-r1",
    renderer: {
      open({ threadKey, tabId }) {
        runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        void life.createTab(runtimeTabId).then(() => life.registerWebview(runtimeTabId, 811));
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      answerJavaScriptDialog: (id, ans) => life.answerJavaScriptDialog(id, ans),
      hasOpenDialog: (id) => life.hasOpenDialog(id),
      observedDialog: (id) => life.observedDialog(id),
      waitForDialogOpen: life.waitForDialogOpen,
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "Checkout",
        frameTree: { frame: { id: "F1", url: "https://dialog.example.test/checkout" } },
        snapshot: { documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }], strings: ["https://dialog.example.test/checkout", "F1"] },
        ax: [],
        cookies: [{ name: "sid", value: "secret-dialog-token-777" }],
      }),
      probeElementState: async () => {
        if (life.hasOpenDialog(runtimeTabId)) {
          probeElementCallsWhileDialogOpen += 1;
          // Simulate Chromium hanging on DOM probe while modal confirm() pauses renderer JS.
          return await new Promise<never>(() => undefined);
        }
        return { exists: true, states: [] };
      },
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "DOM.getContentQuads") {
            return { quads: [[10, 10, 90, 10, 90, 40, 10, 40]] };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseReleased") {
            // Reproduce Chromium blocking mouseReleased until the confirm() dialog is answered!
            setTimeout(() => {
              const runDialog = guest.listeners.get("-run-dialog") as ((...args: unknown[]) => void) | undefined;
              runDialog?.(
                { dialogType: "confirm", messageText: "Delete order secret-dialog-token-777?", defaultPromptText: "" },
                (ok: boolean, text: string) => {
                  dialogCallbacks.push([ok, text]);
                  releaseBlockedClick?.();
                },
              );
            }, 10);
            return await new Promise<Record<string, never>>((resolve) => {
              releaseBlockedClick = () => resolve({});
            });
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(200), url: "https://dialog.example.test/checkout" })) as AgentTabRef;
  // Seed cookie secret into DeliverySession before click.
  const preObs = await port.observe(ref);
  assert.equal("kind" in preObs, false);

  const startedAt = Date.now();
  const raced = await Promise.race([
    action(port, ref, 201, "click", { target: { kind: "ref", elementRef: { backendNodeId: 42 } } }),
    new Promise<"deadlocked">((resolve) => setTimeout(() => resolve("deadlocked"), 1_500)),
  ]);
  const elapsedMs = Date.now() - startedAt;

  assert.notEqual(raced, "deadlocked", `click deadlocked past 1500ms (${elapsedMs}ms) waiting on confirm()`);
  assert.ok(elapsedMs <= 1_500, `expected <= 1500ms, got ${elapsedMs}ms`);
  assert.equal(probeElementCallsWhileDialogOpen, 0, "post-click DOM probe must be skipped while JS dialog is open");
  if (raced !== "deadlocked") {
    assert.equal(raced.kind, "ok");
    if (raced.kind === "ok") {
      const val = raced.value as { pendingDialog?: { type: string; message: string }; _verification?: { verdict: string; evidence: string[] } };
      assert.equal(val?.pendingDialog?.type, "confirm");
      assert.ok(typeof val?.pendingDialog?.message === "string" && val.pendingDialog.message.includes("Delete order"));
      assert.ok(!val.pendingDialog.message.includes("secret-dialog-token-777"), "pendingDialog message must be redacted");
      assert.deepEqual(val._verification, { verdict: "confirmed", evidence: ["observed:dialog_opened"] });
    }
  }

  // Answering the dialog afterwards resolves the renderer callback cleanly.
  const answered = await action(port, ref, 202, "dialog", { accept: true });
  assert.equal(answered.kind, "ok");
  assert.deepEqual(dialogCallbacks, [[true, ""]]);
  assert.equal(life.hasOpenDialog(runtimeTabId), false);

  ports.destroy();
});
