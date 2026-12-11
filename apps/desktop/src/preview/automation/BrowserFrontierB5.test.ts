// B5 Frontier Browser tests:
// - Recursive depth >= 2 OOPIF attachment, cumulative ancestor offset chain, sensitive fencing, no autoAttach thrash.
// - Revived ELEMENT_STATES (offscreen, occluded via paint-order culling, focused, active, pointer, mixed,
//   disabled, checked, selected, expanded, collapsed, readonly, required, invalid, modal) + canvas role.
// - Unified role selector matching (case-insensitive substring default, NFC normalization, exact, RegExp).
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { buildObservationDraft, type AxNode, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { createOopifRouter, type FlattenedDebugger } from "./OopifRouting.ts";
import type { Observation } from "./Observation.ts";
import { findByRoleSelector, parseRoleSelector } from "../../screen/ScreenTabVerify.ts";

const REF = { threadId: "local:b5", tabId: "tab-b5", generation: 1 } as const;

type RichSpec = {
  type: 1 | 3 | 9;
  name?: string;
  parent: number;
  attrs?: Record<string, string>;
  text?: string;
  value?: string;
  bounds?: [number, number, number, number];
  paintOrder?: number;
  styles?: {
    visibility?: string;
    security?: string;
    modify?: string;
    cursor?: string;
    pointerEvents?: string;
    opacity?: string;
    position?: string;
    backgroundColor?: string;
  };
};

function makeRichSnapshot(
  docs: Array<{ url: string; frameId: string; scrollOffsetX?: number; scrollOffsetY?: number; nodes: RichSpec[] }>,
  backendBase = 1,
): DomSnapshot {
  const strings: string[] = [];
  const idx = new Map<string, number>();
  const s = (val: string) => {
    const existing = idx.get(val);
    if (existing !== undefined) return existing;
    strings.push(val);
    idx.set(val, strings.length - 1);
    return strings.length - 1;
  };
  let backend = backendBase;
  return {
    strings,
    documents: docs.map((doc) => {
      const nodeIndex: number[] = [];
      const styles: number[][] = [];
      const bounds: number[][] = [];
      const text: number[] = [];
      const paintOrders: number[] = [];
      const inputValue = { index: [] as number[], value: [] as number[] };
      doc.nodes.forEach((n, i) => {
        if (n.value !== undefined) {
          inputValue.index.push(i);
          inputValue.value.push(s(n.value));
        }
        if (n.type === 1 || n.type === 3) {
          nodeIndex.push(i);
          styles.push([
            s(n.styles?.visibility ?? "visible"),
            s(n.styles?.security ?? "none"),
            s(n.styles?.modify ?? "read-only"),
            s(n.styles?.cursor ?? "auto"),
            s(n.styles?.pointerEvents ?? "auto"),
            s(n.styles?.opacity ?? "1"),
            s(n.styles?.position ?? "static"),
            s(n.styles?.backgroundColor ?? "transparent"),
          ]);
          bounds.push(n.bounds ?? [10, i * 20, 120, 20]);
          text.push(n.type === 3 ? s(n.text ?? "") : -1);
          paintOrders.push(n.paintOrder ?? i + 1);
        }
      });
      return {
        documentURL: s(doc.url),
        frameId: s(doc.frameId),
        ...(doc.scrollOffsetX !== undefined ? { scrollOffsetX: doc.scrollOffsetX } : {}),
        ...(doc.scrollOffsetY !== undefined ? { scrollOffsetY: doc.scrollOffsetY } : {}),
        nodes: {
          parentIndex: doc.nodes.map((n) => n.parent),
          nodeType: doc.nodes.map((n) => n.type),
          nodeName: doc.nodes.map((n) => s(n.name ?? (n.type === 3 ? "#text" : "#document"))),
          backendNodeId: doc.nodes.map(() => backend++),
          attributes: doc.nodes.map((n) => Object.entries(n.attrs ?? {}).flatMap(([k, v]) => [s(k), s(v)])),
          inputValue,
        },
        layout: { nodeIndex, styles, bounds, text, paintOrders },
      };
    }),
  };
}

test("B5.1: recursive depth >= 2 OOPIF attachment sums ancestor offsets, scrolls top-down, fences sensitive descendants, and avoids autoAttach thrash", async () => {
  const router = createOopifRouter();
  const listeners = new Set<(event: unknown, method: string, params: unknown, sessionId?: string) => void>();
  const calls: Array<{ method: string; params?: Record<string, unknown>; sessionId?: string }> = [];

  const emitAttached = (parentSessionId: string | undefined, childSessionId: string, targetId: string, url: string, parentFrameId: string) => {
    for (const fn of listeners) {
      fn({}, "Target.attachedToTarget", {
        sessionId: childSessionId,
        targetInfo: { targetId, type: "iframe", url, parentFrameId },
      }, parentSessionId);
    }
  };

  const snapDepth1 = makeRichSnapshot([
    {
      url: "https://embed.example/level1",
      frameId: "F1",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "BUTTON", parent: 1, bounds: [10, 10, 80, 24] },
        { type: 3, parent: 2, text: "Level 1 Button" },
      ],
    },
  ], 100);

  const snapDepth2 = makeRichSnapshot([
    {
      url: "https://deep.example/level2",
      frameId: "F2",
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0 },
        { type: 1, name: "BUTTON", parent: 1, bounds: [5, 8, 90, 24] },
        { type: 3, parent: 2, text: "Level 2 Deep Button" },
      ],
    },
  ], 200);

  const dbg: FlattenedDebugger = {
    on(_event, listener) {
      listeners.add(listener);
    },
    off(_event, listener) {
      listeners.delete(listener);
    },
    async sendCommand(method, params, sessionId) {
      calls.push({ method, ...(params ? { params } : {}), ...(sessionId ? { sessionId } : {}) });
      if (method === "Target.setAutoAttach" && params?.["autoAttach"] === true) {
        if (!sessionId) {
          // Root attaches depth-1 OOPIF F1
          emitAttached(undefined, "S1", "F1", "https://embed.example/level1", "F0");
        } else if (sessionId === "S1") {
          // Depth-1 OOPIF F1 attaches depth-2 safe OOPIF F2 and depth-2 sensitive OOPIF F_PAY
          emitAttached("S1", "S2", "F2", "https://deep.example/level2", "F1");
          emitAttached("S1", "S_PAY", "F_PAY", "https://pay.example/checkout", "F1");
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
    },
  };

  const frameTree: FrameTreeNode = {
    frame: { id: "F0", url: "https://app.example/" },
    childFrames: [
      {
        frame: { id: "F1", parentId: "F0", url: "https://embed.example/level1" },
        childFrames: [
          { frame: { id: "F2", parentId: "F1", url: "https://deep.example/level2" } },
          { frame: { id: "F_PAY", parentId: "F1", url: "https://pay.example/checkout" } },
        ],
      },
    ],
  };

  const baseDraft = {
    ref: REF,
    surfaceGeneration: 1,
    url: "https://app.example/",
    title: "App",
    frames: [{ frameId: "F0", parentFrameId: null, url: "https://app.example/" }],
    elements: [],
  };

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
  const scrollCalls = calls.filter((c) => c.method === "DOM.scrollIntoViewIfNeeded");
  assert.deepEqual(
    scrollCalls.map((c) => [c.sessionId ?? "root", c.params?.["backendNodeId"]]),
    [
      ["root", 11],
      ["S1", 22],
      ["S2", 202],
    ],
  );
  router.clearTab("tab-1");
});

