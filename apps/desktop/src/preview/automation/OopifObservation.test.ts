// Security guards for cross-process frame detachment and recording-attached subtrees below sensitive frames.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { isSensitiveField } from "@goat2/secret-redaction";
import { autoAttachCoordinatorFor } from "../AutoAttachCoordinator.ts";
import { makeAutoAttachDebugger, makeSnapshot, type FakeOopif } from "./testing/autoAttach.test.harness.ts";
import { buildObservationDraft, SNAPSHOT_STYLES, type DomSnapshot, type FrameTreeNode } from "./ObservationDraftBuilder.ts";
import { createOopifRouter } from "./OopifRouting.ts";

const REF = { threadId: "env:t", tabId: "tab", generation: 1 };
const TREE: FrameTreeNode = { frame: { id: "top", url: "https://app.example/" } };
const top = (): DomSnapshot =>
  makeSnapshot(SNAPSHOT_STYLES, [
    { frameId: "top", url: "https://app.example/", scroll: [0, 0], nodes: [{ tag: "BODY", parent: -1, id: 1, bounds: [0, 0, 1000, 3000] }, { tag: "IFRAME", parent: 0, id: 7, bounds: [400, 450, 350, 300] }] },
  ]) as DomSnapshot;
const EMBED: FakeOopif = { frameId: "embed", parentFrameId: "top", url: "https://embed.example/", ownerBackendNodeId: 7, box: [400, 450, 350, 300] };
const button = (id: number, parent: number) => ({ tag: "BUTTON", parent, id, bounds: [10, 10, 80, 20] as const });
const inner = (id: number, hosts: number) => ({ tag: "IFRAME", parent: 0, id, bounds: [0, 0, 90, 90] as const, hosts });
const embedPage = () => makeSnapshot(SNAPSHOT_STYLES, [
  { frameId: "embed", url: "https://embed.example/", nodes: [{ tag: "BODY", parent: -1, id: 1, bounds: [0, 0, 350, 300] }, button(2, 0), inner(3, 1), inner(4, 3)] },
  { frameId: "pay", url: "https://embed.example/checkout", nodes: [{ tag: "BODY", parent: -1, id: 20, bounds: [0, 0, 90, 90] }, button(21, 0), inner(22, 2)] },
  { frameId: "step", url: "https://embed.example/step", nodes: [button(31, -1)] },
  { frameId: "help", url: "https://embed.example/help", nodes: [button(41, -1)] },
]);
const EMBED_TREE = { frame: { id: "embed", url: "https://embed.example/" }, childFrames: [
  { frame: { id: "pay", parentId: "embed", url: "https://embed.example/checkout" }, childFrames: [{ frame: { id: "step", parentId: "pay", url: "https://embed.example/step" } }] },
  { frame: { id: "help", parentId: "embed", url: "https://embed.example/help" } },
] };
const answers = (command: { method: string; sessionId: string | undefined }) => {
  if (command.method === "DOMSnapshot.captureSnapshot") return embedPage();
  if (command.method === "Accessibility.getFullAXTree") return { nodes: [] };
  if (command.method === "Page.getFrameTree" && command.sessionId?.startsWith("embed#")) return { frameTree: EMBED_TREE };
  if (command.method === "Page.getFrameTree") return { frameTree: { frame: { id: command.sessionId?.split("#")[0] || "top", url: "https://embed.example/" } } };
  return undefined;
};
const observe = async (router: ReturnType<typeof createOopifRouter>, cdp: ReturnType<typeof makeAutoAttachDebugger>) => {
  const { draft } = buildObservationDraft({ ref: REF, surfaceGeneration: 1, title: "", snapshot: top(), ax: [], frameTree: TREE, isSensitiveField });
  return (await router.createOopifStitcher("tab", cdp.debuggee, TREE, { scroll: { x: 0, y: 0 }, scale: 1 })(draft)).draft;
};

describe("cross-process sensitive frame detachment", () => {
  it("detaches sign-in/payment frames asynchronously on attach and navigation without detaching inside the event", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [EMBED], answer: answers });
    const router = createOopifRouter();
    await observe(router, cdp);
    const detached = () => cdp.commands.filter((c) => c.method === "Target.detachFromTarget").map((c) => c.params["sessionId"]);
    const info = (targetId: string, url: string) => ({ targetId, type: "iframe", url, parentFrameId: "top" });
    cdp.emit("Target.attachedToTarget", { sessionId: "pay", targetInfo: info("pay", "https://shop.example/checkout/pay"), waitingForDebugger: false });
    assert.deepEqual(detached(), [], "must not detach synchronously inside Target.attachedToTarget");
    await new Promise((resolve) => setImmediate(resolve));
    assert.deepEqual(detached(), ["pay"]);
    cdp.emit("Target.targetInfoChanged", { targetInfo: info("embed", "https://accounts.google.com/gsi") });
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(cdp.attachedFrames().includes("embed"), false);
    router.clearTab("tab");
  });

  it("closes a same-origin checkout inside a cross-origin frame, and the frames below it", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [EMBED], answer: answers });
    const router = createOopifRouter();
    const draft = await observe(router, cdp);
    assert.deepEqual(draft.elements.map((el) => [el.frameId, el.backendNodeId]), [["embed", 2], ["help", 41]]);
    assert.deepEqual(draft.frames.filter((frame) => frame.omitted).map(({ frameId, omitted, url }) => [frameId, omitted, url]), [["pay", "cross_origin", undefined], ["step", "cross_origin", undefined]]);
    router.clearTab("tab");
  });

  it("leaves out frames below an omitted sensitive frame even when a recording attached them", async () => {
    const signIn: FakeOopif = { ...EMBED, frameId: "signin", url: "https://accounts.google.com/gsi" };
    const below = { frameId: "below", parentFrameId: "unlisted", under: "signin", url: "https://harmless.example/", ownerBackendNodeId: 11, box: [0, 0, 100, 100] as const };
    const cdp = makeAutoAttachDebugger({ oopifs: [signIn, below] });
    const recording = autoAttachCoordinatorFor(cdp.debuggee).acquire({ paused: true });
    await recording.enable();
    await recording.enable(cdp.sessionOf("signin"));
    const router = createOopifRouter();
    await observe(router, cdp);
    assert.equal(cdp.commands.some((c) => c.method === "DOMSnapshot.captureSnapshot"), false);
    assert.deepEqual(cdp.attachedFrames(), ["signin", "below"]);
    router.clearTab("tab");
    await recording.release();
  });
});
