// Red-first regression tests for Round 1 Security Review P0/P1 findings (+ P2 polish):
// 1. [P0] Sensitive/opaque/missing ancestor iframe fence bypass via about:blank / about:srcdoc child frames.
// 2. [P0] Secret redaction & DeliverySession admission bypass on extracted Inline PDF text + secret-fence enforcement.
// 3. [P1] ReDoS event-loop freeze in extractTextFromContentStream on repeated unclosed BT tokens.
// 4. [P1] Fail-open frameId routing to main frame + leaked CDP sessions (Target.detachFromTarget) in OopifRouting.ts.
// 5. [P2] scrubPopupUrl non-http(s) query/fragment stripping + popup close oopifRouter.clearTab cleanup.
import { strict as assert } from "node:assert";
import { performance } from "node:perf_hooks";
import { test } from "node:test";
import { deflateSync } from "node:zlib";
import { isSensitiveField } from "@goat2/secret-redaction";
import { createManagedPopupRegistry } from "../PopupLifecycle.ts";
import { createTabStore } from "../TabLife.ts";
import { makeTestPort } from "../../test-fixtures/previewTestkit.ts";
import { extractPdfText } from "../../screen/PdfText.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import type { AgentTabRef } from "./AutomationPort.ts";
import { scrubPopupUrl } from "./AutomationPopupBridge.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { readyCdpStub } from "./testing/automationPorts.test.harness.ts";
import { buildObservationDraft, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import {
  collectChildFrameAxNodes,
  createOopifRouter,
  type FlattenedDebugger,
} from "./OopifRouting.ts";

/** A PDF's readable text, or null when it gives none (the contract the inline PDF read kept before PdfText.ts). */
const extractInlinePdfText = (raw: string | Uint8Array): string | null => {
  const result = extractPdfText(typeof raw === "string" ? Buffer.from(raw, "latin1") : raw);
  return result.status === "text" ? result.text : null;
};

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "local:thread-secfix";
const reqId = (n: number) => `${EPOCH}.host-secfix:${n}`;

type Spec = {
  type: 1 | 3 | 9 | 11;
  name?: string;
  parent: number;
  attrs?: Record<string, string>;
  text?: string;
  contentDoc?: number;
};

function makeSnapshot(documents: Array<{ url: string; frameId: string; nodes: Spec[] }>, backendBase = 1): DomSnapshot {
  const strings: string[] = [];
  const index = new Map<string, number>();
  const s = (value: string) => {
    const at = index.get(value);
    if (at !== undefined) return at;
    strings.push(value);
    index.set(value, strings.length - 1);
    return strings.length - 1;
  };
  let backend = backendBase;
  return {
    strings,
    documents: documents.map((doc) => {
      const layout = { nodeIndex: [] as number[], styles: [] as number[][], bounds: [] as number[][], text: [] as number[] };
      const contentDocumentIndex = { index: [] as number[], value: [] as number[] };
      doc.nodes.forEach((node, at) => {
        if (node.contentDoc !== undefined) (contentDocumentIndex.index.push(at), contentDocumentIndex.value.push(node.contentDoc));
        if (node.type === 1 || node.type === 3) {
          layout.nodeIndex.push(at);
          layout.styles.push([s("visible"), s("none"), s("read-only")]);
          layout.bounds.push([10, at * 20, 120, 18]);
          layout.text.push(node.type === 3 ? s(node.text ?? "") : -1);
        }
      });
      return {
        documentURL: s(doc.url),
        frameId: s(doc.frameId),
        nodes: {
          parentIndex: doc.nodes.map((node) => node.parent),
          nodeType: doc.nodes.map((node) => node.type),
          nodeName: doc.nodes.map((node) => s(node.name ?? (node.type === 3 ? "#text" : "#document"))),
          backendNodeId: doc.nodes.map(() => backend++),
          attributes: doc.nodes.map((node) => Object.entries(node.attrs ?? {}).flatMap(([k, v]) => [s(k), s(v)])),
          contentDocumentIndex,
        },
        layout,
      };
    }),
  };
}

test("P0-1 (ObservationDraftBuilder & collectChildFrameAxNodes): sensitive, opaque, or missing ancestors block about:blank and about:srcdoc children", async () => {
  const snap = makeSnapshot([
    {
      url: "https://shop.example/checkout",
      frameId: "F0",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "Checkout Main" },
        { type: 1, name: "IFRAME", parent: 1, contentDoc: 1 }, // sensitive Stripe parent
        { type: 1, name: "IFRAME", parent: 1, contentDoc: 2 }, // about:blank child of Stripe (if walked out of order or directly)
        { type: 1, name: "IFRAME", parent: 1, contentDoc: 3 }, // about:srcdoc grandchild of Stripe
        { type: 1, name: "IFRAME", parent: 1, contentDoc: 4 }, // opaque data: parent
        { type: 1, name: "IFRAME", parent: 1, contentDoc: 5 }, // about:blank child of opaque data: parent
        { type: 1, name: "IFRAME", parent: 1, contentDoc: 6 }, // orphan missing from frameTree
      ],
    },
    {
      url: "https://js.stripe.com/v3/elements",
      frameId: "F_STRIPE",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "STRIPE_CARD_SECRET" },
      ],
    },
    {
      url: "about:blank",
      frameId: "F_STRIPE_BLANK",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "LEAK_FROM_STRIPE_BLANK_CHILD" },
      ],
    },
    {
      url: "about:srcdoc",
      frameId: "F_STRIPE_SRCDOC",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "LEAK_FROM_STRIPE_SRCDOC_GRANDCHILD" },
      ],
    },
    {
      url: "data:text/html,<p>opaque</p>",
      frameId: "F_OPAQUE",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "OPAQUE_PARENT_TEXT" },
      ],
    },
    {
      url: "about:blank",
      frameId: "F_OPAQUE_BLANK",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "LEAK_FROM_OPAQUE_BLANK_CHILD" },
      ],
    },
    {
      url: "about:blank",
      frameId: "F_ORPHAN_BLANK",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "LEAK_FROM_ORPHAN_BLANK" },
      ],
    },
  ]);

  const frameTree: FrameTreeNode = {
    frame: { id: "F0", url: "https://shop.example/checkout" },
    childFrames: [
      {
        frame: { id: "F_STRIPE", parentId: "F0", url: "https://js.stripe.com/v3/elements" },
        childFrames: [
          {
            frame: { id: "F_STRIPE_BLANK", parentId: "F_STRIPE", url: "about:blank" },
            childFrames: [{ frame: { id: "F_STRIPE_SRCDOC", parentId: "F_STRIPE_BLANK", url: "about:srcdoc" } }],
          },
        ],
      },
      {
        frame: { id: "F_OPAQUE", parentId: "F0", url: "data:text/html,<p>opaque</p>" },
        childFrames: [{ frame: { id: "F_OPAQUE_BLANK", parentId: "F_OPAQUE", url: "about:blank" } }],
      },
    ],
  };

  const { draft } = buildObservationDraft({
    ref: { threadId: THREAD, tabId: "tab-sec", generation: 1 },
    surfaceGeneration: 1,
    title: "Checkout",
    snapshot: snap,
    ax: [],
    frameTree,
    isSensitiveField,
  });

  const json = JSON.stringify(draft);
  assert.ok(!json.includes("STRIPE_CARD_SECRET"), "sensitive parent text must never leak");
  assert.ok(!json.includes("LEAK_FROM_STRIPE_BLANK_CHILD"), "about:blank child of sensitive parent must never leak");
  assert.ok(!json.includes("LEAK_FROM_STRIPE_SRCDOC_GRANDCHILD"), "about:srcdoc grandchild of sensitive parent must never leak");
  assert.ok(!json.includes("OPAQUE_PARENT_TEXT"), "opaque parent text must never leak");
  assert.ok(!json.includes("LEAK_FROM_OPAQUE_BLANK_CHILD"), "about:blank child of opaque parent must never leak");
  assert.ok(!json.includes("LEAK_FROM_ORPHAN_BLANK"), "about:blank frame missing from frameTree must fail closed");

  const statusByFrame = Object.fromEntries(draft.frames.map((f) => [f.frameId, f.omitted ?? "ok"]));
  for (const blockedId of ["F_STRIPE", "F_STRIPE_BLANK", "F_STRIPE_SRCDOC", "F_OPAQUE", "F_OPAQUE_BLANK", "F_ORPHAN_BLANK"]) {
    assert.equal(statusByFrame[blockedId], "cross_origin", `${blockedId} must be omitted as cross_origin`);
  }

  // Also verify collectChildFrameAxNodes NEVER queries AX tree on blank/srcdoc descendants of sensitive or opaque parents
  const axQueriedFrames: string[] = [];
  await collectChildFrameAxNodes(
    async (method, params) => {
      if (method === "Accessibility.getFullAXTree" && typeof params?.["frameId"] === "string") {
        axQueriedFrames.push(params["frameId"]);
      }
      return { nodes: [] };
    },
    snap,
    frameTree,
  );
  assert.deepEqual(
    axQueriedFrames,
    [],
    `collectChildFrameAxNodes must not query AX tree for sensitive/opaque/blank descendants, queried: ${JSON.stringify(axQueriedFrames)}`,
  );
});

