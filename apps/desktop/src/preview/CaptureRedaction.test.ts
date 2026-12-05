// Capture-time redaction (lane P3-B plan 2a, Revision A2): main decides with @goat2/secret-redaction only, masks
// stay until a frame is verified, a mask that does not hold refuses the capture, everything is undone. The in-page
// helper itself runs in the Electron smoke; here the fake CDP of test-fixtures/captureTestkit.ts answers for it.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { decideFrame, prepareCaptureRedaction, CAPTURE_TEXT_BUDGET_BYTES } from "./CaptureRedaction.ts";
import type { CollectedFrame } from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { makeFakeCdp, type FakeFrame, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";

const field = (index: number, attributes: Partial<CollectedFrame["fields"][number]>, value: string) => ({
  index,
  type: "text",
  autocomplete: null,
  name: null,
  id: null,
  ...attributes,
  value,
});

const prepare = (cdp: ReturnType<typeof makeFakeCdp>, logs: string[] = []) =>
  prepareCaptureRedaction({
    debuggee: cdp.debuggee,
    tabId: "tab_1",
    webContentsId: 42,
    log: (line) => logs.push(line),
    token: "t0",
  });

describe("decideFrame", () => {
  it("masks secret fields and secret values and shows the rest", () => {
    const decision = decideFrame({
      fields: [
        field(0, { type: "password" }, "hunter2"),
        field(1, { autocomplete: "one-time-code" }, "123456"),
        field(2, { type: "select-one", autocomplete: "cc-exp" }, "12/29"),
        field(3, { name: "api_key" }, "xyz"),
        field(4, {}, "sk-live0123456789abcdefXYZ"),
        field(5, {}, "visible-text"),
        field(6, { id: "searchbox", type: "search" }, "cats"),
      ],
      texts: [],
      used: 0,
      overflow: false,
    });
    assert.deepEqual(decision.show, [5, 6]);
  });

  it("masks a text node holding a Bearer token and leaves ordinary text", () => {
    const decision = decideFrame({
      fields: [],
      texts: [
        { index: 0, text: "Welcome back" },
        { index: 1, text: "Authorization: Bearer abcdefghijkl0123" },
        { index: 2, text: "curl -H 'x' Bearer abcdefghijklmnop" },
        { index: 3, text: "token sk-live0123456789abcdefXYZ here" },
      ],
      used: 0,
      overflow: false,
    });
    assert.deepEqual(decision.mask, [1, 2, 3]);
    assert.equal(decision.maskAllText, false);
  });

  it("masks every text-bearing element once the text budget ran out", () => {
    assert.equal(decideFrame({ fields: [], texts: [], used: CAPTURE_TEXT_BUDGET_BYTES, overflow: true }).maskAllText, true);
  });

  it("masks non-sensitive fields and text nodes echoing thread-filled secrets (R1-P1-1)", () => {
    const decision = decideFrame(
      {
        fields: [
          field(0, { type: "text", name: "notes" }, "my-thread-secret-9988"),
          field(1, { type: "text", name: "memo" }, "prefix my-thread-secret-9988 suffix"),
          field(2, { type: "text", name: "safe" }, "ordinary value"),
        ],
        texts: [
          { index: 0, text: "Safe paragraph" },
          { index: 1, text: "Echoed: my-thread-secret-9988" },
        ],
        used: 0,
        overflow: false,
      },
      { filledSecrets: ["my-thread-secret-9988"] },
    );
    assert.deepEqual(decision.show, [2]);
    assert.deepEqual(decision.mask, [1]);
  });
});

describe("prepareCaptureRedaction", () => {
  it("reuses the initial document snapshot during setup but rescans at the capture verification boundary", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, shadowRoots: [55] }] });
    const redaction = await prepare(cdp);
    const scans = () => cdp.commands.filter((command) => command.method === "DOM.getDocument").length;
    assert.equal(scans(), 1);
    await redaction.verify();
    assert.equal(scans(), 2);
    await redaction.cleanup();
  });
  it("installs, collects, applies the shared decision and verifies every frame, then undoes everything", async () => {
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, fields: [{ type: "password", value: "hunter2" }, { value: "visible-text" }], shadowRoots: [55] }],
    });
    const redaction = await prepare(cdp);
    const top = cdp.helperCalls.filter((call) => call.frameId === "top").map((call) => call.method);
    // Verification looks for shadow roots again (a repeat is a no-op in the page) before it checks.
    assert.deepEqual(top, ["addRoot", "collect", "apply", "addRoot", "verify"]);
    assert.deepEqual(cdp.helperCalls.find((call) => call.method === "collect")?.args, [CAPTURE_TEXT_BUDGET_BYTES]);
    assert.deepEqual(cdp.helperCalls.find((call) => call.method === "apply")?.args, [{ show: [1], mask: [], maskAllText: false }]);
    assert.deepEqual(cdp.nodeCalls[0], { frameId: "top", method: "addRoot", backendNodeId: 55 });
    assert.deepEqual(cdp.autoAttachCalls(), [{ autoAttach: true, sessionId: undefined }]);

    await redaction.verify();
    await redaction.cleanup();
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);
    assert.ok(cdp.methods().includes("DOM.disable"));
  });

  it("keeps a frame's element hidden until that frame was masked and verified", async () => {
    const frames: FakeFrame[] = [
      TOP_FRAME,
      { frameId: "same-process", parentId: "top", ownerBackendNodeId: 70, texts: ["inner"] },
      { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, fields: [{ type: "password", value: "x" }] },
      { frameId: "unscriptable", parentId: "top", ownerBackendNodeId: 72, failInstall: true },
    ];
    const cdp = makeFakeCdp({
      frames,
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
    });
    const logs: string[] = [];
    const redaction = await prepare(cdp, logs);
    const order = cdp.helperCalls.map((call) => `${call.frameId}:${call.method}`);
    const verifiedAt = (frameId: string) => order.indexOf(`${frameId}:verify`);
    const ownerShownAt = (backendNodeId: number) =>
      cdp.helperCalls.findIndex((call) => call.method === "showOwner" && call.args[0] === backendNodeId);
    assert.ok(verifiedAt("same-process") >= 0 && ownerShownAt(70) > verifiedAt("same-process"));
    // The cross-process frame was reached through its own flattened session and verified there.
    assert.ok(cdp.commands.some((command) => command.method === "Page.getFrameTree" && command.sessionId === "S1"));
    assert.ok(verifiedAt("oopif") >= 0 && ownerShownAt(71) > verifiedAt("oopif"));
    // Every owner is shown from the parent frame's world.
    assert.deepEqual(
      cdp.nodeCalls.filter((call) => call.method === "showOwner").map((call) => call.frameId),
      ["top", "top"],
    );
    // A frame that cannot be scripted stays hidden (no show for its element), and the capture still goes on.
    assert.equal(ownerShownAt(72), -1);
    assert.ok(logs.some((line) => line.includes("unscriptable stays hidden")));
    await redaction.cleanup();
    assert.ok(cdp.commands.some((command) => command.method === "Target.detachFromTarget" && command.params["sessionId"] === "S1"));
  });

  it("splits the text budget across frames", async () => {
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, texts: ["abcd"] }, { frameId: "child", parentId: "top", ownerBackendNodeId: 9 }],
    });
    await (await prepare(cdp)).cleanup();
    const budgets = cdp.helperCalls.filter((call) => call.method === "collect").map((call) => call.args[0]);
    assert.deepEqual(budgets, [CAPTURE_TEXT_BUDGET_BYTES, CAPTURE_TEXT_BUDGET_BYTES - 4]);
  });

  it("refuses when a mask does not hold and still undoes everything", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [{ ok: false, forced: 1, failures: 1 }] }] });
    await assert.rejects(prepare(cdp), (error: unknown) => {
      assert.ok(error instanceof PreviewCaptureRedactionError);
      assert.equal(error.reason, "verification-mismatch");
      return true;
    });
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);
  });

  it("refuses when the top frame cannot be masked", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, failInstall: true }] });
    await assert.rejects(prepare(cdp), (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "mask-failed");
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
  });

  it("refuses at the last check when a mask stopped holding after it was first verified", async () => {
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, verify: [{ ok: true, forced: 0, failures: 0 }, { ok: false, forced: 1, failures: 1 }] }],
    });
    const redaction = await prepare(cdp);
    await assert.rejects(redaction.verify(), (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch");
    await redaction.cleanup();
  });

  it("refuses when a shown frame lost its masks (it navigated) after it was verified", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME, { frameId: "child", parentId: "top", ownerBackendNodeId: 9 }] });
    const redaction = await prepare(cdp);
    assert.ok(cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 9));
    cdp.loseContext("child");
    await assert.rejects(redaction.verify(), (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch");
    await redaction.cleanup();
  });
});
