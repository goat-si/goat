// Red-first: tab.evaluate() never cuts a result silently. A result cut by the per-string, node or depth caps carries
// structured truncation metadata (truncated, totalChars, returnedChars, omittedValues); an uncut one carries none.
import assert from "node:assert/strict";
import { test } from "node:test";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-eval-cut:thread-1";
const reqId = (n: number) => `${EPOCH}.evcut:${n}`;

async function openEvalTab(payload: { value: unknown }) {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const listener of subs) listener(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "tab-eval-cut-1",
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() =>
          emit(runtimeTabId, {
            tabId: runtimeTabId,
            webContentsId: 610,
            navStatus: { kind: "Success", url, title: "Eval Cut" },
            canGoBack: false,
            canGoForward: false,
            zoomFactor: 1,
            pictureInPicture: false,
            colorScheme: "system",
            audioMuted: false,
            audible: false,
            controller: "agent",
            capturing: false,
            updatedAt: "2026-12-11T00:00:00.000Z",
          }),
        );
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
        title: "Eval Cut",
        frameTree: { frame: { id: "F1", url: "https://eval-cut.example.test/" } },
        snapshot: {
          documents: [{ documentURL: 0, frameId: 1, nodes: {}, layout: { nodeIndex: [], styles: [], bounds: [], text: [] } }],
          strings: ["https://eval-cut.example.test/", "F1"],
        },
        ax: [],
        cookies: [],
      }),
      cdp: async () => readyCdpStub(),
      evaluateExpression: async () => ({ value: payload.value, readOnly: true as const }),
    },
  });
  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(1), { op: "open", url: "https://eval-cut.example.test/" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  return { port, ref: opened.tabRef as AgentTabRef, destroy: () => ports.destroy() };
}

const digits = (n: number) => Array.from({ length: n }, (_, i) => String(i % 10)).join("");

test("a string result over the per-string cap answers truncated with total and returned character counts", async () => {
  const payload = { value: digits(10_000) as unknown };
  const { port, ref, destroy } = await openEvalTab(payload);
  const reply = await serveRequest(port, reqId(2), { op: "evaluate", tabRef: ref, expression: "document.body.innerHTML" }, 60_000, () => 0);
  assert.equal(reply.kind, "ok");
  const value = (reply as { value: Record<string, unknown> }).value;
  assert.equal(value["truncated"], true, JSON.stringify(value).slice(0, 200));
  assert.equal(value["totalChars"], 10_000);
  assert.equal(value["returnedChars"], 4_096);
  assert.ok(String(value["result"]).startsWith(digits(4_096)));
  destroy();
});

test("values dropped by the node cap are counted as omittedValues", async () => {
  const payload = { value: Array.from({ length: 5_000 }, (_, i) => i) as unknown };
  const { port, ref, destroy } = await openEvalTab(payload);
  const reply = await serveRequest(port, reqId(3), { op: "evaluate", tabRef: ref, expression: "ids()" }, 60_000, () => 0);
  assert.equal(reply.kind, "ok");
  const value = (reply as { value: Record<string, unknown> }).value;
  assert.equal(value["truncated"], true);
  assert.equal(value["omittedValues"], 5_000 - 4_096);
  assert.equal((value["result"] as unknown[]).length, 4_096);
  destroy();
});

test("values cut by the depth cap are counted as omittedValues", async () => {
  let deep: unknown = "leaf";
  for (let i = 0; i < 40; i += 1) deep = { next: deep };
  const payload = { value: deep };
  const { port, ref, destroy } = await openEvalTab(payload);
  const reply = await serveRequest(port, reqId(4), { op: "evaluate", tabRef: ref, expression: "tree()" }, 60_000, () => 0);
  assert.equal(reply.kind, "ok");
  const value = (reply as { value: Record<string, unknown> }).value;
  assert.equal(value["truncated"], true);
  assert.equal(value["omittedValues"], 1);
  destroy();
});

test("an uncut result carries no truncation fields", async () => {
  const payload = { value: { title: "Short", items: [1, 2, 3] } as unknown };
  const { port, ref, destroy } = await openEvalTab(payload);
  const reply = await serveRequest(port, reqId(5), { op: "evaluate", tabRef: ref, expression: "state()" }, 60_000, () => 0);
  assert.equal(reply.kind, "ok");
  const value = (reply as { value: Record<string, unknown> }).value;
  assert.deepEqual(value["result"], { title: "Short", items: [1, 2, 3] });
  for (const key of ["truncated", "totalChars", "returnedChars", "omittedValues"]) assert.equal(key in value, false, key);
  destroy();
});