test("P0-2 (Inline PDF redaction & DeliverySession): redacts static + dynamic secrets inside FlateDecode PDF streams and enforces secret fence", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const pdfUrl = "https://docs.example/confidential.pdf";
  const staticSecret = ["ghp", "123456789012345678901234567890123456"].join("_");
  const dynamicCookieSecret = "session_secret_cookie_value_99887766";
  const hexSecret = ["sk", "live", "123456789012345678901234"].join("_");
  const hexEncoded = Buffer.from(hexSecret, "latin1").toString("hex");

  const rawContentStream = `BT /F1 12 Tf (Quarterly Report token=${staticSecret} cookie=${dynamicCookieSecret}) Tj <${hexEncoded}> Tj ET`;
  const deflated = deflateSync(Buffer.from(rawContentStream, "latin1"));
  const compressedPdf = Buffer.concat([
    Buffer.from(`%PDF-1.5\n1 0 obj << /Filter /FlateDecode /Length ${deflated.byteLength} >> stream\n`, "latin1"),
    deflated,
    Buffer.from("\nendstream endobj\n%%EOF", "latin1"),
  ]).toString("latin1");

  let fetchCalls = 0;
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "pdf-sec-tab",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        const st = {
          tabId: runtimeId, webContentsId: 901, navStatus: { kind: "Success" as const, url, title: "Confidential PDF" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system" as const,
          audioMuted: false, audible: false, controller: "agent" as const, capturing: false, unresponsive: false,
          downloading: false, slowLoading: false, updatedAt: "2026-12-07T00:00:00.000Z",
        };
        store.set(runtimeId, st);
        store.emitIfCurrent(runtimeId, st);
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
      mainFrameLoaderId: async () => "loader-pdf-1",
      mainFrameHistoryEntryId: async () => 1,
      fillSecretField: async () => "ok",
      observeSources: async () => ({
        snapshot: makeSnapshot([
          {
            url: pdfUrl,
            frameId: "F_PDF",
            nodes: [
              { type: 9, parent: -1 },
              { type: 1, name: "BODY", parent: 0 },
              { type: 1, name: "EMBED", parent: 1, attrs: { type: "application/pdf", src: pdfUrl } },
            ],
          },
        ]),
        ax: [],
        frameTree: { frame: { id: "F_PDF", url: pdfUrl } },
        title: "Confidential PDF",
        cookies: [{ name: "sid", value: dynamicCookieSecret }],
      }),
      fetchInTab: async (_tabId, url) => {
        fetchCalls += 1;
        return {
          kind: "ok",
          url,
          status: 200,
          ok: true,
          contentType: "application/pdf",
          text: compressedPdf,
          byteLength: compressedPdf.length,
          truncated: false,
        };
      },
      cdp: async () => readyCdpStub(),
    },
  });

  const port = ports.portFor(THREAD);
  const tabRef = (await port.openAgentTab({ requestId: reqId(1), url: pdfUrl })) as AgentTabRef;

  const readRes = await serveRequest(port, reqId(2), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(readRes.kind, "ok");
  const val = readRes.value as { text: string; contentType?: string };
  assert.equal(val.contentType, "application/pdf");
  assert.ok(val.text.includes("Quarterly Report"), `expected non-secret PDF text to remain readable, got: ${val.text}`);
  assert.ok(!val.text.includes(staticSecret), `static secret inside FlateDecode PDF must be redacted, got: ${val.text}`);
  assert.ok(!val.text.includes(dynamicCookieSecret), `dynamic cookie secret inside FlateDecode PDF must be redacted, got: ${val.text}`);
  assert.ok(!val.text.includes(hexSecret), `hex-encoded secret inside FlateDecode PDF must be redacted, got: ${val.text}`);

  // Arm secret fence on the same document via fillSecret -> read_page must fail closed with redaction_refused without fetching PDF
  const fillRes = await port.fillSecret(
    reqId(3),
    tabRef,
    { origin: "https://docs.example", backendNodeId: 2 },
    "SuperSecretPassword!999",
  );
  assert.equal(fillRes.kind, "dispatched");
  const callsBeforeFenced = fetchCalls;
  const fencedRead = await serveRequest(port, reqId(4), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(fencedRead.kind, "refused", `secret-fenced PDF read_page must refuse fail-closed, got: ${JSON.stringify(fencedRead)}`);
  assert.equal(fencedRead.reason, "redaction_refused");
  assert.equal(fetchCalls, callsBeforeFenced, "secret-fenced read_page must not invoke tabs.fetchInTab");

  ports.destroy();
});

