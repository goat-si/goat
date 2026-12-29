// Security & fail-closed guards for tab.fetch (scheme rejection + secret masking) and action outcome classification.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import type { AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor, type AutomationTabSource } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub, state } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { renderFetchedHtml } from "../preview/automation/AutomationDomHelpers.ts";
import { serveRequest } from "./ScreenRelay.ts";
import { classifyBrowserActionOutcome } from "./ScreenTabVerify.ts";

const EPOCH = "abcdef0123456789abcdef0123456789";
const THREAD = "goat2-local:thread-w2c";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

async function openPage(n: number, tabId: string, tabs: Partial<AutomationTabSource>) {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, current: DesktopPreviewTabState) => void>();
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => tabId,
    renderer: {
      open(request) {
        const id = runtimeTabIdFor(request.threadKey, request.tabId)!;
        queueMicrotask(() => {
          const cur = state(id, { webContentsId: 77, canGoBack: true, controller: "agent", navStatus: { kind: "Success", url: request.url, title: "Fetch" } });
          states.set(id, cur);
          for (const listener of listeners) listener(id, cur);
        });
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => ({
        title: "Fetch",
        frameTree: { frame: { id: "F1", url: "https://app.example.test/checkout" } },
        snapshot: {
          strings: ["https://app.example.test/checkout", "F1", "INPUT", "type", "password", "page-pass-secret-777"],
          documents: [{ documentURL: 0, frameId: 1, nodes: { parentIndex: [-1], nodeType: [1], nodeName: [2], backendNodeId: [10], attributes: [[3, 4]], inputValue: { index: [0], value: [5] } }, layout: { nodeIndex: [0], styles: [[]], bounds: [[0, 0, 100, 20]], text: [-1] } }],
        },
        ax: [],
        cookies: [{ name: "sid", value: "cookie-secret-alpha-9999", httpOnly: true }],
      }),
      cdp: async () => readyCdpStub(),
      ...tabs,
    },
  });
  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(n), { op: "open", url: "https://app.example.test/checkout" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  return {
    ports,
    ref: opened.tabRef as AgentTabRef,
    send: (seq: number, req: Record<string, unknown>) => serveRequest(port, reqId(seq), req, 60_000, () => 0),
  };
}

test("S2-01: fetch rejects non-http(s) schemes, strips script/style HTML, masks cookie/page secrets, and enforces maxChars", async () => {
  const md = renderFetchedHtml("<style>.x{color:red}</style><script>alert(1)</script><h1>Hello</h1><a href='https://a.test'>Site</a>", "markdown");
  assert.ok(md.includes("# Hello") && !md.includes("alert(1)") && !md.includes("color:red"));

  const { ports, ref, send } = await openPage(1, "fetch-tab", {
    fetchInTab: async (_id, url) => ({
      kind: "ok", url, status: 200, ok: true, contentType: "text/html",
      text: "# Heading\nBody cookie-secret-alpha-9999 and page-pass-secret-777 trailing",
      truncated: false,
    }),
  });
  for (const badUrl of ["file:///etc/passwd", "javascript:alert(1)", "data:text/html,hi"]) {
    assert.deepEqual(await send(2, { op: "fetch", tabRef: ref, url: badUrl }), { kind: "refused", reason: "params_not_allowed" }, badUrl);
  }
  const fetched = await send(3, { op: "fetch", tabRef: ref, url: "https://app.example.test/api/info", format: "markdown", maxChars: 35 });
  assert.equal(fetched.kind, "ok");
  const fv = fetched.value as { text: string; truncated: boolean };
  assert.equal(fv.truncated, true);
  assert.ok(fv.text.length <= 35);
  assert.ok(!fv.text.includes("cookie-secret-alpha-9999"));
  assert.ok(!fv.text.includes("page-pass-secret-777"));
  ports.destroy();
});

test("S2-19: classifyBrowserActionOutcome fails closed on null or unchanged snapshots", () => {
  assert.deepEqual(classifyBrowserActionOutcome("click", null, null), { verdict: "unverifiable", evidence: [] });
  assert.deepEqual(
    classifyBrowserActionOutcome("click", { url: "https://a.test", surfaceGeneration: 1 }, { url: "https://a.test", surfaceGeneration: 1 }),
    { verdict: "unverifiable", evidence: [] },
  );
  assert.deepEqual(
    classifyBrowserActionOutcome("navigate", { url: "https://a.test", surfaceGeneration: 1 }, { url: "https://b.test", surfaceGeneration: 2 }),
    { verdict: "confirmed", evidence: ["observed:url_changed", "observed:navigation"] },
  );
});
