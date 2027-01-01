// discipline-allow: test-no-duplicate-sibling-file split from oversized monolith test file to stay under line budget
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { body, snapshot } from "./testing/browserSnapshot.test.harness.ts";
import { isSensitiveField } from "@goat2/secret-redaction";
import { createPreviewManager } from "../Manager.ts";
import { createManagedPopupRegistry } from "../PopupLifecycle.ts";
import { makeTestPort, makeTestPreviewWebContents } from "../../test-fixtures/previewTestkit.ts";
import { serveRequest } from "../../screen/ScreenRelay.ts";
import { runtimeTabIdFor } from "./AutomationPorts.ts";
import { scrubPopupUrl } from "./AutomationPopupBridge.ts";
import { isSensitiveOopifOrigin } from "./Observation.ts";
import { buildObservationDraft, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { collectChildFrameAxNodes, createOopifRouter, type FlattenedDebugger } from "./OopifRouting.ts";

const THREAD = "local:thread-hotfix2";
const mapUrl = "https://map.naver.com/p/search/cafe";
const places = "https://pcmap.place.naver.com/restaurant/list";
const stripe = "https://js.stripe.com/v3/elements-inner-card.html";

type Command = Parameters<FlattenedDebugger["sendCommand"]>;
function debuggerFixture(answer: (method: string, params: Command[1], sessionId: Command[2],
  attach: (session: string, id: string, url: string, parentId?: string, parentSession?: string) => void) => unknown) {
  const listeners = new Set<Parameters<FlattenedDebugger["on"]>[1]>();
  const calls: Array<{ method: string; params: Command[1]; sessionId: Command[2] }> = [];
  let attached = false;
  const dbg = {
    isAttached: () => attached,
    attach: () => { attached = true; },
    detach: () => { attached = false; },
    on: (event, fn) => event === "message" && listeners.add(fn),
    off: (event, fn) => event === "message" && listeners.delete(fn),
    async sendCommand(method, params, sessionId) {
      calls.push({ method, params, sessionId });
      return answer(method, params, sessionId, (child, targetId, url, parentFrameId, parentSession) => {
        const targetInfo = { targetId, type: "iframe", url, ...(parentFrameId && { parentFrameId }) };
        const event = { sessionId: child, targetInfo, ...(!parentFrameId && { waitingForDebugger: false }) };
        for (const fn of listeners) fn({}, "Target.attachedToTarget", event, parentSession);
      });
    },
  } satisfies FlattenedDebugger & { isAttached(): boolean; attach(): void; detach(): void };
  return { dbg, calls };
}

function tree(id: string, url: string, ...children: FrameTreeNode[]): FrameTreeNode {
  return {
    frame: { id, url },
    ...(children.length && { childFrames: children.map(c => ({ ...c, frame: { ...c.frame, parentId: id } })) }),
  };
}

function embeddedFrames(url: string, text: string, children: ReturnType<typeof body>[], ids?: string[]) {
  return snapshot([
    body("F0", url, { type: 3, parent: 1, text }, ...children.map((_, i) => ({
      type: 1 as const, parent: 1, name: "IFRAME", contentDoc: i + 1, ...(ids && { attrs: { id: ids[i]! } }),
    }))),
    ...children,
  ]);
}

const textFrame = (id: string, url: string, text: string) => body(id, url, { type: 3, parent: 1, text });

test("BD-201 (ObservationDraftBuilder): walks same-process non-sensitive cross-origin pcmap and about:blank/srcdoc child frames while fencing sensitive origins", () => {
  const children = [
    body("F_PCMAP", places + "?query=cafe", { type: 1, name: "BUTTON", parent: 1 },
      { type: 3, parent: 2, text: "Blue Bottle Gangnam" }),
    textFrame("F_BLANK", "about:blank", "Inline Blank Widget"),
    textFrame("F_SRCDOC", "about:srcdoc", "Inline Srcdoc Card"),
    textFrame("F_PAY", "https://pay.naver.com/checkout", "SECRET_PAY_TOKEN"),
    textFrame("F_IDP", "https://accounts.google.com/gsi/iframe", "SECRET_IDP_EMAIL"),
  ];
  const snap = embeddedFrames(mapUrl, "Naver Map Header", children,
    ["searchIframe", "blankChild", "srcdocChild", "payChild", "idpChild"]);
  const frameTree = tree("F0", mapUrl, ...children.map(c => tree(c.frameId, c.url)));
  const { draft } = buildObservationDraft({
    ref: { threadId: THREAD, tabId: "tab-1", generation: 1 }, surfaceGeneration: 1,
    title: "Naver Map", snapshot: snap, ax: [], frameTree, isSensitiveField,
  });
  const texts = draft.elements.filter(el => el.role === "text").map(el => el.text);
  for (const [id, text, safe] of [
    ["F_PCMAP", "Blue Bottle Gangnam", true], ["F_BLANK", "Inline Blank Widget", true],
    ["F_SRCDOC", "Inline Srcdoc Card", true], ["F_PAY", "SECRET_PAY_TOKEN", false],
    ["F_IDP", "SECRET_IDP_EMAIL", false],
  ] as const) {
    const frame = draft.frames.find(f => f.frameId === id);
    assert.ok(frame, id);
    assert.equal(frame.omitted, safe ? undefined : "cross_origin", id);
    if (safe) assert.ok(texts.includes(text), id);
    else assert.ok(!JSON.stringify(draft).includes(text), id);
  }
});

test("P0-1 (ObservationDraftBuilder & collectChildFrameAxNodes): sensitive, opaque, or missing ancestors block about:blank and about:srcdoc children", async () => {
  // The snapshot references every document directly, even when the frame tree nests or omits it.
  const blocked = [
    ["F_STRIPE", "https://js.stripe.com/v3/elements", "STRIPE_CARD_SECRET"],
    ["F_STRIPE_BLANK", "about:blank", "LEAK_FROM_STRIPE_BLANK_CHILD"],
    ["F_STRIPE_SRCDOC", "about:srcdoc", "LEAK_FROM_STRIPE_SRCDOC_GRANDCHILD"],
    ["F_OPAQUE", "data:text/html,<p>opaque</p>", "OPAQUE_PARENT_TEXT"],
    ["F_OPAQUE_BLANK", "about:blank", "LEAK_FROM_OPAQUE_BLANK_CHILD"],
    ["F_ORPHAN_BLANK", "about:blank", "LEAK_FROM_ORPHAN_BLANK"],
  ] as const;
  const snap = embeddedFrames("https://shop.example/checkout", "Checkout Main",
    blocked.map(([id, url, text]) => textFrame(id, url, text)));
  const frameTree = tree("F0", "https://shop.example/checkout",
    tree("F_STRIPE", "https://js.stripe.com/v3/elements",
      tree("F_STRIPE_BLANK", "about:blank", tree("F_STRIPE_SRCDOC", "about:srcdoc"))),
    tree("F_OPAQUE", "data:text/html,<p>opaque</p>", tree("F_OPAQUE_BLANK", "about:blank")));
  const { draft } = buildObservationDraft({
    ref: { threadId: THREAD, tabId: "tab-sec", generation: 1 }, surfaceGeneration: 1,
    title: "Checkout", snapshot: snap, ax: [], frameTree, isSensitiveField,
  });
  const json = JSON.stringify(draft);
  for (const [id, , secret] of blocked) {
    assert.ok(!json.includes(secret), id);
    assert.equal(draft.frames.find(frame => frame.frameId === id)?.omitted, "cross_origin", id);
  }
  const axQueriedFrames: string[] = [];
  await collectChildFrameAxNodes(async (method, params) => {
    const id = params?.["frameId"];
    if (method === "Accessibility.getFullAXTree" && typeof id === "string") axQueriedFrames.push(id);
    return { nodes: [] };
  }, snap, frameTree);
  assert.deepEqual(axQueriedFrames, [], "no AX queries for sensitive or opaque descendants");
});

test("BD-201 (Manager + AutomationPorts + ScreenTabOps): per-child-frame AX roles, OOPIF collectSafeOopifObservations, sensitive fence, and frameId->sessionId action routing", async (t) => {
  const { port: previewPort, setFromId } = makeTestPort("darwin");
  const manager = createPreviewManager(previewPort, { egress: { dnsCheck: false } });
  t.after(() => manager.destroy());
  const mainSnapshot = snapshot([
    body("F0", mapUrl,
      { type: 1, name: "IFRAME", parent: 1, attrs: { id: "blankIframe" }, contentDoc: 1 },
      { type: 1, name: "IFRAME", parent: 1, attrs: { id: "searchIframe", name: "searchIframe" }, bounds: [100, 50, 400, 600] },
      { type: 1, name: "IFRAME", parent: 1, attrs: { id: "stripeIframe" }, bounds: [100, 700, 300, 100] }),
    body("F_INPROC", "about:blank", { type: 1, name: "DIV", parent: 1, attrs: { role: "button" } }),
  ]);
  const oopifSnapshot = snapshot([body("F_OOPIF", places,
    { type: 1, name: "INPUT", parent: 1, attrs: { type: "search", placeholder: "Search places" }, bounds: [20, 30, 200, 32] },
    { type: 1, name: "DIV", parent: 1, attrs: { role: "link" }, bounds: [20, 80, 180, 24] },
    { type: 3, parent: 3, text: "Gangnam Espresso", bounds: [20, 80, 180, 24] })], 500);
  const mainAxTree = {
    nodes: [
      { backendDOMNodeId: 2, role: { value: "main" }, name: { value: "Map" } },
      { backendDOMNodeId: 9_999, role: { value: "textbox" }, name: { value: "Password" }, value: { value: "\u25CF".repeat(6) }, properties: [{ name: "protected", value: { value: true } }] },
    ],
  };
  const { dbg, calls } = debuggerFixture((method, params, sessionId, attach) => {
    if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
    if (method === "Performance.getMetrics") return { metrics: [{ name: "Nodes", value: 25 }] };
    if (method === "Network.getCookies") return { cookies: [] };
    if (method === "Target.setAutoAttach") {
      if (params?.["autoAttach"] === true) {
        attach("sess-oopif-pcmap", "F_OOPIF", places, "F0");
        attach("sess-oopif-stripe", "F_STRIPE", stripe, "F0");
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
    if (method === "Page.createIsolatedWorld" || String(params?.["expression"]).includes("px-captcha")) return { executionContextId: 1, result: { value: false } };
    if (method === "Page.getFrameTree") {
      if (sessionId === "sess-oopif-pcmap") {
        return { frameTree: { frame: { id: "F_OOPIF", parentId: "F0", url: places } } };
      }
      return { frameTree: tree("F0", mapUrl, tree("F_INPROC", "about:blank"),
        tree("F_OOPIF", places), tree("F_STRIPE", stripe)) };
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
  });
  const fakeWc = Object.assign(makeTestPreviewWebContents(777), {
    getURL: () => mapUrl,
    getTitle: () => "Naver Map",
    debugger: dbg,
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
  const tabRef = await autoPort.openAgentTab({ requestId: mgrReqId(1), url: mapUrl });
  assert.ok(!("kind" in tabRef), `openAgentTab must succeed, got ${JSON.stringify(tabRef)}`);
  const obs = await autoPort.observe(tabRef);
  assert.ok(!("kind" in obs), `observe must succeed, got ${JSON.stringify(obs)}`);
  assert.equal(mainAxTree.nodes[1]?.value?.value, "\u2022".repeat(8));
  const blankBtn = obs.elements.find((el) => el.frameId === "F_INPROC" && el.backendNodeId === 8);
  assert.ok(blankBtn, "in-process about:blank child button must be observed");
  assert.equal(blankBtn.role, "button", "child frame element must get real AX role, not generic");
  assert.equal(blankBtn.name, "Blank Child Button");
  const oopifFrame = obs.frames.find((f) => f.frameId === "F_OOPIF");
  assert.ok(oopifFrame && oopifFrame.omitted === undefined, `safe OOPIF must not be omitted: ${JSON.stringify(oopifFrame)}`);
  assert.equal(oopifFrame.frameAlias, "f1");
  const oopifLink = obs.elements.find((el) => el.frameId === "F_OOPIF" && el.role === "link");
  assert.ok(oopifLink, "OOPIF link must be stitched into observation");
  assert.equal(oopifLink.name, "Gangnam Espresso");
  assert.equal(oopifLink.stitchedRef, "f1e503");
  assert.equal(oopifLink.bounds?.x, 120, "OOPIF bounds.x must be translated by iframe offsetX=100");
  assert.equal(oopifLink.bounds?.y, 130, "OOPIF bounds.y must be translated by iframe offsetY=50");
  const stripeFrame = obs.frames.find((f) => f.frameId === "F_STRIPE");
  assert.equal(stripeFrame?.omitted, "cross_origin", "sensitive stripe OOPIF must stay omitted");
  assert.equal(obs.elements.some((el) => el.frameId === "F_STRIPE"), false);
  assert.equal(calls.some((c) => c.sessionId === "sess-oopif-stripe"), false, "no CDP snapshot/AX calls on sensitive OOPIF");

  calls.length = 0;
  const clickOutcome = await serveRequest(
    autoPort,
    mgrReqId(2),
    { op: "click", tabRef, target: { kind: "ref", elementRef: { frameId: "F_OOPIF", backendNodeId: 503 } } },
    60_000,
    () => 0,
  );
  assert.equal(clickOutcome.kind, "ok", `OOPIF click must succeed, got ${JSON.stringify(clickOutcome)}`);
  const scrollCall = calls.find((c) => c.method === "DOM.scrollIntoViewIfNeeded" && c.sessionId === "sess-oopif-pcmap");
  assert.ok(scrollCall, "DOM.scrollIntoViewIfNeeded must route to OOPIF sessionId");
  const quadCall = calls.find((c) => c.method === "DOM.getContentQuads" && c.sessionId === "sess-oopif-pcmap");
  assert.ok(quadCall, "DOM.getContentQuads must route to OOPIF sessionId");
  const mouseDown = calls.find((c) => c.method === "Input.dispatchMouseEvent" && c.params?.["type"] === "mousePressed");
  assert.equal(mouseDown?.params?.["x"], 210, "mouse click x must be translated to main viewport coordinates");
  assert.equal(mouseDown?.params?.["y"], 142, "mouse click y must be translated to main viewport coordinates");
});

const REF = { threadId: "local:b5", tabId: "tab-b5", generation: 1 } as const;
const baseDraft = {
  ref: REF,
  surfaceGeneration: 1,
  url: "https://app.example/",
  title: "App",
  frames: [{ frameId: "F0", parentFrameId: null, url: "https://app.example/" }],
  elements: [],
};

test("B5.1: recursive depth >= 2 OOPIF attachment sums ancestor offsets, scrolls top-down, fences sensitive descendants, and avoids autoAttach thrash", async () => {
  const router = createOopifRouter();
  const button = (id: string, url: string, bounds: [number, number, number, number], text: string, base: number) =>
    snapshot([body(id, url, { type: 1, name: "BUTTON", parent: 1, bounds }, { type: 3, parent: 2, text })], base, true);
  const snapDepth1 = button("F1", "https://embed.example/level1", [10, 10, 80, 24], "Level 1 Button", 100);
  const snapDepth2 = button("F2", "https://deep.example/level2", [5, 8, 90, 24], "Level 2 Deep Button", 200);
  const { dbg, calls } = debuggerFixture((method, params, sessionId, attach) => {
    if (method === "Target.setAutoAttach" && params?.["autoAttach"] === true) {
      if (!sessionId) {
        // Root attaches depth-1 OOPIF F1
        attach("S1", "F1", "https://embed.example/level1", "F0");
      } else if (sessionId === "S1") {
        // Depth-1 OOPIF F1 attaches depth-2 safe OOPIF F2 and depth-2 sensitive OOPIF F_PAY
        attach("S2", "F2", "https://deep.example/level2", "F1", "S1");
        attach("S_PAY", "F_PAY", "https://pay.example/checkout", "F1", "S1");
      }
      return {};
    }
    if (method === "DOM.getFrameOwner") {
      if (params?.["frameId"] === "F1" && !sessionId) return { backendNodeId: 11 };
      if (params?.["frameId"] === "F2" && sessionId === "S1") return { backendNodeId: 22 };
      if (params?.["frameId"] === "F_PAY" && sessionId === "S1") return { backendNodeId: 33 };
      return {};
    }
    if (method === "DOM.describeNode") return { node: { attributes: ["id", "nested-frame"] } };
    if (method === "DOM.getBoxModel") {
      // F1 sits at (100, 50) inside F0; F2 sits at (30, 40) inside F1 -> cumulative (130, 90).
      if (params?.["backendNodeId"] === 11 && !sessionId) {
        return { model: { content: [100, 50, 500, 50, 500, 400, 100, 400] } };
      }
      if (params?.["backendNodeId"] === 22 && sessionId === "S1") {
        return { model: { content: [30, 40, 330, 40, 330, 240, 30, 240] } };
      }
      if (params?.["backendNodeId"] === 33 && sessionId === "S1") {
        return { model: { content: [10, 10, 210, 10, 210, 110, 10, 110] } };
      }
    }
    if (method === "DOMSnapshot.captureSnapshot") {
      if (sessionId === "S1") return snapDepth1;
      if (sessionId === "S2") return snapDepth2;
      throw new Error("Sensitive OOPIF must never be snapshotted");
    }
    if (method === "Accessibility.getFullAXTree") {
      if (sessionId === "S1") return { nodes: [{ backendDOMNodeId: 102, role: { value: "button" }, name: { value: "Level 1 Button" } }] };
      if (sessionId === "S2") return { nodes: [{ backendDOMNodeId: 202, role: { value: "button" }, name: { value: "Level 2 Deep Button" } }] };
      return { nodes: [] };
    }
    if (method === "Page.getFrameTree") {
      if (sessionId === "S1") return { frameTree: { frame: { id: "F1", parentId: "F0", url: "https://embed.example/level1" } } };
      if (sessionId === "S2") return { frameTree: { frame: { id: "F2", parentId: "F1", url: "https://deep.example/level2" } } };
    }
    if (method === "Network.getCookies") return { cookies: [] };
    if (method === "DOM.getContentQuads" && sessionId === "S2") {
      // Local quad (5, 8) -> (95, 32) in F2 should translate by +(130, 90) -> (135, 98)..(225, 122).
      return { quads: [[5, 8, 95, 8, 95, 32, 5, 32]] };
    }
    if (method === "DOM.scrollIntoViewIfNeeded") return {};
    return {};
  });
  const frameTree = tree("F0", "https://app.example/",
    tree("F1", "https://embed.example/level1",
      tree("F2", "https://deep.example/level2"), tree("F_PAY", "https://pay.example/checkout")));
  const stitcher = router.createOopifStitcher("tab-1", dbg, frameTree);
  const stitched = await stitcher(baseDraft);

  // Depth-1 and depth-2 buttons are both stitched with cumulative viewport bounds.
  const deepBtn = stitched.draft.elements.find((e) => e.frameId === "F2" && e.role === "button");
  assert.ok(deepBtn, "depth-2 OOPIF button must be observed");
  assert.equal(deepBtn.name, "Level 2 Deep Button");
  assert.deepEqual(deepBtn.bounds, { x: 135, y: 98, width: 90, height: 24 });

  // Sensitive depth-2 OOPIF is excluded and never recursed into.
  const payFrame = stitched.draft.frames.find((f) => f.frameId === "F_PAY");
  assert.equal(payFrame?.omitted, "cross_origin");
  assert.equal(calls.some((c) => c.sessionId === "S_PAY"), false);

  // No autoAttach disable thrash or per-frame Accessibility.disable.
  assert.equal(calls.some((c) => c.method === "Target.setAutoAttach" && c.params?.["autoAttach"] === false), false);
  assert.equal(calls.some((c) => c.method === "Accessibility.disable"), false);

  // Action routing on depth-2 frame translates quads by full ancestor offset (100+30, 50+40) and scrolls ancestors top-down.
  const quads = (await router.sendForFrame("tab-1", dbg, "DOM.getContentQuads", { backendNodeId: 202 }, "F2")) as { quads: number[][] };
  assert.deepEqual(quads.quads[0], [135, 98, 225, 98, 225, 122, 135, 122]);

  calls.length = 0;
  await router.sendForFrame("tab-1", dbg, "DOM.scrollIntoViewIfNeeded", { backendNodeId: 202 }, "F2");
  const scrollCalls = calls.filter(c => c.method === "DOM.scrollIntoViewIfNeeded");
  assert.deepEqual(scrollCalls.map(c => [c.sessionId ?? "root", c.params?.["backendNodeId"]]),
    [["root", 11], ["S1", 22], ["S2", 202]]);
  router.clearTab("tab-1");
});

test("B5.4: FQDN trailing-dot fencing, persistent OOPIF re-observe + sensitive detach, sensitive in-process parent, and in-process alias inside depth-2 OOPIF", async () => {
  // Trailing DNS dots must never bypass sensitive-origin fencing
  assert.equal(isSensitiveOopifOrigin("https://accounts.google.com./signin"), true);
  assert.equal(isSensitiveOopifOrigin("https://stripe.com./v3/"), true);
  assert.equal(isSensitiveOopifOrigin("https://app.example./dashboard"), false);
  let attachRun = 0;
  const { dbg, calls } = debuggerFixture((method, params, sessionId, attach) => {
    if (method === "Target.setAutoAttach") {
      if (!sessionId && attachRun === 0) {
        attachRun += 1;
        attach("S_OK", "F_OK", "https://embed.example/frame");
        attach("S_SENS", "F_SENS", "https://accounts.google.com./embed");
        attach("S_DEEP", "F_DEEP", "https://safe-child.example/inner");
      }
      return {};
    }
    if (method === "Page.getFrameTree" && sessionId === "S_OK") {
      return { frameTree: tree("F_OK", "https://embed.example/frame", tree("F_INPROC_IN_OK", "https://embed.example/sub")) };
    }
    if (method === "DOM.getFrameOwner" && !sessionId) {
      if (params?.["frameId"] === "F_OK") return { backendNodeId: 50 };
      return { backendNodeId: 0 };
    }
    if (method === "DOM.getBoxModel" && !sessionId && params?.["backendNodeId"] === 50) {
      return { model: { content: [100, 200, 500, 200, 500, 600, 100, 600] } };
    }
    if (method === "DOMSnapshot.captureSnapshot" && sessionId === "S_OK") {
      return snapshot([
        body("F_OK", "https://embed.example/frame",
          { type: 1, name: "BUTTON", parent: 1, bounds: [10, 10, 80, 30] },
          { type: 1, name: "IFRAME", parent: 1, bounds: [0, 50, 300, 200], contentDoc: 1 }),
        body("F_INPROC_IN_OK", "https://embed.example/sub",
          { type: 1, name: "BUTTON", parent: 1, bounds: [20, 30, 80, 30] }),
      ], 1, true);
    }
    if (method === "Accessibility.getFullAXTree") {
      if (sessionId === "S_OK") {
        return {
          nodes: [
            { backendDOMNodeId: 3, frameId: "F_OK", role: { value: "button" }, name: { value: "Outer OK" } },
            { backendDOMNodeId: 7, frameId: "F_INPROC_IN_OK", role: { value: "button" }, name: { value: "Subframe OK" } },
          ],
        };
      }
      return { nodes: [] };
    }
    if (method === "Network.getCookies") return { cookies: [] };
    if (method === "DOM.getContentQuads" && sessionId === "S_OK") {
      return { quads: [[20, 30, 100, 30, 100, 60, 20, 60]] };
    }
    return {};
  });
  const router = createOopifRouter();
  const rootTree = tree("F0", "https://app.example/",
    tree("F_OK", "https://embed.example/frame"), tree("F_SENS", "https://accounts.google.com./embed"),
    tree("F_INPROC_SENS", "https://pay.example/wrap", tree("F_DEEP", "https://safe-child.example/inner")));
  // First observe: F_OK + F_INPROC_IN_OK captured, F_SENS & F_DEEP fenced and detached!
  const first = await router.createOopifStitcher("tab-r1", dbg, rootTree)(baseDraft);
  assert.ok(first.draft.elements.some((e) => e.frameId === "F_OK"));
  assert.ok(first.draft.elements.some((e) => e.frameId === "F_INPROC_IN_OK"));
  assert.ok(!first.draft.elements.some((e) => e.frameId === "F_SENS" || e.frameId === "F_DEEP"));
  const detached = calls
    .filter((c) => c.method === "Target.detachFromTarget")
    .map((c) => c.params?.["sessionId"]);
  assert.ok(detached.includes("S_SENS"), `S_SENS must be detached: ${JSON.stringify(detached)}`);
  assert.ok(detached.includes("S_DEEP"), `S_DEEP under sensitive in-process parent must be detached: ${JSON.stringify(detached)}`);

  // Second observe: persistent S_OK is still collected without Chromium re-firing Target.attachedToTarget!
  const second = await router.createOopifStitcher("tab-r1", dbg, rootTree)(baseDraft);
  assert.ok(second.draft.elements.some((e) => e.frameId === "F_OK"));
  assert.ok(second.draft.elements.some((e) => e.frameId === "F_INPROC_IN_OK"));

  // Action routing on in-process subframe F_INPROC_IN_OK (nested in OOPIF F_OK) still accumulates F_OK's (100, 200) offset!
  const quads = (await router.sendForFrame("tab-r1", dbg, "DOM.getContentQuads", { backendNodeId: 6 }, "F_INPROC_IN_OK")) as {
    quads: number[][];
  };
  assert.deepEqual(quads.quads[0], [120, 230, 200, 230, 200, 260, 120, 260]);

  // Same-site navigation of persistent OOPIF S_OK to a sensitive subdomain (stale entry.url still https://embed.example/frame)
  // must be fenced and detached immediately on the next observe!
  const navigatedTree = tree("F0", "https://app.example/", tree("F_OK", "https://pay.embed.example/checkout"));
  const third = await router.createOopifStitcher("tab-r1", dbg, navigatedTree)(baseDraft);
  assert.ok(!third.draft.elements.some((e) => e.frameId === "F_OK" || e.frameId === "F_INPROC_IN_OK"));
  const detachedAfterNav = calls
    .filter((c) => c.method === "Target.detachFromTarget")
    .map((c) => c.params?.["sessionId"]);
  assert.ok(detachedAfterNav.includes("S_OK"), `S_OK must be detached after same-site nav to sensitive subdomain: ${JSON.stringify(detachedAfterNav)}`);
  router.clearTab("tab-r1");
});

test("P1-4 (OopifRouting): fails closed on unknown/detached/sensitive frameId, detaches sessions on drop/clear/replace, and does not retry stale backendNodeId", async () => {
  const router = createOopifRouter();
  let attachSeq = 0;
  let failMode: "none" | "stale_node" | "session_detached" = "none";
  let sessionDetachedOnce = false;
  const { dbg, calls } = debuggerFixture((method, params, sessionId) => {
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
  });
  router.setInProcessFrames("tab-1", ["F0", "F_SAFE_CHILD"]);
  router.setTabRoutes("tab-1", [{
    frameId: "F_OOPIF", targetId: "T_OOPIF", parentFrameId: "F0", origin: "https://pcmap.place.naver.com",
    ownerBackendNodeId: 99, offsetX: 10, offsetY: 20,
  }]);
  const quads = (frame: string, backendNodeId: number) =>
    router.sendForFrame("tab-1", dbg, "DOM.getContentQuads", { backendNodeId }, frame);
  const detachments = () => calls.filter(c => c.method === "Target.detachFromTarget").map(c => c.params?.["sessionId"]);
  for (const id of ["F_UNKNOWN", "F_STRIPE"]) await assert.rejects(() => quads(id, 7), /frame/i);
  assert.equal(calls.length, 0, `unknown/sensitive frameIds must never send CDP commands to main frame, sent: ${JSON.stringify(calls)}`);
  await quads("F_SAFE_CHILD", 7);
  assert.equal(calls.length, 1);
  assert.equal(calls[0]?.sessionId, undefined);
  failMode = "stale_node";
  await assert.rejects(() => quads("F_OOPIF", 404), /Could not find node/);
  assert.equal(attachSeq, 1, "stale backendNodeId must not trigger attach retry");
  assert.deepEqual(detachments(), []);
  failMode = "session_detached";
  const recovered = await quads("F_OOPIF", 505) as { quads: number[][] };
  assert.equal(attachSeq, 2);
  assert.deepEqual(detachments(), ["sess-1"]);
  assert.deepEqual(recovered.quads[0]?.slice(0, 2), [15, 25]);
  router.clearTab("tab-1");
  assert.deepEqual(detachments(), ["sess-1", "sess-2"]);
});

test("P2 polish: scrubPopupUrl strips query/fragment on non-http(s) URLs and popup unregister clears OOPIF sessions", async () => {
  assert.equal(scrubPopupUrl("about:blank?code=SECRET_OAUTH#access_token=XYZ"), "about:blank");
  assert.equal(scrubPopupUrl("myapp://callback?token=SECRET#frag"), "myapp://callback");
  assert.equal(scrubPopupUrl("https://auth.example/cb?code=123#tok=456"), "https://auth.example/cb");
  const router = createOopifRouter();
  const { dbg, calls } = debuggerFixture(method =>
    method === "Target.attachToTarget" ? { sessionId: "popup-sess-1" } : {});
  const registry = createManagedPopupRegistry({ onUnregister: id => router.clearTab(id) });
  router.setTabRoutes("tab:popup:1", [
    { frameId: "F_POP_OOPIF", targetId: "T_POP", parentFrameId: "F0", origin: "https://postcode.map.daum.net", offsetX: 0, offsetY: 0 },
  ]);
  await router.sendForFrame("tab:popup:1", dbg, "DOM.scrollIntoViewIfNeeded", { backendNodeId: 1 }, "F_POP_OOPIF");
  registry.registerPopup({
    tabId: "tab:popup:1", openerTabId: "tab", openerOrigin: "https://shop.example",
    webContents: {} as never, url: "https://postcode.map.daum.net/search",
    hidden: true, adopted: false, reveal: () => undefined, close: () => undefined,
  });
  registry.unregisterPopup("tab:popup:1");
  assert.deepEqual(calls.filter(c => c.method === "Target.detachFromTarget").map(c => c.params?.["sessionId"]), ["popup-sess-1"]);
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
  const { dbg: debuggerOf } = debuggerFixture(method =>
    method.startsWith("Accessibility.") || method === "DOM.describeNode" ? protectedTree() : {});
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
  const frameTree = tree("root", "https://a.test/", tree("child-1", "https://a.test/frame"));
  const childNodes = await collectChildFrameAxNodes(async () => protectedTree(), snapshot, frameTree);
  assert.equal(childNodes.length, 1);
  assert.equal(childNodes[0]?.frameId, "child-1");
  assert.equal((childNodes[0] as { value?: { value?: unknown } } | undefined)?.value?.value, MASK);
});