/**
 * P1-3 timing: the median of three runs after a warm-up, so one scheduling spike on a busy shared CI runner does not
 * decide the result. The parser is linear (about 7 ms for 20,000 tokens on a laptop and 10x the input costs about 7x the
 * time; ci:full saw 55 ms on a loaded Linux runner), while the backtracking parser this guards against froze the event
 * loop on these inputs, so a 500 ms ceiling still fails that regression by a wide margin.
 */
const P1_3_CEILING_MS = 500;
function medianParseMs(input: string): number {
  extractInlinePdfText(input);
  const runs: number[] = [];
  for (let i = 0; i < 3; i += 1) {
    const started = performance.now();
    extractInlinePdfText(input);
    runs.push(performance.now() - started);
  }
  return runs.sort((a, b) => a - b)[1]!;
}

test("P1-3 (ReDoS): extractInlinePdfText stays linear on 20,000 repeated unclosed BT tokens and '<' hex tokens", () => {
  const hostilePdf = `%PDF-1.4\n1 0 obj << >> stream\n${"BT ".repeat(20_000)}\nendstream\n%%EOF`;
  assert.equal(extractInlinePdfText(hostilePdf), null);
  const elapsedMs = medianParseMs(hostilePdf);
  assert.ok(elapsedMs < P1_3_CEILING_MS, `extractInlinePdfText must run in O(N) (< ${P1_3_CEILING_MS}ms), took ${elapsedMs.toFixed(1)}ms`);

  // Also test hostile unclosed '<' hex tokens inside BT ... ET
  const hostileHexPdf = `%PDF-1.4\n1 0 obj << >> stream\nBT ${"<".repeat(20_000)} ET\nendstream\n%%EOF`;
  assert.equal(extractInlinePdfText(hostileHexPdf), null);
  const elapsedHexMs = medianParseMs(hostileHexPdf);
  assert.ok(elapsedHexMs < P1_3_CEILING_MS, `extractInlinePdfText unclosed '<' must run in O(N) (< ${P1_3_CEILING_MS}ms), took ${elapsedHexMs.toFixed(1)}ms`);
});

