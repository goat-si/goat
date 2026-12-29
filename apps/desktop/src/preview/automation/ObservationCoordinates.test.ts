import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { isSensitiveSubframeUrl } from "../CaptureRedaction.ts";
import { SENSITIVE_ORIGIN_HOST_SUFFIXES } from "../sensitiveOriginHosts.ts";
import { makeSnapshot, type SnapshotNode } from "./testing/autoAttach.test.harness.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, isSensitiveOopifOrigin, type ObservationDraft } from "./Observation.ts";
import { buildObservationDraft, SNAPSHOT_STYLES, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { snapshotInCssPixels, snapshotScaleOf } from "./snapshotGeometry.ts";

const top = { id: "top", url: "https://app.example/" };
const same = { id: "same", url: "https://app.example/same" };
const deep = { id: "deep", url: "about:srcdoc" };
const snapshot = (...docs: Parameters<typeof makeSnapshot>[1]) => makeSnapshot(SNAPSHOT_STYLES, docs) as DomSnapshot;
const button = (id: number, bounds: NonNullable<SnapshotNode["bounds"]>) => ({ tag: "BUTTON", parent: -1, id, bounds });
type DraftOptions = Partial<Pick<Parameters<typeof buildObservationDraft>[0], "viewport" | "ax">>;
const build = (snapshot: DomSnapshot, frameTree: FrameTreeNode = { frame: top }, options: DraftOptions = {}) =>
  buildObservationDraft({
    ref: { threadId: "env:t", tabId: "tab", generation: 1 }, surfaceGeneration: 1, title: "",
    snapshot, frameTree, isSensitiveField, ax: [], ...options,
  }).draft;

describe("elements of a same-process iframe", () => {
  const page = () => snapshot(
    { frameId: top.id, url: top.url, scroll: [0, 120], nodes: [
      button(1, [20, 420, 80, 20]),
      { tag: "IFRAME", parent: -1, id: 2, bounds: [50, 500, 324, 224], border: 5, padding: 7, hosts: 1 },
    ] },
    { frameId: same.id, url: same.url, scroll: [0, 150], nodes: [
      button(3, [30, 240, 90, 22]),
      { tag: "IFRAME", parent: -1, id: 4, bounds: [10, 300, 104, 104], border: 2, hosts: 2 },
    ] },
    { frameId: deep.id, url: deep.url, nodes: [button(5, [1, 2, 40, 20])] },
  );
  const tree = { frame: top, childFrames: [{ frame: same, childFrames: [{ frame: deep }] }] };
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

describe("elements of a same-process iframe that is partly out of sight", () => {
  function offscreen(scrollY: number, inner: number, viewport?: { width: number; height: number }) {
    const page = snapshot(
      { frameId: top.id, url: top.url, scroll: [0, scrollY], nodes: [
        { tag: "IFRAME", parent: -1, id: 1, bounds: [50, 1000, 300, 200], hosts: 1 },
      ] },
      { frameId: same.id, url: same.url, scroll: [0, inner], nodes: [button(2, [10, 20, 90, 20]), button(3, [10, 320, 90, 20])] },
    );
    const { elements } = build(page, { frame: top, childFrames: [{ frame: same }] }, viewport ? { viewport } : {});
    return [2, 3].map((id) => elements.find((el) => el.backendNodeId === id)?.states?.includes("offscreen") === true);
  }
  const viewport = { width: 800, height: 600 };
  it("are offscreen outside the tab's viewport and outside the iframe's own box", () => {
    assert.deepEqual(offscreen(0, 0, viewport), [true, true], "the iframe is below the fold");
    assert.deepEqual(offscreen(900, 0, viewport), [false, true], "the second button is below the iframe's box");
    assert.deepEqual(offscreen(900, 300, viewport), [true, false], "the iframe is scrolled to the second button");
    assert.deepEqual(offscreen(5000, 0, viewport), [true, true], "the iframe is above the viewport");
  });
  it("say nothing when the viewport is not known", () => {
    assert.deepEqual(offscreen(0, 0), [false, false]);
  });
});

describe("the page's scroll offset", () => {
  const page = (scroll: readonly [number, number]) => snapshot({ frameId: top.id, url: top.url, scroll, nodes: [button(1, [20, 1420, 80, 20])] });
  const plain = { maskDynamic: (text: string) => text, redactText: (text: string) => text, replacement: "[REDACTED]", lookahead: 0 };
  const finished = (draft: ObservationDraft) => finalizeObservation(draft, plain, DEFAULT_OBSERVATION_LIMITS);

  // The host subtracts it from the document-relative boxes to number the elements on a screenshot.
  it("comes with the boxes that include it", () => {
    const observation = finished(build(page([35, 1200.5])));
    assert.deepEqual(observation.scroll, { x: 35, y: 1200.5 });
    assert.deepEqual(observation.elements[0]?.bounds, { x: 20, y: 1420, width: 80, height: 20 });
    assert.deepEqual(finished(build(page([0, 0]))).scroll, { x: 0, y: 0 });
  });
  it("is left out when it is not known", () => {
    const unknown = page([0, 0]);
    for (const doc of unknown.documents) Object.assign(doc, { scrollOffsetX: undefined, scrollOffsetY: undefined });
    assert.equal("scroll" in finished(build(unknown)), false);
    assert.equal("scroll" in finished({ ...build(page([0, 0])), scroll: { x: Number.NaN, y: 4 } }), false);
  });
});

describe("inline PDF detection", () => {
  const docs = "https://docs.example/view";
  function viewer(url: string, size: number, mimeType?: string, embed?: SnapshotNode) {
    const bounds = [0, 0, size, size] as const;
    const nodes: SnapshotNode[] = [{ tag: "BODY", parent: -1, id: 1, bounds }];
    if (embed) nodes.push({ ...embed, bounds });
    return build(snapshot({ frameId: "top", url, nodes }), { frame: { id: "top", url, ...(mimeType ? { mimeType } : {}) } });
  }
  it("reads the document's own type", () => {
    for (const type of ["application/pdf", "application/x-pdf"]) assert.equal(viewer(docs, 100, type).contentType, "application/pdf");
    assert.equal(viewer(docs, 100, "text/html").contentType, undefined);
  });
  it("finds the viewer's element in a closed shadow root, on a fenced site too, and reads nothing else of it", () => {
    for (const [tag, type] of [["EMBED", "application/x-google-chrome-pdf"], ["IFRAME", "application/pdf"]] as const) {
      const embed = { tag, parent: 0, id: 2, attrs: { type }, shadow: "closed" } as const;
      assert.equal(viewer(docs, 100, undefined, embed).contentType, "application/pdf", tag);
      const draft = viewer("https://checkout.com/receipt", 9, undefined, embed);
      assert.equal(draft.contentType, "application/pdf", `${tag} fenced`);
      assert.deepEqual(draft.elements.map((el) => el.omitted), ["closed_shadow"]);
    }
  });
});

describe("a text run that only repeats a name", () => {
  function texts(text: string, ...parents: [tag: string, role?: string, name?: string][]) {
    const bounds = [0, 0, 100, 20] as const;
    const nodes: SnapshotNode[] = parents.map(([tag], i) => ({ tag, parent: i - 1, id: i + 1, bounds }));
    nodes.push({ text, parent: nodes.length - 1, id: nodes.length + 1, bounds });
    const ax = parents.flatMap(([, role, name], i) => role && name
      ? [{ backendDOMNodeId: i + 1, role: { value: role }, name: { value: name } }] : []);
    const draft = build(snapshot({ frameId: top.id, url: top.url, nodes }), { frame: top }, { ax });
    return draft.elements.flatMap((el) => el.text === undefined ? [] : [el.text]);
  }
  it("is left out below the element that has it, also through wrappers that are not listed", () => {
    assert.deepEqual(texts(" Save\n", ["BUTTON", "button", "Save"]), []);
    assert.deepEqual(texts("Home", ["A", "link", "Home"], ["SPAN"]), []);
  });
  it("stays when it says something else, has no listed parent, or its name would be cut", () => {
    assert.deepEqual(texts("Save", ["BUTTON", "button", "Save all"]), ["Save"]);
    assert.deepEqual(texts("Save", ["P"]), ["Save"]);
    const long = "word ".repeat(400).trim();
    assert.deepEqual(texts(long, ["H1", "heading", long]), [long]);
    assert.deepEqual(texts("Email", ["SECTION", "region", "Email"], ["BUTTON", "button", "Send Email"]), ["Email"]);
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
