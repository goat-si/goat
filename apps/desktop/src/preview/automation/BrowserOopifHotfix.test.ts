// Red-first regression tests for Neon Hotfix Lane 2:
// - BD-201: Naver Map #searchIframe / child frames & OOPIF (same-process non-sensitive cross-origin,
//   about:blank/srcdoc parent inheritance, per-child-frame AX tree, collectSafeOopifObservations wiring,
//   frameId -> sessionId node action routing, and sensitive OOPIF fence).
// - BD-210: Daum Postcode popup polish (isPopup preserved after adopt, listTabs vs observe URL consistency).
// - BT-K09: Inline PDF read() returns readable text or structured PDF metadata + byte size + tab.fetch() guidance.
// - BD-101: Synchronous removal from agentTabs on closeAgentTab so listTabs() has 0 ghost tabs immediately.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { deflateSync } from "node:zlib";
import { isSensitiveField } from "@goat2/secret-redaction";
import { createPreviewManager } from "../Manager.ts";
import { createManagedPopupRegistry, type ManagedPopupTabRecord } from "../PopupLifecycle.ts";
import { createTabStore } from "../TabLife.ts";
import { makeTestPort, makeTestPreviewWebContents, flush } from "../../test-fixtures/previewTestkit.ts";
import { extractPdfText } from "../../screen/PdfText.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import type { AgentTabRef } from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { readyCdpStub } from "./testing/automationPorts.test.harness.ts";
import { buildObservationDraft, type AxNode, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { collectChildFrameAxNodes, createOopifRouter, type FlattenedDebugger } from "./OopifRouting.ts";

/** A PDF's readable text, or null when it gives none (the contract the inline PDF read kept before PdfText.ts). */
const extractInlinePdfText = (raw: string | Uint8Array): string | null => {
  const result = extractPdfText(typeof raw === "string" ? Buffer.from(raw, "latin1") : raw);
  return result.status === "text" ? result.text : null;
};

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "local:thread-hotfix2";
const reqId = (n: number) => `${EPOCH}.host-hotfix2:${n}`;

type Spec = {
  type: 1 | 3 | 9 | 11;
  name?: string;
  parent: number;
  attrs?: Record<string, string>;
  text?: string;
  value?: string;
  contentDoc?: number;
  laidOut?: boolean;
  bounds?: [number, number, number, number];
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
      const inputValue = { index: [] as number[], value: [] as number[] };
      const contentDocumentIndex = { index: [] as number[], value: [] as number[] };
      doc.nodes.forEach((node, at) => {
        if (node.value !== undefined) (inputValue.index.push(at), inputValue.value.push(s(node.value)));
        if (node.contentDoc !== undefined) (contentDocumentIndex.index.push(at), contentDocumentIndex.value.push(node.contentDoc));
        if (node.laidOut !== false && (node.type === 1 || node.type === 3)) {
          layout.nodeIndex.push(at);
          layout.styles.push([s("visible"), s("none"), s("read-only")]);
          layout.bounds.push(node.bounds ?? [10, at * 20, 120, 18]);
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
          inputValue,
          contentDocumentIndex,
        },
        layout,
      };
    }),
  };
}