test("P1-4 (OopifRouting): fails closed on unknown/detached/sensitive frameId, detaches sessions on drop/clear/replace, and does not retry stale backendNodeId", async () => {
  const router = createOopifRouter();
  const calls: Array<{ method: string; params: Record<string, unknown> | undefined; sessionId: string | undefined }> = [];
  let attachSeq = 0;
  let failMode: "none" | "stale_node" | "session_detached" = "none";
  let sessionDetachedOnce = false;

  const fakeDebugger: FlattenedDebugger = {
    on: () => undefined,
    off: () => undefined,
    sendCommand: async (method, params, sessionId) => {
      calls.push({ method, params, sessionId });
      if (method === "Target.attachToTarget") {
        attachSeq += 1;
        return { sessionId: `sess-${attachSeq}` };
      }
      if (method === "Target.detachFromTarget") return {};
      if (method === "DOM.getBoxModel" && !sessionId) return { model: { content: [10, 20, 210, 20, 210, 220, 10, 220] } };
      if (method === "DOM.getContentQuads" && sessionId) {
        if (failMode === "stale_node") {
          throw new Error("Could not find node with given id");
        }
        if (failMode === "session_detached" && !sessionDetachedOnce) {
          sessionDetachedOnce = true;
          throw new Error("Session with given id not found");
        }
        return { quads: [[5, 5, 15, 5, 15, 15, 5, 15]] };
      }
      return { ok: true };
    },
  };

  router.setInProcessFrames("tab-1", ["F0", "F_SAFE_CHILD"]);
  router.setTabRoutes("tab-1", [
    {
      frameId: "F_OOPIF",
      targetId: "T_OOPIF",
      parentFrameId: "F0",
      origin: "https://pcmap.place.naver.com",
      ownerBackendNodeId: 99,
      offsetX: 10,
      offsetY: 20,
    },
  ]);

  // 1. Unknown / detached / sensitive frameId MUST fail closed and NEVER touch main frame!
  await assert.rejects(
    () => router.sendForFrame("tab-1", fakeDebugger, "DOM.getContentQuads", { backendNodeId: 7 }, "F_UNKNOWN"),
    /frame/i,
  );
  await assert.rejects(
    () => router.sendForFrame("tab-1", fakeDebugger, "DOM.getContentQuads", { backendNodeId: 7 }, "F_STRIPE"),
    /frame/i,
  );
  assert.equal(calls.length, 0, `unknown/sensitive frameIds must never send CDP commands to main frame, sent: ${JSON.stringify(calls)}`);

  // 2. Known in-process frame routes to main session cleanly
  await router.sendForFrame("tab-1", fakeDebugger, "DOM.getContentQuads", { backendNodeId: 7 }, "F_SAFE_CHILD");
  assert.equal(calls.length, 1);
  assert.equal(calls[0]?.sessionId, undefined);

  // 3. OOPIF route attaches sess-1, and stale backendNodeId error MUST NOT detach or re-attach!
  failMode = "stale_node";
  await assert.rejects(
    () => router.sendForFrame("tab-1", fakeDebugger, "DOM.getContentQuads", { backendNodeId: 404 }, "F_OOPIF"),
    /Could not find node/,
  );
  assert.equal(attachSeq, 1, "stale backendNodeId must not trigger attach retry");
  assert.equal(
    calls.filter((c) => c.method === "Target.detachFromTarget").length,
    0,
    "stale backendNodeId must not detach active session",
  );

  // 4. Actual session-detached error drops + detaches old session and re-attaches sess-2
  failMode = "session_detached";
  const recovered = (await router.sendForFrame("tab-1", fakeDebugger, "DOM.getContentQuads", { backendNodeId: 505 }, "F_OOPIF")) as {
    quads: number[][];
  };
  assert.equal(attachSeq, 2, "session-detached error should re-attach");
  assert.ok(
    calls.some((c) => c.method === "Target.detachFromTarget" && c.params?.["sessionId"] === "sess-1"),
    "dropping sess-1 on retry should call Target.detachFromTarget",
  );
  assert.deepEqual(recovered.quads[0]?.slice(0, 2), [15, 25]);

  // 5. Replacing routes with empty (or clearTab) MUST detach sess-2!
  router.clearTab("tab-1");
  assert.ok(
    calls.some((c) => c.method === "Target.detachFromTarget" && c.params?.["sessionId"] === "sess-2"),
    "clearTab must call Target.detachFromTarget on cached OOPIF sessions",
  );
});

