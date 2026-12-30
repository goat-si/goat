import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveField, sensitiveSurfaces } from "@goat2/secret-redaction";
import cases from "../../../../../packages/secret-redaction/test/sensitiveSurfaceCases.json" with { type: "json" };
import { isSensitiveSubframeUrl } from "../CaptureRedaction.ts";
import { isSensitiveOrigin } from "../sensitiveOriginHosts.ts";
import { makeSnapshot, type SnapshotNode } from "./testing/autoAttach.test.harness.ts";
import { DEFAULT_OBSERVATION_LIMITS, finalizeObservation, isSensitiveOopifOrigin, type ObservationDraft } from "./Observation.ts";
import { buildObservationDraft, SNAPSHOT_STYLES, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";

const top = { id: "top", url: "https://app.example/" };
const snapshot = (...docs: Parameters<typeof makeSnapshot>[1]) => makeSnapshot(SNAPSHOT_STYLES, docs) as DomSnapshot;
const button = (id: number, bounds: NonNullable<SnapshotNode["bounds"]>) => ({ tag: "BUTTON", parent: -1, id, bounds });
const build = (snapshot: DomSnapshot, frameTree: FrameTreeNode = { frame: top }) =>
  buildObservationDraft({
    ref: { threadId: "env:t", tabId: "tab", generation: 1 }, surfaceGeneration: 1, title: "",
    snapshot, frameTree, isSensitiveField, ax: [],
  }).draft;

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
    const signIn = viewer("https://shop.example/login", 9, undefined, { tag: "DIV", parent: 0, id: 3, shadow: "closed" });
    assert.deepEqual(signIn.elements.filter((el) => el.omitted), [], "a page's own path keeps its closed shadow roots readable");
    for (const [tag, type] of [["EMBED", "application/x-google-chrome-pdf"], ["IFRAME", "application/pdf"]] as const) {
      const embed = { tag, parent: 0, id: 2, attrs: { type }, shadow: "closed" } as const;
      assert.equal(viewer(docs, 100, undefined, embed).contentType, "application/pdf", tag);
      const draft = viewer("https://checkout.com/receipt", 9, undefined, embed);
      assert.equal(draft.contentType, "application/pdf", `${tag} fenced`);
      assert.deepEqual(draft.elements.map((el) => el.omitted), ["closed_shadow"]);
    }
  });
});

// The headless browser runs the same cases (crates/goat2-host-screen/src/direct_cdp/oopif_tests.rs).
it("pages, child frames and screenshots are fenced from the shared lists", () => {
  for (const [urls, asPage, asFrame] of [[cases.page, true, true], [cases.frame, false, true], [cases.open, false, false]] as const) {
    for (const url of urls) assert.deepEqual([url, isSensitiveOrigin(url), isSensitiveOopifOrigin(url)], [url, asPage, asFrame]);
  }
  for (const host of [...sensitiveSurfaces.hostSuffixes, ...sensitiveSurfaces.blockedHosts, "accounts.example.com"]) {
    assert.equal(isSensitiveOopifOrigin(`https://sub.${host}./x`) && isSensitiveSubframeUrl(`https://${host}./x`), true, host);
  }
  for (const url of [...cases.open, "https://shop.example/checkout", "about:blank"]) assert.equal(isSensitiveSubframeUrl(url), false, url);
});
