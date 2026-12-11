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
import { isSensitiveOopifOrigin, type Observation } from "./Observation.ts";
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
  contentDoc?: number;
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
      const contentDocumentIndex = { index: [] as number[], value: [] as number[] };
      doc.nodes.forEach((n, i) => {
        if (n.value !== undefined) {
          inputValue.index.push(i);
          inputValue.value.push(s(n.value));
        }
        if (n.contentDoc !== undefined) {
          contentDocumentIndex.index.push(i);
          contentDocumentIndex.value.push(n.contentDoc);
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
          ...(contentDocumentIndex.index.length > 0 ? { contentDocumentIndex } : {}),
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

  // Non-capturing & named groups work (no false rejection of `(?:...)` or `(?<name>...)`)
  const grp = parseRoleSelector("role=button[name=/(?:submit|confirm)\\s+order\\s+(?<num>#\\d+)/i]");
  assert.ok(grp);
  assert.equal(findByRoleSelector(obs, grp)?.backendNodeId, 10);

  // Lookarounds, backreferences, excessive repetition bounds, and NFA state overflow are rejected
  assert.equal(parseRoleSelector("role=button[name=/a{1,100}/]"), null);
  assert.equal(parseRoleSelector("role=button[name=/(?=a)a/]"), null);
  assert.equal(parseRoleSelector("role=button[name=/(a)\\1/]"), null);
  assert.equal(parseRoleSelector("role=button[name=/(a{64}){64}/]"), null);

  // Linear-time Thompson NFA evaluates all classical & flat ReDoS patterns on 1024-char adversarial input without backtracking
  const hostileObs = {
    ...obs,
    elements: [{ frameId: "F0", backendNodeId: 99, parentBackendNodeId: null, role: "button", name: `${"a".repeat(1023)}!` }],
  } as Observation;
  for (const pat of ["/(a+)+$/", "/^((a|a))+$/", "/a+a+a+a+a+a+a+a+b/", "/.*a.*a.*a.*a.*a.*a.*b/"]) {
    const parsed = parseRoleSelector(`role=button[name=${pat}]`);
    assert.ok(parsed, `linear NFA should accept regular pattern ${pat}`);
    assert.equal(findByRoleSelector(hostileObs, parsed), null);
  }
  // Zero-state nested repetitions must be rejected by emitSteps bound without exponential compile-time recursion
  assert.equal(parseRoleSelector("role=button[name=/((((((?:){64}){64}){64}){64}){64}){64}/]"), null);
  // Astral Unicode literal under /u flag matches surrogate-pair emoji
  const emojiObs = {
    ...obs,
    elements: [{ frameId: "F0", backendNodeId: 77, parentBackendNodeId: null, role: "button", name: "Send 😀 now" }],
  } as Observation;
  const emojiRe = parseRoleSelector("role=button[name=/😀/u]");
  assert.ok(emojiRe);
  assert.equal(findByRoleSelector(emojiObs, emojiRe)?.backendNodeId, 77);
});

test("B5.4: FQDN trailing-dot fencing, persistent OOPIF re-observe + sensitive detach, sensitive in-process parent, and in-process alias inside depth-2 OOPIF", async () => {
  // Trailing DNS dots must never bypass sensitive-origin fencing
  assert.equal(isSensitiveOopifOrigin("https://accounts.google.com./signin"), true);
  assert.equal(isSensitiveOopifOrigin("https://stripe.com./v3/"), true);
  assert.equal(isSensitiveOopifOrigin("https://app.example./dashboard"), false);

  const calls: Array<{ method: string; params?: Record<string, unknown>; sessionId?: string }> = [];
  const listeners: Array<(_e: unknown, method: string, params: Record<string, unknown>, sessionId?: string) => void> = [];
  const emit = (method: string, params: Record<string, unknown>, sessionId?: string) => {
    for (const l of listeners) l({}, method, params, sessionId);
  };
  let attachRun = 0;

  const dbg: FlattenedDebugger = {
    on: (_ev, fn) => listeners.push(fn),
    off: (_ev, fn) => {
      const i = listeners.indexOf(fn);
      if (i >= 0) listeners.splice(i, 1);
    },
    sendCommand: async (method, params, sessionId) => {
      calls.push({
        method,
        ...(params !== undefined ? { params } : {}),
        ...(sessionId !== undefined ? { sessionId } : {}),
      });
      if (method === "Target.setAutoAttach") {
        // First observe attaches 3 OOPIFs:
        // - S_OK (F_OK under F0, non-sensitive)
        // - S_SENS (F_SENS under F0, sensitive accounts.google.com.) -> must be detached!
        // - S_DEEP (F_DEEP under F_INPROC_SENS which is a sensitive in-process child of F0) -> must be fenced & detached!
        if (!sessionId && attachRun === 0) {
          attachRun += 1;
          emit("Target.attachedToTarget", {
            sessionId: "S_OK",
            targetInfo: { targetId: "F_OK", type: "iframe", url: "https://embed.example/frame" },
            waitingForDebugger: false,
          });
          emit("Target.attachedToTarget", {
            sessionId: "S_SENS",
            targetInfo: { targetId: "F_SENS", type: "iframe", url: "https://accounts.google.com./embed" },
            waitingForDebugger: false,
          });
          emit("Target.attachedToTarget", {
            sessionId: "S_DEEP",
            targetInfo: { targetId: "F_DEEP", type: "iframe", url: "https://safe-child.example/inner" },
            waitingForDebugger: false,
          });
        }
        return {};
      }
      if (method === "Page.getFrameTree" && sessionId === "S_OK") {
        return {
          frameTree: {
            frame: { id: "F_OK", url: "https://embed.example/frame" },
            childFrames: [{ frame: { id: "F_INPROC_IN_OK", parentId: "F_OK", url: "https://embed.example/sub" } }],
          },
        };
      }
      if (method === "DOM.getFrameOwner" && !sessionId) {
        if (params?.["frameId"] === "F_OK") return { backendNodeId: 50 };
        return { backendNodeId: 0 };
      }
      if (method === "DOM.getBoxModel" && !sessionId && params?.["backendNodeId"] === 50) {
        return { model: { content: [100, 200, 500, 200, 500, 600, 100, 600] } };
      }
      if (method === "DOMSnapshot.captureSnapshot" && sessionId === "S_OK") {
        return makeRichSnapshot([
          {
            url: "https://embed.example/frame",
            frameId: "F_OK",
            nodes: [
              { type: 9, parent: -1 },
              { type: 1, name: "BODY", parent: 0 },
              { type: 1, name: "BUTTON", parent: 1, bounds: [10, 10, 80, 30] },
              { type: 1, name: "IFRAME", parent: 1, bounds: [0, 50, 300, 200], contentDoc: 1 },
            ],
          },
          {
            url: "https://embed.example/sub",
            frameId: "F_INPROC_IN_OK",
            nodes: [
              { type: 9, parent: -1 },
              { type: 1, name: "BODY", parent: 0 },
              { type: 1, name: "BUTTON", parent: 1, bounds: [20, 30, 80, 30] },
            ],
          },
        ]);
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
    },
  };

  const router = createOopifRouter();
  const rootTree: FrameTreeNode = {
    frame: { id: "F0", url: "https://app.example/" },
    childFrames: [
      { frame: { id: "F_OK", parentId: "F0", url: "https://embed.example/frame" } },
      { frame: { id: "F_SENS", parentId: "F0", url: "https://accounts.google.com./embed" } },
      {
        frame: { id: "F_INPROC_SENS", parentId: "F0", url: "https://pay.example/wrap" },
        childFrames: [{ frame: { id: "F_DEEP", parentId: "F_INPROC_SENS", url: "https://safe-child.example/inner" } }],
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
  const navigatedTree: FrameTreeNode = {
    frame: { id: "F0", url: "https://app.example/" },
    childFrames: [{ frame: { id: "F_OK", parentId: "F0", url: "https://pay.embed.example/checkout" } }],
  };
  const third = await router.createOopifStitcher("tab-r1", dbg, navigatedTree)(baseDraft);
  assert.ok(!third.draft.elements.some((e) => e.frameId === "F_OK" || e.frameId === "F_INPROC_IN_OK"));
  const detachedAfterNav = calls
    .filter((c) => c.method === "Target.detachFromTarget")
    .map((c) => c.params?.["sessionId"]);
  assert.ok(detachedAfterNav.includes("S_OK"), `S_OK must be detached after same-site nav to sensitive subdomain: ${JSON.stringify(detachedAfterNav)}`);
  router.clearTab("tab-r1");
});