test("BD-201 (ObservationDraftBuilder): walks same-process non-sensitive cross-origin pcmap and about:blank/srcdoc child frames while fencing sensitive origins", () => {
  const snap = makeSnapshot([
    {
      url: "https://map.naver.com/p/search/cafe",
      frameId: "F0",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "Naver Map Header" },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "searchIframe" }, contentDoc: 1 },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "blankChild" }, contentDoc: 2 },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "srcdocChild" }, contentDoc: 3 },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "payChild" }, contentDoc: 4 },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "idpChild" }, contentDoc: 5 },
      ],
    },
    {
      url: "https://pcmap.place.naver.com/restaurant/list?query=cafe",
      frameId: "F_PCMAP",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "BUTTON", parent: 1 },
        { type: 3, parent: 2, text: "Blue Bottle Gangnam" },
      ],
    },
    {
      url: "about:blank",
      frameId: "F_BLANK",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "Inline Blank Widget" },
      ],
    },
    {
      url: "about:srcdoc",
      frameId: "F_SRCDOC",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "Inline Srcdoc Card" },
      ],
    },
    {
      url: "https://pay.naver.com/checkout",
      frameId: "F_PAY",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "SECRET_PAY_TOKEN" },
      ],
    },
    {
      url: "https://accounts.google.com/gsi/iframe",
      frameId: "F_IDP",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 3, parent: 1, text: "SECRET_IDP_EMAIL" },
      ],
    },
  ]);
  const frameTree: FrameTreeNode = {
    frame: { id: "F0", url: "https://map.naver.com/p/search/cafe" },
    childFrames: [
      { frame: { id: "F_PCMAP", parentId: "F0", url: "https://pcmap.place.naver.com/restaurant/list?query=cafe" } },
      { frame: { id: "F_BLANK", parentId: "F0", url: "about:blank" } },
      { frame: { id: "F_SRCDOC", parentId: "F0", url: "about:srcdoc" } },
      { frame: { id: "F_PAY", parentId: "F0", url: "https://pay.naver.com/checkout" } },
      { frame: { id: "F_IDP", parentId: "F0", url: "https://accounts.google.com/gsi/iframe" } },
    ],
  };
  const { draft } = buildObservationDraft({
    ref: { threadId: THREAD, tabId: "tab-1", generation: 1 },
    surfaceGeneration: 1,
    title: "Naver Map",
    snapshot: snap,
    ax: [],
    frameTree,
    isSensitiveField,
  });

  const frameStatus = Object.fromEntries(draft.frames.map((f) => [f.frameId, f.omitted ?? "ok"]));
  assert.equal(frameStatus["F_PCMAP"], "ok", "same-process non-sensitive pcmap iframe must be walked");
  assert.equal(frameStatus["F_BLANK"], "ok", "about:blank child frame must inherit parent origin");
  assert.equal(frameStatus["F_SRCDOC"], "ok", "about:srcdoc child frame must inherit parent origin");
  assert.equal(frameStatus["F_PAY"], "cross_origin", "sensitive pay.naver.com iframe must stay fenced");
  assert.equal(frameStatus["F_IDP"], "cross_origin", "sensitive accounts.google.com iframe must stay fenced");

  const texts = draft.elements.filter((el) => el.role === "text").map((el) => el.text);
  assert.ok(texts.includes("Blue Bottle Gangnam"), "pcmap child frame text must be present");
  assert.ok(texts.includes("Inline Blank Widget"), "about:blank child frame text must be present");
  assert.ok(texts.includes("Inline Srcdoc Card"), "about:srcdoc child frame text must be present");
  assert.ok(!JSON.stringify(draft).includes("SECRET_PAY_TOKEN"), "sensitive payment iframe text must never leak");
  assert.ok(!JSON.stringify(draft).includes("SECRET_IDP_EMAIL"), "sensitive IdP iframe text must never leak");
});

