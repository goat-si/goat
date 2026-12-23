// Red-first regression tests for BT-E05 (synchronous evaluate JS throw) and BD-216-R1 (evaluate preserves redaction_refused).
import assert from "node:assert/strict";
import { test } from "node:test";
import { createAutomationDomHelpers } from "../preview/automation/AutomationDomHelpers.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-eval:thread-1";
const reqId = (n: number) => `${EPOCH}.ev:${n}`;

test("BT-E05 & BD-216-R1: evaluate distinguishes SyntaxError/runtime throw from lost_channel, does not latch unknown-effect, and preserves redaction_refused", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const listener of subs) listener(id, state);
  };

  let nextEvalResponse: Record<string, unknown> = { result: { value: "ok" } };
  const helpers = createAutomationDomHelpers(async () => ({
    isDestroyed: () => false,
    isDevToolsOpened: () => false,
    send: async (method) => {
      if (method === "Runtime.evaluate") return nextEvalResponse;
      return {};
    },
  }));

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-eval-1",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          emit(runtimeTabId, {
            tabId: runtimeTabId,
            webContentsId: 510,
            navStatus: { kind: "Success", url, title: "Eval Page" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "2026-12-07T00:00:00.000Z",
          });
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "Eval Page",
        frameTree: { frame: { id: "F1", url: "https://eval.example.test/" } },
        snapshot: {
          documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }],
          strings: ["https://eval.example.test/", "F1"],
        },
        ax: [],
        cookies: [{ name: "sid", value: "zebra42horse", httpOnly: true }],
      }),
      cdp: async () => readyCdpStub(),
      evaluateExpression: (tabId, expression, timeoutMs) => helpers.evaluateExpression(tabId, expression, timeoutMs),
    },
  });

  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(1), { op: "open", url: "https://eval.example.test/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef as AgentTabRef;

  // 1. Parse-time SyntaxError (no stackTrace) -> refused evaluation_failed (nothing ran, no unknown-effect latch).
  nextEvalResponse = {
    result: { type: "object", subtype: "error", className: "SyntaxError" },
    exceptionDetails: {
      text: "Uncaught SyntaxError: Unexpected token ';'",
      exception: { type: "object", subtype: "error", className: "SyntaxError" },
    },
  };
  const syntaxErr = await serveRequest(port, reqId(2), { op: "evaluate", tabRef: ref, expression: "const x = ;" }, 60_000, () => 0);
  assert.deepEqual(syntaxErr, { kind: "refused", reason: "evaluation_failed" });

  // 1b. P1 #1: Runtime SyntaxError with stackTrace (e.g. side effect + JSON.parse("{bad")) -> unknown evaluation_failed (preserves commit safety!).
  nextEvalResponse = {
    result: { type: "object", subtype: "error", className: "SyntaxError" },
    exceptionDetails: {
      text: "Uncaught SyntaxError: Expected property name or '}' in JSON at position 1",
      exception: { type: "object", subtype: "error", className: "SyntaxError" },
      stackTrace: { callFrames: [{ functionName: "parse", url: "", lineNumber: 0, columnNumber: 0 }] },
    },
  };
  const runtimeSyntaxErr = await serveRequest(
    port,
    reqId(21),
    { op: "evaluate", tabRef: ref, expression: 'submitOrder(); JSON.parse("{bad")' },
    60_000,
    () => 0,
  );
  assert.deepEqual(runtimeSyntaxErr, { kind: "unknown", reason: "evaluation_failed" });

  // 2. Runtime TypeError -> unknown evaluation_failed (preserves commit safety, distinguishes from lost_channel, no latch!).
  nextEvalResponse = {
    result: { type: "object", subtype: "error", className: "TypeError" },
    exceptionDetails: {
      text: "Uncaught TypeError: Cannot read properties of null",
      exception: { type: "object", subtype: "error", className: "TypeError" },
      stackTrace: { callFrames: [{ functionName: "", url: "", lineNumber: 0, columnNumber: 35 }] },
    },
  };
  const runtimeErr = await serveRequest(
    port,
    reqId(3),
    { op: "evaluate", tabRef: ref, expression: "document.querySelector('#missing').click()" },
    60_000,
    () => 0,
  );
  assert.deepEqual(runtimeErr, { kind: "unknown", reason: "evaluation_failed" });

  // 3. Subsequent evaluate runs immediately (not wedged by unknown-effect latch!).
  nextEvalResponse = { result: { value: "zebra42 unrelated words" } };
  const firstHalf = await serveRequest(port, reqId(4), { op: "evaluate", tabRef: ref, expression: "'zebra42 unrelated words'" }, 60_000, () => 0);
  assert.equal(firstHalf.kind, "ok");

  // 4. P1 #2 / BD-216-R1: post-evaluate split-leak redaction preserves exact redaction_refused code AND honest unknown/possibleCommit!
  nextEvalResponse = { result: { value: "horse trailing words" } };
  const secondHalf = await serveRequest(
    port,
    reqId(5),
    { op: "evaluate", tabRef: ref, expression: "document.querySelector('#checkout').click(); 'horse trailing words'" },
    60_000,
    () => 0,
  );
  assert.deepEqual(secondHalf, { kind: "unknown", reason: "redaction_refused" });

  // 5. P1 #2: post-evaluate redaction_history_lost (e.g. cap overflow during postRefresh) preserves exact code AND unknown/possibleCommit!
  const capPorts = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-eval-cap",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => {
          emit(runtimeTabId, {
            tabId: runtimeTabId,
            webContentsId: 511,
            navStatus: { kind: "Success", url, title: "Cap Page" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "2026-12-07T00:00:00.000Z",
          });
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        subs.add(listener);
        return () => subs.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: (() => {
        let calls = 0;
        return async () => {
          calls += 1;
          return {
            title: "Cap Page",
            frameTree: { frame: { id: "F1", url: "https://cap.example.test/" } },
            snapshot: {
              documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }],
              strings: ["https://cap.example.test/", "F1"],
            },
            ax: [],
            // Second call (postRefresh after JS ran) returns an oversized cookie value (> 16 KiB) -> redaction_history_lost!
            cookies: calls >= 2 ? [{ name: "sid", value: "x".repeat(20_000), httpOnly: true }] : [],
          };
        };
      })(),
      cdp: async () => readyCdpStub(),
      evaluateExpression: async () => ({ value: "submitted" }),
    },
  });
  const capPort = capPorts.portFor("env-eval:thread-cap");
  const capOpened = await serveRequest(capPort, reqId(60), { op: "open", url: "https://cap.example.test/" }, 60_000, () => 0);
  assert.equal(capOpened.kind, "ok");
  const postCapLost = await serveRequest(
    capPort,
    reqId(61),
    { op: "evaluate", tabRef: capOpened.tabRef as AgentTabRef, expression: "submitOrder(); 'submitted'" },
    60_000,
    () => 0,
  );
  assert.deepEqual(postCapLost, { kind: "unknown", reason: "redaction_history_lost" });
  capPorts.destroy();

  ports.destroy();
});
