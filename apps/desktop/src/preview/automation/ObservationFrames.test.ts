// What an observation says about elements of same-process iframes that are out of sight, and which text runs it leaves out.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { buildObservationDraft, SNAPSHOT_STYLES, type AxNode, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { makeSnapshot, type SnapshotNode } from "./testing/autoAttach.test.harness.ts";

const ROOT: FrameTreeNode["frame"] = { id: "top", url: "https://app.example/" };
const draftOf = (snapshot: unknown, frameTree: FrameTreeNode, ax: ReadonlyArray<AxNode> = [], viewport?: { readonly width: number; readonly height: number }) =>
  buildObservationDraft({
    ref: { threadId: "env:t", tabId: "tab", generation: 1 }, surfaceGeneration: 1, title: "", snapshot: snapshot as DomSnapshot, ax, frameTree, isSensitiveField,
    ...(viewport ? { viewport } : {}),
  }).draft;

describe("elements of a same-process iframe that is partly out of sight", () => {
  const offscreen = (scrollY: number, innerScrollY: number, viewport?: { readonly width: number; readonly height: number }) => {
    const snapshot = makeSnapshot(SNAPSHOT_STYLES, [
      { frameId: "top", url: ROOT.url, scroll: [0, scrollY], nodes: [{ tag: "IFRAME", parent: -1, id: 1, bounds: [50, 1000, 300, 200], hosts: 1 }] },
      { frameId: "same", url: "https://app.example/same", scroll: [0, innerScrollY], nodes: [{ tag: "BUTTON", parent: -1, id: 2, bounds: [10, 20, 90, 20] }, { tag: "BUTTON", parent: -1, id: 3, bounds: [10, 320, 90, 20] }] },
    ]);
    const draft = draftOf(snapshot, { frame: ROOT, childFrames: [{ frame: { id: "same", url: "https://app.example/same" } }] }, [], viewport);
    return [2, 3].map((id) => draft.elements.find((element) => element.backendNodeId === id)?.states?.includes("offscreen") === true);
  };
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

describe("a text run that only repeats a name", () => {
  const texts = (nodes: SnapshotNode[], names: Readonly<Record<number, readonly [role: string, name: string]>>) => {
    const ax = Object.entries(names).map(([id, [role, name]]) => ({ backendDOMNodeId: Number(id), role: { value: role }, name: { value: name } }));
    return draftOf(makeSnapshot(SNAPSHOT_STYLES, [{ frameId: "top", url: ROOT.url, nodes }]), { frame: ROOT }, ax).elements.flatMap((element) => (element.text === undefined ? [] : [element.text]));
  };
  const box = [0, 0, 100, 20] as const;

  it("is left out below the element that has it, also through wrappers that are not listed", () => {
    assert.deepEqual(texts([{ tag: "BUTTON", parent: -1, id: 1, bounds: box }, { parent: 0, id: 2, text: " Save\n", bounds: box }], { 1: ["button", "Save"] }), []);
    assert.deepEqual(texts([{ tag: "A", parent: -1, id: 1, bounds: box }, { tag: "SPAN", parent: 0, id: 2, bounds: box }, { parent: 1, id: 3, text: "Home", bounds: box }], { 1: ["link", "Home"] }), []);
  });

  it("stays when it says something else, has no listed parent, or its name would be cut", () => {
    const part: SnapshotNode[] = [{ tag: "BUTTON", parent: -1, id: 1, bounds: box }, { parent: 0, id: 2, text: "Save", bounds: box }];
    assert.deepEqual(texts(part, { 1: ["button", "Save all"] }), ["Save"]);
    assert.deepEqual(texts([{ tag: "P", parent: -1, id: 1, bounds: box }, { parent: 0, id: 2, text: "Save", bounds: box }], {}), ["Save"]);
    const long = "word ".repeat(400).trim();
    assert.deepEqual(texts([{ tag: "H1", parent: -1, id: 1, bounds: box }, { parent: 0, id: 2, text: long, bounds: box }], { 1: ["heading", long] }), [long]);
    // A nearer element with another name stands between them.
    assert.deepEqual(
      texts([{ tag: "SECTION", parent: -1, id: 1, bounds: box }, { tag: "BUTTON", parent: 0, id: 2, bounds: box }, { parent: 1, id: 3, text: "Email", bounds: box }], { 1: ["region", "Email"], 2: ["button", "Send Email"] }),
      ["Email"],
    );
  });
});