test("BD-201 (Manager + AutomationPorts + ScreenTabOps): per-child-frame AX roles, OOPIF collectSafeOopifObservations, sensitive fence, and frameId->sessionId action routing", async () => {
  const { port: previewPort, setFromId } = makeTestPort("darwin");
  const manager = createPreviewManager(previewPort, { egress: { dnsCheck: false } });

  const messageListeners = new Set<(event: unknown, method: string, params: unknown, sessionId?: string) => void>();
  const routedCalls: Array<{ method: string; params: Record<string, unknown> | undefined; sessionId: string | undefined }> = [];

  // Main snapshot has F0 (map.naver.com) + in-process child F_INPROC (about:blank) + OOPIF F_OOPIF (pcmap.place.naver.com) + sensitive OOPIF F_STRIPE (js.stripe.com)
  const mainSnapshot = makeSnapshot([
    {
      url: "https://map.naver.com/p/search/cafe",
      frameId: "F0",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "blankIframe" }, contentDoc: 1 },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "searchIframe", name: "searchIframe" }, bounds: [100, 50, 400, 600] },
        { type: 1, name: "IFRAME", parent: 1, attrs: { id: "stripeIframe" }, bounds: [100, 700, 300, 100] },
      ],
    },
    {
      url: "about:blank",
      frameId: "F_INPROC",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "DIV", parent: 1, attrs: { role: "button" } },
      ],
    },
  ], 1);

  const oopifSnapshot = makeSnapshot([
    {
      url: "https://pcmap.place.naver.com/restaurant/list",
      frameId: "F_OOPIF",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "INPUT", parent: 1, attrs: { type: "search", placeholder: "Search places" }, bounds: [20, 30, 200, 32] },
        { type: 1, name: "DIV", parent: 1, attrs: { role: "link" }, bounds: [20, 80, 180, 24] },
        { type: 3, parent: 3, text: "Gangnam Espresso", bounds: [20, 80, 180, 24] },
      ],
    },
  ], 500);

  let dbgAttached = false;
  const mainAxTree: { nodes: Array<{ backendDOMNodeId: number; role: { value: string }; name: { value: string }; value?: { value: string }; properties?: unknown[] }> } = {
    nodes: [
      { backendDOMNodeId: 2, role: { value: "main" }, name: { value: "Map" } },
      { backendDOMNodeId: 9_999, role: { value: "textbox" }, name: { value: "Password" }, value: { value: "\u25CF".repeat(6) }, properties: [{ name: "protected", value: { value: true } }] },
    ],
  };
  const fakeDebugger = {
    isAttached: () => dbgAttached,
    attach: () => { dbgAttached = true; },
    detach: () => { dbgAttached = false; },
    on: (event: string, listener: (...args: unknown[]) => void) => {
      if (event === "message") messageListeners.add(listener as never);
    },
    off: (event: string, listener: (...args: unknown[]) => void) => {
      if (event === "message") messageListeners.delete(listener as never);
    },
    sendCommand: async (method: string, params?: Record<string, unknown>, sessionId?: string): Promise<unknown> => {
      routedCalls.push({ method, params, sessionId });
      if (method === "Performance.enable" || method === "Performance.disable" || method === "Accessibility.disable" || method === "Page.enable" || method === "Emulation.setDefaultBackgroundColorOverride" || method === "Emulation.setFocusEmulationEnabled" || method === "Page.setLifecycleEventsEnabled") {
        return {};
      }
      if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
      if (method === "Performance.getMetrics") return { metrics: [{ name: "Nodes", value: 25 }] };
      if (method === "Network.getCookies") return { cookies: [] };
      if (method === "Target.setAutoAttach") {
        if (params?.["autoAttach"] === true) {
          for (const listener of [...messageListeners]) {
            listener({}, "Target.attachedToTarget", {
              sessionId: "sess-oopif-pcmap",
              targetInfo: {
                targetId: "F_OOPIF",
                type: "iframe",
                url: "https://pcmap.place.naver.com/restaurant/list",
                parentFrameId: "F0",
              },
            });
            listener({}, "Target.attachedToTarget", {
              sessionId: "sess-oopif-stripe",
              targetInfo: {
                targetId: "F_STRIPE",
                type: "iframe",
                url: "https://js.stripe.com/v3/elements-inner-card.html",
                parentFrameId: "F0",
              },
            });
          }
        }
        return {};
      }
      if (method === "Target.attachToTarget") {
        if (params?.["targetId"] === "F_OOPIF") return { sessionId: "sess-oopif-pcmap" };
        throw new Error("unexpected target attach");
      }
      if (method === "DOM.getFrameOwner") {
        if (params?.["frameId"] === "F_OOPIF") return { backendNodeId: 4 };
        if (params?.["frameId"] === "F_STRIPE") return { backendNodeId: 5 };
        return {};
      }
      if (method === "DOM.describeNode" && !sessionId && params?.["backendNodeId"] === 4) {
        return { node: { nodeName: "IFRAME", backendNodeId: 4, attributes: ["id", "searchIframe", "name", "searchIframe"] } };
      }
      if (method === "DOM.getBoxModel") {
        if (!sessionId && params?.["backendNodeId"] === 4) {
          // Owner iframe sits at x=100, y=50, width=400, height=600 in main viewport.
          return { model: { content: [100, 50, 500, 50, 500, 650, 100, 650], width: 400, height: 600 } };
        }
        if (sessionId === "sess-oopif-pcmap" && params?.["backendNodeId"] === 503) {
          return { model: { content: [20, 80, 200, 80, 200, 104, 20, 104], width: 180, height: 24 } };
        }
      }
      if (method === "DOM.getContentQuads") {
        if (sessionId === "sess-oopif-pcmap" && params?.["backendNodeId"] === 503) {
          // Local quad in OOPIF: center = (110, 92) -> translated with offset (100, 50) = (210, 142)!
          return { quads: [[20, 80, 200, 80, 200, 104, 20, 104]] };
        }
        throw new Error(`node not in session ${sessionId ?? "main"}`);
      }
      if (method === "DOM.scrollIntoViewIfNeeded") {
        if (sessionId === "sess-oopif-pcmap" && params?.["backendNodeId"] === 503) return {};
        if (!sessionId && params?.["backendNodeId"] === 4) return {};
        throw new Error(`scroll node not in session ${sessionId ?? "main"}`);
      }
      if (method === "Input.dispatchMouseEvent") return {};
      if (method === "DOMSnapshot.captureSnapshot") {
        if (sessionId === "sess-oopif-pcmap") return oopifSnapshot;
        if (sessionId === "sess-oopif-stripe") throw new Error("sensitive OOPIF must never be snapshotted!");
        return mainSnapshot;
      }
      if (method === "Page.getFrameTree") {
        if (sessionId === "sess-oopif-pcmap") {
          return { frameTree: { frame: { id: "F_OOPIF", parentId: "F0", url: "https://pcmap.place.naver.com/restaurant/list" } } };
        }
        return {
          frameTree: {
            frame: { id: "F0", url: "https://map.naver.com/p/search/cafe" },
            childFrames: [
              { frame: { id: "F_INPROC", parentId: "F0", url: "about:blank" } },
              { frame: { id: "F_OOPIF", parentId: "F0", url: "https://pcmap.place.naver.com/restaurant/list" } },
              { frame: { id: "F_STRIPE", parentId: "F0", url: "https://js.stripe.com/v3/elements-inner-card.html" } },
            ],
          },
        };
      }
      if (method === "Accessibility.getFullAXTree") {
        if (sessionId === "sess-oopif-pcmap") {
          return {
            nodes: [
              { backendDOMNodeId: 502, role: { value: "searchbox" }, name: { value: "Search places" } },
              { backendDOMNodeId: 503, role: { value: "link" }, name: { value: "Gangnam Espresso" } },
            ],
          };
        }
        if (sessionId === "sess-oopif-stripe") throw new Error("sensitive OOPIF must never query AX tree!");
        if (params?.["frameId"] === "F_INPROC") {
          return {
            nodes: [{ backendDOMNodeId: 8, role: { value: "button" }, name: { value: "Blank Child Button" } }],
          };
        }
        // Main frame AX tree does NOT contain child frame nodes (just like real Chromium!).
        return mainAxTree;
      }
      return {};
    },
  };

  const fakeWc = Object.assign(makeTestPreviewWebContents(777), {
    getURL: () => "https://map.naver.com/p/search/cafe",
    getTitle: () => "Naver Map",
    debugger: fakeDebugger,
  }) as unknown as Electron.WebContents;

  setFromId((id: number) => (id === 777 ? fakeWc : null));

  // Wire renderer open -> createTab + registerWebview
  manager.subscribeAgentTabRequests((req) => {
    if (req.action === "open") {
      const runtimeId = runtimeTabIdFor(req.threadKey, req.tabId)!;
      void manager.createTab(runtimeId).then(() => manager.registerWebview(runtimeId, 777));
    }
  });

  const autoPort = manager.automation.portFor(THREAD);
  const mgrReqId = (n: number) => `${manager.automation.epoch}.host-hotfix2:${n}`;
  const tabRef = (await autoPort.openAgentTab({ requestId: mgrReqId(1), url: "https://map.naver.com/p/search/cafe" })) as AgentTabRef;
  assert.ok(!("kind" in tabRef), `openAgentTab must succeed, got ${JSON.stringify(tabRef)}`);

  const obs = await autoPort.observe(tabRef);
  assert.ok(!("kind" in obs), `observe must succeed, got ${JSON.stringify(obs)}`);
  // Part 4-2 2.7: observe masks the main frame's { nodes } answer itself, before any node is copied.
  assert.equal(mainAxTree.nodes[1]?.value?.value, "\u2022".repeat(8));

  // 1. Per-child-frame AX tree: F_INPROC div got real role "button" & name "Blank Child Button" (not generic!).
  const blankBtn = obs.elements.find((el) => el.frameId === "F_INPROC" && el.backendNodeId === 8);
  assert.ok(blankBtn, "in-process about:blank child button must be observed");
  assert.equal(blankBtn.role, "button", "child frame element must get real AX role, not generic");
  assert.equal(blankBtn.name, "Blank Child Button");

  // 2. Safe OOPIF F_OOPIF (pcmap.place.naver.com) was stitched via collectSafeOopifObservations with translated bounds & real AX roles!
  const oopifFrame = obs.frames.find((f) => f.frameId === "F_OOPIF");
  assert.ok(oopifFrame && oopifFrame.omitted === undefined, `safe OOPIF must not be omitted: ${JSON.stringify(oopifFrame)}`);
  assert.equal(oopifFrame.frameAlias, "f1");
  const oopifLink = obs.elements.find((el) => el.frameId === "F_OOPIF" && el.role === "link");
  assert.ok(oopifLink, "OOPIF link must be stitched into observation");
  assert.equal(oopifLink.name, "Gangnam Espresso");
  assert.equal(oopifLink.stitchedRef, "f1e503");
  assert.equal(oopifLink.bounds?.x, 120, "OOPIF bounds.x must be translated by iframe offsetX=100");
  assert.equal(oopifLink.bounds?.y, 130, "OOPIF bounds.y must be translated by iframe offsetY=50");

  // 3. Sensitive OOPIF F_STRIPE (js.stripe.com) stayed omitted and was NEVER snapshotted!
  const stripeFrame = obs.frames.find((f) => f.frameId === "F_STRIPE");
  assert.equal(stripeFrame?.omitted, "cross_origin", "sensitive stripe OOPIF must stay omitted");
  assert.equal(obs.elements.some((el) => el.frameId === "F_STRIPE"), false);
  assert.equal(routedCalls.some((c) => c.sessionId === "sess-oopif-stripe"), false, "no CDP snapshot/AX calls on sensitive OOPIF");

  // 4. Cross-site frame node action: clicking OOPIF element routes DOM ops to sess-oopif-pcmap and dispatches mouse click at translated viewport coords (210, 142)!
  routedCalls.length = 0;
  const clickOutcome = await serveRequest(
    autoPort,
    mgrReqId(2),
    { op: "click", tabRef, target: { kind: "ref", elementRef: { frameId: "F_OOPIF", backendNodeId: 503 } } },
    60_000,
    () => 0,
  );
  assert.equal(clickOutcome.kind, "ok", `OOPIF click must succeed, got ${JSON.stringify(clickOutcome)}`);
  const scrollCall = routedCalls.find((c) => c.method === "DOM.scrollIntoViewIfNeeded" && c.sessionId === "sess-oopif-pcmap");
  assert.ok(scrollCall, "DOM.scrollIntoViewIfNeeded must route to OOPIF sessionId");
  const quadCall = routedCalls.find((c) => c.method === "DOM.getContentQuads" && c.sessionId === "sess-oopif-pcmap");
  assert.ok(quadCall, "DOM.getContentQuads must route to OOPIF sessionId");
  const mouseDown = routedCalls.find((c) => c.method === "Input.dispatchMouseEvent" && c.params?.["type"] === "mousePressed");
  assert.equal(mouseDown?.params?.["x"], 210, "mouse click x must be translated to main viewport coordinates");
  assert.equal(mouseDown?.params?.["y"], 142, "mouse click y must be translated to main viewport coordinates");

  await manager.destroy();
});

