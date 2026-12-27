// Observation of cross-process frames against a debugger that behaves like Chromium's (testing/autoAttach.test.harness.ts):
// what a screenshot leaves behind, where elements land, and which frames are read at all.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { prepareCaptureRedaction } from "../CaptureRedaction.ts";
import { autoAttachCoordinatorFor } from "../AutoAttachCoordinator.ts";
import { makeAutoAttachDebugger, makeSnapshot, type FakeOopif } from "./testing/autoAttach.test.harness.ts";
import { buildObservationDraft, SNAPSHOT_STYLES, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { createOopifRouter, hasOutOfProcessFrames } from "./OopifRouting.ts";

const REF = { threadId: "env:t", tabId: "tab", generation: 1 };
const TREE: FrameTreeNode = { frame: { id: "top", url: "https://app.example/" } };
const top = (scroll: readonly [number, number] = [0, 0]): DomSnapshot =>
  makeSnapshot(SNAPSHOT_STYLES, [
    {
      frameId: "top",
      url: "https://app.example/",
      scroll,
      nodes: [
        { tag: "BODY", parent: -1, id: 1, bounds: [0, 0, 1000, 3000] },
        { tag: "IFRAME", parent: 0, id: 7, bounds: [397, 447, 364, 314], border: 3, padding: 4 },
      ],
    },
  ]) as DomSnapshot;

const EMBED: FakeOopif = { frameId: "embed", parentFrameId: "top", url: "https://embed.example/", ownerBackendNodeId: 7, box: [404, 454, 350, 300] };

const embedPage = (scroll: readonly [number, number] = [0, 0]) =>
  makeSnapshot(SNAPSHOT_STYLES, [
    {
      frameId: "embed",
      url: "https://embed.example/",
      scroll,
      nodes: [
        { tag: "BODY", parent: -1, id: 1, bounds: [0, 0, 350, 900] },
        { tag: "BUTTON", parent: 0, id: 2, bounds: [10, 130, 91, 23] },
        { tag: "IFRAME", parent: 0, id: 3, bounds: [40, 180, 204, 124], border: 2, hosts: 1 },
      ],
    },
    {
      frameId: "inner",
      url: "https://embed.example/inner",
      scroll: [0, 50],
      nodes: [
        { tag: "BODY", parent: -1, id: 4, bounds: [0, 0, 200, 600] },
        { tag: "BUTTON", parent: 0, id: 5, bounds: [12, 70, 92, 24] },
      ],
    },
  ]);

const answers = (pages: Readonly<Record<string, () => unknown>>) => (command: { method: string; sessionId: string | undefined }) => {
  const frameId = command.sessionId?.split("#")[0] ?? "";
  if (command.method === "DOMSnapshot.captureSnapshot") return pages[frameId]?.();
  if (command.method === "Accessibility.getFullAXTree") return { nodes: [] };
  if (command.method === "Page.getFrameTree" && frameId === "embed")
    return {
      frameTree: {
        frame: { id: "embed", url: "https://embed.example/" },
        childFrames: [{ frame: { id: "inner", parentId: "embed", url: "https://embed.example/inner" } }],
      },
    };
  if (command.method === "Page.getFrameTree") return { frameTree: { frame: { id: frameId || "top", url: `https://${frameId || "app"}.example/` } } };
  return undefined;
};

type Cdp = ReturnType<typeof makeAutoAttachDebugger>;
const observe = async (router: ReturnType<typeof createOopifRouter>, cdp: Cdp, snapshot = top(), scale = 1, viewport?: { readonly width: number; readonly height: number }) => {
  const { draft } = buildObservationDraft({ ref: REF, surfaceGeneration: 1, title: "", snapshot, ax: [], frameTree: TREE, isSensitiveField, ...(viewport ? { viewport } : {}) });
  const scroll = { x: snapshot.documents[0]?.scrollOffsetX ?? 0, y: snapshot.documents[0]?.scrollOffsetY ?? 0 };
  return (await router.createOopifStitcher("tab", cdp.debuggee, TREE, { scroll, scale })(draft)).draft;
};
const boundsOf = (draft: Awaited<ReturnType<typeof observe>>, id: number, frameId = "embed") =>
  draft.elements.find((element) => element.frameId === frameId && element.backendNodeId === id)?.bounds;

describe("cross-process frames in an observation", () => {
  it("still sees them after a screenshot, and after the debugger came back", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [EMBED], answer: answers({ embed: embedPage }) });
    const router = createOopifRouter();
    assert.ok(boundsOf(await observe(router, cdp), 2));
    for (let shot = 0; shot < 2; shot += 1) {
      const capture = await prepareCaptureRedaction({
        debuggee: {
          ...cdp.debuggee,
          sendCommand: (method, params, sessionId) =>
            method.startsWith("Runtime.evaluate")
              ? Promise.resolve({ result: { value: String((params as { expression: string }).expression).includes(".collect(") ? { fields: [], texts: [], used: 0, overflow: false } : String((params as { expression: string }).expression).includes(".verify(") ? { ok: true, forced: 0, failures: 0 } : true } })
              : method === "Page.createIsolatedWorld"
                ? Promise.resolve({ executionContextId: 1 })
                : cdp.debuggee.sendCommand(method, params as Record<string, unknown>, sessionId),
        },
        tabId: "tab",
        webContentsId: 1,
        log: () => undefined,
      }).catch((error: unknown) => assert.fail(String(error)));
      await capture.cleanup();
    }
    assert.ok(boundsOf(await observe(router, cdp), 2), "an observe after screenshots reads the frame again");
    // The debugger detached and came back: the router's lease ended with it.
    cdp.dropDebugger();
    autoAttachCoordinatorFor(cdp.debuggee).reset();
    assert.ok(boundsOf(await observe(router, cdp), 2), "an observe on the new debugger session attaches again");
    router.clearTab("tab");
    assert.equal(cdp.autoAttach(), false);
  });

  it("puts elements where the page shows them, whatever is scrolled and however the display is scaled", async () => {
    for (const scale of [1, 2]) {
      const scaled = () => {
        const page = embedPage([0, 100]);
        for (const doc of page.documents) {
          doc.scrollOffsetY *= scale;
          doc.layout.bounds = doc.layout.bounds.map((box) => box.map((value) => value * scale));
        }
        return page;
      };
      const cdp = makeAutoAttachDebugger({ oopifs: [{ ...EMBED, box: [404, 334, 350, 300] }], answer: answers({ embed: scaled }) });
      const router = createOopifRouter();
      const draft = await observe(router, cdp, top([0, 120]), scale);
      // Box in the viewport + the tab's scroll + the element - the frame's scroll.
      assert.deepEqual(boundsOf(draft, 2), { x: 414, y: 484, width: 91, height: 23 });
      // A frame of the same process inside it: its own content box and scroll on top.
      assert.deepEqual(boundsOf(draft, 5, "inner"), { x: 404 + 40 + 2 + 12, y: 334 + 120 - 100 + 180 + 2 + 70 - 50, width: 92, height: 24 });
      assert.deepEqual(draft.frames.find((frame) => frame.frameId === "embed")?.bounds, { x: 404, y: 454, width: 350, height: 300 });
      router.clearTab("tab");
    }
  });

  it("knows a cross-process frame from the iframe element alone, as Chromium lists it nowhere else", () => {
    assert.equal(hasOutOfProcessFrames(top(), TREE), true);
    const hosted = embedPage() as DomSnapshot;
    assert.equal(hasOutOfProcessFrames(hosted, { frame: { id: "embed", url: "https://embed.example/" } }), false);
  });

  it("scales the elements of an iframe a transform scales, and those of a frame inside it by both", async () => {
    const nested: FakeOopif = { frameId: "nested", parentFrameId: "embed", under: "embed", url: "https://nested.example/", ownerBackendNodeId: 9, box: [20, 40, 100, 60], scale: [2, 1] };
    const nestedPage = () => makeSnapshot(SNAPSHOT_STYLES, [{ frameId: "nested", url: "https://nested.example/", nodes: [{ tag: "BUTTON", parent: -1, id: 31, bounds: [5, 10, 20, 20] }] }]);
    const cdp = makeAutoAttachDebugger({ oopifs: [{ ...EMBED, box: [400, 300, 175, 75], scale: [0.5, 0.25] }, nested], answer: answers({ embed: () => embedPage([0, 100]), nested: nestedPage }) });
    const router = createOopifRouter();
    const draft = await observe(router, cdp, top([0, 120]));
    assert.deepEqual(boundsOf(draft, 2), { x: 400 + 10 * 0.5, y: 300 + 120 + (130 - 100) * 0.25, width: 91 * 0.5, height: 23 * 0.25 });
    assert.deepEqual(draft.frames.find((frame) => frame.frameId === "nested")?.bounds, { x: 400 + 20 * 0.5, y: 300 + 120 + 40 * 0.25, width: 50, height: 15 });
    assert.deepEqual(boundsOf(draft, 31, "nested"), { x: 410 + 5 * 0.5 * 2, y: 430 + 10 * 0.25, width: 20, height: 5 });
    // The same place for a node action, from boxes read then.
    const quad = { quads: [[5, 10, 25, 10, 25, 30, 5, 30]] };
    const live = makeAutoAttachDebugger({ oopifs: [{ ...EMBED, box: [400, 300, 175, 75], scale: [0.5, 0.25] }, nested], answer: (command) => (command.method === "DOM.getContentQuads" ? quad : answers({ embed: () => embedPage(), nested: nestedPage })(command)) });
    const liveRouter = createOopifRouter();
    await observe(liveRouter, live);
    assert.deepEqual(await liveRouter.sendForFrame("tab", live.debuggee, "DOM.getContentQuads", { backendNodeId: 31 }, "nested"), { quads: [[415, 312.5, 435, 312.5, 435, 317.5, 415, 317.5]] });
    router.clearTab("tab");
    liveRouter.clearTab("tab");
  });

  it("marks what is out of sight in an iframe: below the page's fold, or scrolled away inside the iframe", async () => {
    const observed = async (box: readonly [number, number, number, number], scroll: readonly [number, number] = [0, 0]) => {
      const metrics = { cssLayoutViewport: { clientWidth: 1000, clientHeight: 600 } };
      const cdp = makeAutoAttachDebugger({ oopifs: [{ ...EMBED, box }], answer: (command) => (command.method === "Page.getLayoutMetrics" && command.sessionId === undefined ? metrics : answers({ embed: () => embedPage(scroll) })(command)) });
      const router = createOopifRouter();
      const draft = await observe(router, cdp, top(), 1, { width: 1000, height: 600 });
      router.clearTab("tab");
      return [2, 5].map((id) => draft.elements.find((element) => element.frameId !== "top" && element.backendNodeId === id)?.states?.includes("offscreen") === true);
    };
    assert.deepEqual(await observed([404, 200, 350, 300]), [false, false]);
    assert.deepEqual(await observed([404, 700, 350, 300]), [true, true], "the whole iframe is below the fold");
    assert.deepEqual(await observed([404, 460, 350, 300]), [false, true], "the fold cuts the iframe");
    assert.deepEqual(await observed([404, 200, 350, 300], [0, 170]), [true, false], "the button is scrolled out of the iframe, still over the page");
  });

  it("leaves out a frame that does not answer instead of waiting for it", async () => {
    const stuck: FakeOopif = { ...EMBED, frameId: "stuck", url: "https://stuck.example/", ownerBackendNodeId: 8 };
    const cdp = makeAutoAttachDebugger({
      oopifs: [stuck, EMBED],
      answer: (command) => (command.sessionId?.startsWith("stuck") ? new Promise(() => undefined) : answers({ embed: embedPage })(command)),
    });
    const router = createOopifRouter({ frameMs: 20 });
    const draft = await observe(router, cdp);
    assert.equal(draft.frames.find((frame) => frame.frameId === "stuck")?.omitted, "cross_origin");
    assert.ok(boundsOf(draft, 2));
    router.clearTab("tab");
  });

  it("detaches a sign-in frame but keeps the session of one that is not shown yet", async () => {
    const hidden: FakeOopif = { frameId: "widget", parentFrameId: "top", url: "https://widget.example/", ownerBackendNodeId: 9 };
    const signIn: FakeOopif = { ...EMBED, frameId: "signin", url: "https://accounts.google.com/gsi", ownerBackendNodeId: 10 };
    const widget = { ...hidden };
    const cdp = makeAutoAttachDebugger({ oopifs: [widget, signIn, EMBED], answer: answers({ embed: embedPage, widget: () => makeSnapshot(SNAPSHOT_STYLES, [{ frameId: "widget", url: "https://widget.example/", nodes: [{ tag: "BUTTON", parent: -1, id: 21, bounds: [1, 2, 30, 20] }] }]) }) });
    const router = createOopifRouter();
    const first = await observe(router, cdp);
    assert.deepEqual(cdp.attachedFrames(), ["widget", "embed"]);
    assert.equal(cdp.commands.some((command) => command.method === "DOMSnapshot.captureSnapshot" && command.sessionId?.startsWith("signin")), false);
    assert.equal(first.elements.some((element) => element.frameId === "widget"), false);
    // The widget opens: Chromium attached it once and will not say so again.
    Object.assign(widget, { box: [600, 500, 300, 200] });
    assert.deepEqual(boundsOf(await observe(router, cdp), 21, "widget"), { x: 601, y: 502, width: 30, height: 20 });
    router.clearTab("tab");
  });

  it("lets a sign-in or payment frame go between observes, as soon as it shows up", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [EMBED], answer: answers({ embed: embedPage }) });
    const router = createOopifRouter();
    await observe(router, cdp);
    const detached = () => cdp.commands.filter((command) => command.method === "Target.detachFromTarget").map((command) => command.params["sessionId"]);
    const info = (targetId: string, url: string) => ({ targetId, type: "iframe", url, parentFrameId: "top" });
    cdp.emit("Target.attachedToTarget", { sessionId: "pay", targetInfo: info("pay", "https://pay.kcp.co.kr/checkout"), waitingForDebugger: false });
    cdp.emit("Target.attachedToTarget", { sessionId: "ad", targetInfo: info("ad", "https://ads.example/"), waitingForDebugger: false });
    assert.deepEqual(detached(), [], "Chromium crashes when a session is detached inside the event that reports it");
    await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(detached(), ["pay"]);
    // A frame that was harmless when it attached goes to a sign-in page.
    cdp.emit("Target.targetInfoChanged", { targetInfo: info("embed", "https://accounts.google.com/gsi") });
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(cdp.attachedFrames().includes("embed"), false);
    assert.equal(detached().length, 2);
    router.clearTab("tab");
  });

  it("lets a frame go that went to a payment page while an observe was running", async () => {
    const cdp = makeAutoAttachDebugger({
      oopifs: [EMBED],
      answer: (command) => {
        // The observe listed the frame already.
        if (command.method === "DOMSnapshot.captureSnapshot")
          cdp.emit("Target.targetInfoChanged", { targetInfo: { targetId: "embed", type: "iframe", url: "https://pay.kcp.co.kr/checkout", parentFrameId: "top" } });
        return answers({ embed: embedPage })(command);
      },
    });
    const router = createOopifRouter();
    await observe(router, cdp);
    await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(cdp.attachedFrames(), []);
    router.clearTab("tab");
  });

  it("leaves out frames below one that was left out, even when a recording attached them", async () => {
    const signIn: FakeOopif = { ...EMBED, frameId: "signin", url: "https://accounts.google.com/gsi" };
    const below = { frameId: "below", parentFrameId: "unlisted", under: "signin", url: "https://harmless.example/", ownerBackendNodeId: 11, box: [0, 0, 100, 100] as const };
    const cdp = makeAutoAttachDebugger({ oopifs: [signIn, below] });
    const recording = autoAttachCoordinatorFor(cdp.debuggee).acquire({ paused: true });
    await recording.enable();
    await recording.enable(cdp.sessionOf("signin"));
    const router = createOopifRouter();
    await observe(router, cdp);
    assert.equal(cdp.commands.some((command) => command.method === "DOMSnapshot.captureSnapshot"), false);
    assert.deepEqual(cdp.attachedFrames(), ["signin", "below"], "the recording still needs both");
    router.clearTab("tab");
    await recording.release();
  });
});
