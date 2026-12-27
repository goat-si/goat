// Where observed elements are, which PDF viewers are recognised, and what one node's subtree is.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { isSensitiveSubframeUrl } from "../CaptureRedaction.ts";
import { SENSITIVE_ORIGIN_HOST_SUFFIXES } from "../sensitiveOriginHosts.ts";
import { makeSnapshot, type SnapshotNode } from "./testing/autoAttach.test.harness.ts";
import { filterDraftElements } from "./AutomationSecretFence.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, isSensitiveOopifOrigin, scopeObservation, type Observation, type ObservationDraft } from "./Observation.ts";
import { buildObservationDraft, SNAPSHOT_STYLES, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { snapshotInCssPixels, snapshotScaleOf } from "./snapshotGeometry.ts";

const build = (snapshot: DomSnapshot, frameTree: FrameTreeNode) =>
  buildObservationDraft({ ref: { threadId: "env:t", tabId: "tab", generation: 1 }, surfaceGeneration: 1, title: "", snapshot, ax: [], frameTree, isSensitiveField }).draft;

describe("elements of a same-process iframe", () => {
  const page = () =>
    makeSnapshot(SNAPSHOT_STYLES, [
      {
        frameId: "top",
        url: "https://app.example/",
        scroll: [0, 120],
        nodes: [
          { tag: "BUTTON", parent: -1, id: 1, bounds: [20, 420, 80, 20] },
          { tag: "IFRAME", parent: -1, id: 2, bounds: [50, 500, 324, 224], border: 5, padding: 7, hosts: 1 },
        ],
      },
      {
        frameId: "same",
        url: "https://app.example/same",
        scroll: [0, 150],
        nodes: [
          { tag: "BUTTON", parent: -1, id: 3, bounds: [30, 240, 90, 22] },
          { tag: "IFRAME", parent: -1, id: 4, bounds: [10, 300, 104, 104], border: 2, hosts: 2 },
        ],
      },
      { frameId: "deep", url: "about:srcdoc", nodes: [{ tag: "BUTTON", parent: -1, id: 5, bounds: [1, 2, 40, 20] }] },
    ]) as DomSnapshot;
  const tree: FrameTreeNode = {
    frame: { id: "top", url: "https://app.example/" },
    childFrames: [{ frame: { id: "same", url: "https://app.example/same" }, childFrames: [{ frame: { id: "deep", url: "about:srcdoc" } }] }],
  };
  const boxes = (snapshot: DomSnapshot) => Object.fromEntries(build(snapshot, tree).elements.map((el) => [el.backendNodeId, el.bounds]));

  it("are placed in the tab's document by the iframe's content box and scroll", () => {
    const found = boxes(page());
    assert.deepEqual(found[1], { x: 20, y: 420, width: 80, height: 20 });
    assert.deepEqual(found[3], { x: 50 + 12 + 30, y: 500 + 12 + 240 - 150, width: 90, height: 22 });
    assert.deepEqual(found[5], { x: 62 + 10 + 2 + 1, y: 512 - 150 + 300 + 2 + 2, width: 40, height: 20 });
  });

  it("are the same at any display scale and zoom", () => {
    const zoomed = page();
    const scale = snapshotScaleOf({ contentSize: { width: 2000, height: 6000 }, cssContentSize: { width: 1000, height: 3000 } });
    assert.equal(scale, 2);
    for (const doc of zoomed.documents) {
      Object.assign(doc, { scrollOffsetY: (doc.scrollOffsetY ?? 0) * 2 });
      Object.assign(doc.layout, { bounds: doc.layout.bounds.map((box) => box.map((value) => value * 2)) });
    }
    assert.deepEqual(boxes(snapshotInCssPixels(zoomed, scale)), boxes(page()));
    assert.equal(snapshotScaleOf(null), 1);
  });
});

describe("the page's scroll offset", () => {
  const page = (scroll?: readonly [number, number]) =>
    makeSnapshot(SNAPSHOT_STYLES, [
      { frameId: "top", url: "https://app.example/", ...(scroll ? { scroll } : {}), nodes: [{ tag: "BUTTON", parent: -1, id: 1, bounds: [20, 1420, 80, 20] }] },
    ]) as DomSnapshot;
  const tree: FrameTreeNode = { frame: { id: "top", url: "https://app.example/" } };
  const plain = { maskDynamic: (text: string) => text, redactText: (text: string) => text, replacement: "[REDACTED]", lookahead: 0 };
  const finished = (draft: ObservationDraft) => finalizeObservation(draft, plain, DEFAULT_OBSERVATION_LIMITS);

  // The host subtracts it from the document-relative boxes to number the elements on a screenshot.
  it("comes with the boxes that include it", () => {
    const observation = finished(build(page([35, 1200.5]), tree));
    assert.deepEqual(observation.scroll, { x: 35, y: 1200.5 });
    assert.deepEqual(observation.elements[0]?.bounds, { x: 20, y: 1420, width: 80, height: 20 });
    assert.deepEqual(finished(build(page([0, 0]), tree)).scroll, { x: 0, y: 0 });
  });

  it("is left out when it is not known", () => {
    const unknown = page([0, 0]);
    for (const doc of unknown.documents) Object.assign(doc, { scrollOffsetX: undefined, scrollOffsetY: undefined });
    assert.equal("scroll" in finished(build(unknown, tree)), false);
    assert.equal("scroll" in finished({ ...build(page([0, 0]), tree), scroll: { x: Number.NaN, y: 4 } }), false);
  });
});

describe("inline PDF detection", () => {
  const tree = (mimeType?: string): FrameTreeNode => ({ frame: { id: "top", url: "https://docs.example/view", ...(mimeType ? { mimeType } : {}) } });
  const page = (...nodes: SnapshotNode[]) =>
    makeSnapshot(SNAPSHOT_STYLES, [{ frameId: "top", url: "https://docs.example/view", nodes: [{ tag: "BODY", parent: -1, id: 1, bounds: [0, 0, 100, 100] }, ...nodes] }]) as DomSnapshot;

  it("reads the document's own type", () => {
    assert.equal(build(page(), tree("application/pdf")).contentType, "application/pdf");
    assert.equal(build(page(), tree("application/x-pdf")).contentType, "application/pdf");
    assert.equal(build(page(), tree("text/html")).contentType, undefined);
  });

  it("finds the viewer's element in a closed shadow root, on a fenced site too, and reads nothing else of it", () => {
    for (const [tag, type] of [["EMBED", "application/x-google-chrome-pdf"], ["IFRAME", "application/pdf"]] as const) {
      const closed = page({ tag, parent: 0, id: 2, attrs: { type }, shadow: "closed", bounds: [0, 0, 100, 100] });
      assert.equal(build(closed, tree()).contentType, "application/pdf", tag);
      const url = "https://checkout.com/receipt";
      const fenced = makeSnapshot(SNAPSHOT_STYLES, [{ frameId: "top", url, nodes: [{ tag: "BODY", parent: -1, id: 1, bounds: [0, 0, 9, 9] }, { tag, parent: 0, id: 2, attrs: { type }, shadow: "closed", bounds: [0, 0, 9, 9] }] }]) as DomSnapshot;
      const draft = build(fenced, { frame: { id: "top", url } });
      assert.equal(draft.contentType, "application/pdf", `${tag} fenced`);
      assert.deepEqual(draft.elements.map((el) => el.omitted), ["closed_shadow"]);
    }
  });
});

describe("the subtree of one node", () => {
  // Backend node ids repeat across processes: 10 is a menu in the tab and a card in the cross-process frame.
  const elements = [
    { frameId: "top", backendNodeId: 10, parentBackendNodeId: null, role: "menu" },
    { frameId: "top", backendNodeId: 11, parentBackendNodeId: 10, role: "menuitem", name: "Ours" },
    { frameId: "embed", backendNodeId: 10, parentBackendNodeId: null, role: "group" },
    { frameId: "embed", backendNodeId: 12, parentBackendNodeId: 10, role: "button", name: "Theirs" },
    { frameId: "embed", backendNodeId: 11, parentBackendNodeId: 12, role: "text", text: "Theirs too" },
  ];
  const keys = (list: ReadonlyArray<{ frameId: string; backendNodeId: number }>) => list.map((el) => `${el.frameId}:${el.backendNodeId}`);

  it("stays in its frame for observe({ rootRef })", () => {
    const observation = { elements, frames: [{ frameId: "top", parentFrameId: null }, { frameId: "embed", parentFrameId: "top" }] } as unknown as Observation;
    const own = scopeObservation(observation, { rootBackendNodeId: 10 });
    assert.deepEqual(keys(own.elements), ["top:10", "top:11"]);
    assert.deepEqual(own.frames.map((frame) => frame.frameId), ["top"]);
    assert.deepEqual(keys(scopeObservation(observation, { rootBackendNodeId: 10, frameId: "embed" }).elements), ["embed:10", "embed:12", "embed:11"]);
    assert.deepEqual(keys(scopeObservation(observation, { rootBackendNodeId: 12 }).elements), ["embed:12", "embed:11"]);
    assert.deepEqual(scopeObservation(observation, { rootBackendNodeId: 99 }).elements, []);
  });

  it("stays in its frame for observe({ scope })", () => {
    assert.deepEqual(keys(filterDraftElements(elements, { scopeNodeId: 10, scopeFrameId: "top" })), ["top:10", "top:11"]);
    // The scope matched a node that is not observed itself and has no observed children: nothing, not another frame's.
    assert.deepEqual(filterDraftElements(elements, { scopeNodeId: 12, scopeFrameId: "top" }), []);
    assert.deepEqual(filterDraftElements(elements, { scopeNodeId: null }), []);
  });
});

it("observation and screenshots fence the same hosts", () => {
  for (const host of ["js.stripe.network", "checkout.com", "songbird.cardinalcommerce.com", "pay.google.com", "pay.kakao.com", "www.recaptcha.net", "newassets.hcaptcha.com", "challenges.cloudflare.com", "kginicis.com", "nice.niceid.co.kr", ...SENSITIVE_ORIGIN_HOST_SUFFIXES]) {
    assert.equal(isSensitiveOopifOrigin(`https://${host}/x`), true, `observation: ${host}`);
    assert.equal(isSensitiveSubframeUrl(`https://${host}/x`), true, `screenshot: ${host}`);
  }
  assert.equal(isSensitiveSubframeUrl("https://notstripe.com/"), false);
  assert.equal(isSensitiveOopifOrigin("https://notstripe.com/"), false);
});