test("BD-210: adopted popup preserves isPopup/openerTabId/adopted metadata in listTabs() & tabStatus(), and listTabs() URL matches observe() URL", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const registry = createManagedPopupRegistry();
  let popupUrl = "https://postcode.map.daum.net/search?origin=https%3A%2F%2Fshop.example&token=ghp_123456789012345678901234567890123456";
  let popupClosed = false;

  const popupWc = {
    id: 950,
    isDestroyed: () => popupClosed,
    getURL: () => popupUrl,
    getTitle: () => "Daum Postcode",
    navigationHistory: { canGoBack: () => false, canGoForward: () => false },
    close: () => { popupClosed = true; },
    once: () => undefined,
  } as unknown as Electron.WebContents;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "opener-1",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        const st = {
          tabId: runtimeId, webContentsId: 501, navStatus: { kind: "Success" as const, url, title: "Checkout" },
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
      state: (id) => {
        const stored = store.get().get(id);
        if (stored) return stored;
        const popup = registry.getPopup(id);
        if (!popup || popup.webContents.isDestroyed()) return null;
        return {
          tabId: id, webContentsId: popup.webContents.id,
          navStatus: { kind: "Success" as const, url: "https://postcode.map.daum.net/search", title: "Daum Postcode" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system" as const,
          audioMuted: false, audible: false, controller: "agent" as const, capturing: false, unresponsive: false,
          downloading: false, slowLoading: false, updatedAt: "2026-12-07T00:00:00.000Z",
        };
      },
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async (id) => {
        if (id !== "popup-daum-1") return "unavailable";
        return {
          snapshot: makeSnapshot([{ url: popupUrl, frameId: "FP0", nodes: [{ type: 9, parent: -1 }, { type: 1, name: "BODY", parent: 0 }, { type: 3, parent: 1, text: "Search address" }] }]),
          ax: [],
          frameTree: { frame: { id: "FP0", url: popupUrl } },
          title: "Daum Postcode",
          cookies: [],
        };
      },
      cdp: async () => readyCdpStub(),
      listPopups: (openerTabId) => registry.listPopups(openerTabId),
      getPopup: (popupTabId) => registry.getPopup(popupTabId),
      adoptPopup: (popupTabId) => {
        registry.updatePopup?.(popupTabId, { adopted: true });
        return true;
      },
    },
  });

  const port = ports.portFor(THREAD);
  const openerRef = (await port.openAgentTab({ requestId: reqId(10), url: "https://shop.example/checkout" })) as AgentTabRef;
  const popupRecord: ManagedPopupTabRecord = {
    tabId: "popup-daum-1",
    openerTabId: openerRef.tabId,
    openerOrigin: "https://shop.example",
    url: "about:blank",
    webContents: popupWc,
    hidden: true,
    adopted: false,
    reveal: () => undefined,
    close: () => {
      popupClosed = true;
      registry.unregisterPopup("popup-daum-1");
    },
  };
  registry.registerPopup(popupRecord);

  // Adopt popup by binding it with selectTab({ tabId }).
  const adopted = await port.selectTab({ tabId: "popup-daum-1" });
  assert.ok(!("kind" in adopted));

  // 1. listTabs() MUST still preserve isPopup, openerTabId, adopted, hidden AFTER adopt!
  const afterAdoptList = await port.listTabs();
  assert.ok(!("kind" in afterAdoptList));
  const afterAdoptEntry = afterAdoptList.tabs.find((t) => t.tabId === "popup-daum-1");
  assert.ok(afterAdoptEntry, "adopted popup must appear in listTabs()");
  assert.equal(afterAdoptEntry.isPopup, true, "isPopup must be preserved after adopt");
  assert.equal(afterAdoptEntry.openerTabId, openerRef.tabId, "openerTabId must be preserved after adopt");
  assert.equal(afterAdoptEntry.adopted, true, "adopted must be true after adopt");
  assert.equal(afterAdoptEntry.hidden, true, "hidden must be preserved after adopt");

  // 2. tabStatus() MUST also preserve isPopup metadata!
  const status = await port.tabStatus(adopted.tabRef);
  assert.ok(!("kind" in status));
  assert.equal(status.isPopup, true);
  assert.equal(status.openerTabId, openerRef.tabId);
  assert.equal(status.adopted, true);

  // 3. listTabs() URL and observe() URL MUST be consistent for the popup!
  const obs = await port.observe(adopted.tabRef);
  assert.ok(!("kind" in obs));
  assert.equal(obs.url, afterAdoptEntry.url, `observe().url (${obs.url}) must match listTabs().url (${afterAdoptEntry.url})`);

  // 4. Closing adopted popup immediately removes it from listTabs() and listPopups() (BD-101 popup parity).
  const closePopupReceipt = await port.closeAgentTab(reqId(11), adopted.tabRef);
  assert.equal(closePopupReceipt.kind, "dispatched");
  const afterClosePopup = await port.listTabs();
  assert.ok(!("kind" in afterClosePopup));
  assert.equal(afterClosePopup.tabs.some((t) => t.tabId === "popup-daum-1"), false);

  ports.destroy();
});