test("P2 polish: scrubPopupUrl strips query/fragment on non-http(s) URLs and popup unregister clears OOPIF sessions", async () => {
  assert.equal(scrubPopupUrl("about:blank?code=SECRET_OAUTH#access_token=XYZ"), "about:blank");
  assert.equal(scrubPopupUrl("myapp://callback?token=SECRET#frag"), "myapp://callback");
  assert.equal(scrubPopupUrl("https://auth.example/cb?code=123#tok=456"), "https://auth.example/cb");

  const router = createOopifRouter();
  const detached: string[] = [];
  const dbg: FlattenedDebugger = {
    on: () => undefined,
    off: () => undefined,
    sendCommand: async (method, params) => {
      if (method === "Target.attachToTarget") return { sessionId: "popup-sess-1" };
      if (method === "Target.detachFromTarget" && typeof params?.["sessionId"] === "string") {
        detached.push(params["sessionId"]);
      }
      return {};
    },
  };
  const registry = createManagedPopupRegistry({
    onUnregister: (tabId) => router.clearTab(tabId),
  });
  router.setTabRoutes("tab:popup:1", [
    { frameId: "F_POP_OOPIF", targetId: "T_POP", parentFrameId: "F0", origin: "https://postcode.map.daum.net", offsetX: 0, offsetY: 0 },
  ]);
  await router.sendForFrame("tab:popup:1", dbg, "DOM.scrollIntoViewIfNeeded", { backendNodeId: 1 }, "F_POP_OOPIF");
  registry.registerPopup({
    tabId: "tab:popup:1",
    openerTabId: "tab",
    openerOrigin: "https://shop.example",
    webContents: {} as never,
    url: "https://postcode.map.daum.net/search",
    hidden: true,
    adopted: false,
    reveal: () => undefined,
    close: () => undefined,
  });
  registry.unregisterPopup("tab:popup:1");
  assert.deepEqual(detached, ["popup-sess-1"]);
});