test("B5.2: revives ELEMENT_STATES (offscreen, occluded, focused, active, pointer, mixed, collapsed, readonly, required, invalid, modal) and canvas", () => {
  const snap = makeRichSnapshot([
    {
      url: "https://app.example/dashboard",
      frameId: "F0",
      scrollOffsetX: 0,
      scrollOffsetY: 0,
      nodes: [
        { type: 9, parent: -1 },
        { type: 1, name: "BODY", parent: 0, bounds: [0, 0, 1280, 2000], paintOrder: 1 },
        // 2: Covered button underneath opaque fixed modal
        { type: 1, name: "BUTTON", parent: 1, attrs: { "aria-expanded": "false" }, bounds: [100, 100, 120, 40], paintOrder: 5, styles: { cursor: "pointer" } },
        // 3: Offscreen button below viewport (y=1500 > vh=800)
        { type: 1, name: "BUTTON", parent: 1, attrs: { "aria-current": "page" }, bounds: [100, 1500, 120, 40], paintOrder: 6 },
        // 4: Focused readonly required invalid textbox
        { type: 1, name: "INPUT", parent: 1, attrs: { type: "text", readonly: "", required: "", "aria-invalid": "true" }, bounds: [20, 20, 200, 30], paintOrder: 7 },
        // 5: Mixed checkbox
        { type: 1, name: "INPUT", parent: 1, attrs: { type: "checkbox", "aria-checked": "mixed" }, bounds: [20, 60, 20, 20], paintOrder: 8 },
        // 6: Canvas node
        { type: 1, name: "CANVAS", parent: 1, bounds: [500, 20, 320, 180], paintOrder: 9 },
        // 7: Opaque fixed modal covering node 2 (100..220, 100..140)
        {
          type: 1,
          name: "DIV",
          parent: 1,
          attrs: { role: "dialog", "aria-modal": "true" },
          bounds: [80, 80, 300, 200],
          paintOrder: 50,
          styles: { position: "fixed", backgroundColor: "rgb(255, 255, 255)", opacity: "1" },
        },
        // 8: Child button inside the modal (same DOM branch -> must NOT be occluded by its own ancestor modal!)
        { type: 1, name: "BUTTON", parent: 7, bounds: [110, 110, 80, 30], paintOrder: 51 },
      ],
    },
  ]);

  const ax: AxNode[] = [
    { backendDOMNodeId: 3, role: { value: "button" }, name: { value: "Behind Modal" } },
    { backendDOMNodeId: 4, role: { value: "button" }, name: { value: "Far Below" } },
    {
      backendDOMNodeId: 5,
      role: { value: "textbox" },
      name: { value: "Email" },
      properties: [{ name: "focused", value: { value: true } }],
    },
    { backendDOMNodeId: 6, role: { value: "checkbox" }, name: { value: "Select all" } },
    { backendDOMNodeId: 8, role: { value: "dialog" }, name: { value: "Confirm" } },
    { backendDOMNodeId: 9, role: { value: "button" }, name: { value: "Modal OK" } },
  ];

  const { draft } = buildObservationDraft({
    ref: REF,
    surfaceGeneration: 1,
    title: "Dashboard",
    snapshot: snap,
    ax,
    frameTree: { frame: { id: "F0", url: "https://app.example/dashboard" } },
    isSensitiveField,
    viewport: { width: 1280, height: 800 },
  });

  const behind = draft.elements.find((e) => e.name === "Behind Modal");
  assert.ok(behind?.states?.includes("occluded"), `expected occluded: ${JSON.stringify(behind?.states)}`);
  assert.ok(behind?.states?.includes("pointer"));
  assert.ok(behind?.states?.includes("collapsed"));

  const below = draft.elements.find((e) => e.name === "Far Below");
  assert.ok(below?.states?.includes("offscreen"));
  assert.ok(below?.states?.includes("active"));

  const email = draft.elements.find((e) => e.name === "Email");
  assert.ok(email?.states?.includes("focused"));
  assert.ok(email?.states?.includes("readonly"));
  assert.ok(email?.states?.includes("required"));
  assert.ok(email?.states?.includes("invalid"));

  const mixedBox = draft.elements.find((e) => e.name === "Select all");
  assert.ok(mixedBox?.states?.includes("mixed"));

  const canvas = draft.elements.find((e) => e.role === "canvas");
  assert.deepEqual(canvas?.bounds, { x: 500, y: 20, width: 320, height: 180 });

  const modal = draft.elements.find((e) => e.role === "dialog");
  assert.ok(modal?.states?.includes("modal"));

  const modalOk = draft.elements.find((e) => e.name === "Modal OK");
  assert.ok(!modalOk?.states?.includes("occluded"), "child inside modal must not be occluded by its own ancestor");
});