test("BT-K09: inline PDF read() detects Chromium PDF embed / application/pdf and returns non-empty PDF text or structured metadata + tab.fetch() guidance", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const pdfUrl = "https://arxiv.org/pdf/1706.03762";
  // Simple uncompressed PDF containing readable text stream
  const samplePdf = "%PDF-1.4\n1 0 obj << /Length 44 >> stream\nBT /F1 12 Tf (Attention Is All You Need) Tj ET\nendstream endobj\n%%EOF";
  let fetchMode: "pdf_text" | "pdf_binary" | "unavailable" = "pdf_text";

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "pdf-tab",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        const st = {
          tabId: runtimeId, webContentsId: 601, navStatus: { kind: "Success" as const, url, title: "1706.03762.pdf" },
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
      observeSources: async () => ({
        snapshot: makeSnapshot([
          {
            url: pdfUrl,
            frameId: "F_PDF",
            nodes: [
              { type: 9, parent: -1 },
              { type: 1, name: "HTML", parent: 0 },
              { type: 1, name: "BODY", parent: 1 },
              { type: 1, name: "EMBED", parent: 2, attrs: { type: "application/pdf", src: "about:blank" } },
            ],
          },
        ]),
        ax: [],
        frameTree: { frame: { id: "F_PDF", url: pdfUrl } },
        title: "1706.03762.pdf",
        cookies: [],
      }),
      fetchInTab: async (_tabId, url) => {
        if (fetchMode === "unavailable") return "unavailable";
        if (fetchMode === "pdf_binary") {
          return {
            kind: "ok",
            url,
            status: 200,
            ok: true,
            contentType: "application/pdf",
            text: "%PDF-1.7\n%binary-scanned-only",
            truncated: false,
          };
        }
        return {
          kind: "ok",
          url,
          status: 200,
          ok: true,
          contentType: "application/pdf",
          text: samplePdf,
          truncated: false,
        };
      },
      cdp: async () => readyCdpStub(),
    },
  });

  const port = ports.portFor(THREAD);
  const tabRef = (await port.openAgentTab({ requestId: reqId(20), url: pdfUrl })) as AgentTabRef;

  // Case 1: readable PDF text extracted (never 0B!)
  const read1 = await serveRequest(port, reqId(21), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(read1.kind, "ok");
  const val1 = read1.value as { text: string; totalBytes: number; contentType?: string };
  assert.ok(val1.totalBytes > 0, `inline PDF read() must never return 0B, got ${val1.totalBytes}`);
  assert.ok(val1.text.includes("Attention Is All You Need"), `expected extracted PDF text, got: ${val1.text}`);
  assert.equal(val1.contentType, "application/pdf");

  // Case 2: binary/scanned PDF with no extractable text -> structured PDF metadata + byte size + tab.fetch() guidance
  fetchMode = "pdf_binary";
  const read2 = await serveRequest(port, reqId(22), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(read2.kind, "ok");
  const val2 = read2.value as { text: string; totalBytes: number; contentType?: string };
  assert.ok(val2.totalBytes > 0, "binary inline PDF must return non-empty structured guidance");
  assert.match(val2.text, /application\/pdf|PDF/i);
  assert.match(val2.text, /tab\.fetch\(/);
  assert.match(val2.text, /bytes/i);

  // Case 3: fetch unavailable -> still returns clear inline PDF metadata + tab.fetch() guidance (never 0B!)
  fetchMode = "unavailable";
  const read3 = await serveRequest(port, reqId(23), { op: "read_page", tabRef, format: "markdown" }, 60_000, () => 0);
  assert.equal(read3.kind, "ok");
  const val3 = read3.value as { text: string; totalBytes: number; contentType?: string };
  assert.ok(val3.totalBytes > 0, "inline PDF with unavailable fetch must still return non-empty PDF guidance");
  assert.match(val3.text, /tab\.fetch\(/);

  // Case 4: FlateDecode compressed PDF stream extraction works with zero external deps.
  const compressedStream = deflateSync(Buffer.from("BT /F1 12 Tf (FlateDecode Korean Map Guide) Tj ET", "latin1"));
  const compressedPdf = Buffer.concat([
    Buffer.from("%PDF-1.5\n1 0 obj << /Filter /FlateDecode /Length " + compressedStream.byteLength + " >> stream\n", "latin1"),
    compressedStream,
    Buffer.from("\nendstream endobj\n%%EOF", "latin1"),
  ]);
  assert.equal(extractInlinePdfText(compressedPdf), "FlateDecode Korean Map Guide");

  ports.destroy();
});

test("BD-101: closeAgentTab synchronously removes closed tab before resolving so listTabs() has zero 500ms ghost tabs", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let delayedRendererClose: (() => void) | undefined;

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "ghost-tab",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        const st = {
          tabId: runtimeId, webContentsId: 801, navStatus: { kind: "Success" as const, url, title: "Ghost Test" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system" as const,
          audioMuted: false, audible: false, controller: "agent" as const, capturing: false, unresponsive: false,
          downloading: false, slowLoading: false, updatedAt: "2026-12-07T00:00:00.000Z",
        };
        store.set(runtimeId, st);
        store.emitIfCurrent(runtimeId, st);
        return true;
      },
      // Simulate real Electron renderer IPC delay: does NOT synchronously remove tab from store!
      close({ threadKey, tabId }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        delayedRendererClose = () => {
          const prev = store.get().get(runtimeId);
          const next = new Map(store.get());
          next.delete(runtimeId);
          store.replace(next);
          if (prev) store.emit(runtimeId, { ...prev, webContentsId: null, navStatus: { kind: "Idle" } });
        };
        return true;
      },
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => readyCdpStub(),
    },
  });

  const port = ports.portFor(THREAD);
  const events: Array<{ kind: string; reset?: string }> = [];
  port.subscribe((ev) => events.push({ kind: ev.kind, ...(ev.kind === "state" && ev.reset ? { reset: ev.reset } : {}) }));

  const tabRef = (await port.openAgentTab({ requestId: reqId(30), url: "https://example.com/ghost" })) as AgentTabRef;
  const beforeClose = await port.listTabs();
  assert.ok(!("kind" in beforeClose));
  assert.equal(beforeClose.tabs.length, 1);

  // Close the tab — renderer IPC has NOT fired yet!
  const closed = await port.closeAgentTab(reqId(31), tabRef);
  assert.equal(closed.kind, "dispatched");

  // Immediately after closeAgentTab resolves: listTabs() MUST have 0 tabs!
  const immediatelyAfter = await port.listTabs();
  assert.ok(!("kind" in immediatelyAfter));
  assert.equal(immediatelyAfter.tabs.length, 0, `closed tab must NOT appear as a ghost in listTabs(), got: ${JSON.stringify(immediatelyAfter.tabs)}`);

  // Subsequent ops on the closed tab must immediately refuse with tab_closed
  const statusAfter = await port.tabStatus(tabRef);
  assert.ok("kind" in statusAfter && statusAfter.reason === "tab_closed");

  // Delayed renderer IPC firing later must be a clean no-op (no double closed event)
  await flush();
  const closedEventsBefore = events.filter((e) => e.reset === "closed").length;
  assert.equal(closedEventsBefore, 1, "exactly one closed event emitted");
  delayedRendererClose?.();
  await flush();
  assert.equal(events.filter((e) => e.reset === "closed").length, 1, "delayed renderer cleanup must not double-emit closed");

  ports.destroy();
});

test("Part 4-2 2.7: OOPIF routing masks password glyph runs in every Accessibility.* answer, frozen answers included", async () => {
  const MASK = "\u2022".repeat(8);
  const protectedTree = (): unknown =>
    Object.freeze({
      nodes: Object.freeze([
        Object.freeze({
          nodeId: "1",
          value: Object.freeze({ type: "string", value: "\u25CF".repeat(11) }),
          properties: Object.freeze([{ name: "protected", value: { value: true } }]),
        }),
      ]),
    });
  const debuggerOf: FlattenedDebugger = {
    sendCommand: async (method) => (method.startsWith("Accessibility.") || method === "DOM.describeNode" ? protectedTree() : {}),
    on: () => undefined,
    off: () => undefined,
  };
  const router = createOopifRouter();
  router.setInProcessFrames("tab-1", ["child-1"]);
  const valueOf = (res: unknown): unknown => (res as { nodes: Array<{ value: { value: string } }> }).nodes[0]?.value.value;
  assert.equal(valueOf(await router.sendForFrame("tab-1", debuggerOf, "Accessibility.getFullAXTree", {}, undefined)), MASK);
  assert.equal(valueOf(await router.sendForFrame("tab-1", debuggerOf, "Accessibility.queryAXTree", {}, "child-1")), MASK);
  assert.equal(valueOf(await router.sendForFrame("tab-1", debuggerOf, "DOM.describeNode", {}, undefined)), "\u25CF".repeat(11));

  const snapshot = {
    strings: ["root", "https://a.test/", "child-1", "https://a.test/frame"],
    documents: [
      { frameId: 0, documentURL: 1, nodes: {} },
      { frameId: 2, documentURL: 3, nodes: {} },
    ],
  } as unknown as DomSnapshot;
  const frameTree: FrameTreeNode = {
    frame: { id: "root", url: "https://a.test/" },
    childFrames: [{ frame: { id: "child-1", parentId: "root", url: "https://a.test/frame" } }],
  };
  const childNodes = await collectChildFrameAxNodes(async () => protectedTree(), snapshot, frameTree);
  assert.equal(childNodes.length, 1);
  assert.equal(childNodes[0]?.frameId, "child-1");
  assert.equal((childNodes[0] as { value?: { value?: unknown } } | undefined)?.value?.value, MASK);
});