test("B5.3: unified parseRoleSelector and findByRoleSelector support substring default, NFC normalization, exact, and RegExp", () => {
  const obs = {
    version: 1,
    ref: REF,
    surfaceGeneration: 1,
    url: "https://app.example/",
    title: "App",
    frames: [],
    elements: [
      { frameId: "F0", backendNodeId: 10, parentBackendNodeId: null, role: "button", name: "Submit Order #42" },
      { frameId: "F0", backendNodeId: 11, parentBackendNodeId: null, role: "button", name: "한글 저장" },
    ],
    truncated: false,
    omitted: { total: 0, byReason: {} },
    limits: { maxElements: 100, maxTextChars: 1000, maxFrames: 10, maxSelected: 10, maxNameChars: 100, maxRunChars: 100, maxUrlChars: 100 },
  } as Observation;

  // Case-insensitive substring default
  const sub = parseRoleSelector('role=button[name="submit order"]');
  assert.ok(sub);
  assert.equal(findByRoleSelector(obs, sub)?.backendNodeId, 10);

  // Exact mode (`s`) rejects partial substring, accepts full match
  const exactMiss = parseRoleSelector('role=button[name="Submit Order" s]');
  assert.ok(exactMiss);
  assert.equal(findByRoleSelector(obs, exactMiss), null);
  const exactHit = parseRoleSelector('role=button[name="Submit Order #42" s]');
  assert.ok(exactHit);
  assert.equal(findByRoleSelector(obs, exactHit)?.backendNodeId, 10);

  // RegExp matching
  const re = parseRoleSelector("role=button[name=/order #\\d+$/i]");
  assert.ok(re);
  assert.equal(findByRoleSelector(obs, re)?.backendNodeId, 10);

  // Korean NFD query matches NFC element name
  const nfdKorean = "한글 저장".normalize("NFD");
  const nfdParsed = parseRoleSelector(`role=button[name=${JSON.stringify(nfdKorean)}]`);
  assert.ok(nfdParsed);
  assert.equal(findByRoleSelector(obs, nfdParsed)?.backendNodeId, 11);
});
