// Live recording redaction (lane P3-B plan 2b, Revision A1/A2): the 2a mask held for a whole recording. The fake CDP
// of test-fixtures/captureTestkit.ts answers for the page; the in-page helpers run in the Electron smoke (record.mjs).
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { FrameVerification } from "./captureRedactionPage.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import {
  decideLive,
  prepareRecordingRedaction,
  RECORDING_FRAME_SETUP_TIMEOUT_MS,
  RECORDING_VERIFY_INTERVAL_MS,
} from "./RecordingRedaction.ts";
import { makeFakeCdp, type FakeChildSession, type FakeFrame, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { flush, makeClock } from "../test-fixtures/previewTestkit.ts";

const FAILED: FrameVerification = { ok: false, forced: 1, failures: 1 };
const OK: FrameVerification = { ok: true, forced: 0, failures: 0 };

const prepare = (cdp: ReturnType<typeof makeFakeCdp>, clock = makeClock()) => {
  const flags: boolean[] = [];
  const logs: string[] = [];
  const redaction = prepareRecordingRedaction({
    debuggee: cdp.debuggee,
    tabId: "tab_1",
    webContentsId: 42,
    log: (line) => logs.push(line),
    timers: clock,
    onPrivate: (isPrivate) => flags.push(isPrivate),
    token: "t0",
  });
  return { redaction, flags, logs, clock };
};

/** Runs the loops for ms (manual clock, each tick's CDP traffic flushed). */
const run = async (clock: ReturnType<typeof makeClock>, ms: number) => {
  for (let elapsed = 0; elapsed < ms; elapsed += RECORDING_VERIFY_INTERVAL_MS) {
    clock.advance(RECORDING_VERIFY_INTERVAL_MS);
    await flush(200);
  }
};

const commandIndex = (cdp: ReturnType<typeof makeFakeCdp>, test: (command: (typeof cdp.commands)[number]) => boolean) =>
  cdp.commands.findIndex(test);
const evaluates = (method: string) => (command: { method: string; params: Record<string, unknown> }) =>
  command.method === "Runtime.evaluate" && String(command.params["expression"]).includes(`].${method}(`);

describe("decideLive", () => {
  it("clears only fields and texts the shared ruleset finds harmless", () => {
    const decision = decideLive({
      fields: [
        { index: 0, type: "password", autocomplete: null, name: null, id: null, value: "hunter2" },
        { index: 1, type: "text", autocomplete: null, name: "q", id: null, value: "cats" },
        { index: 2, type: "text", autocomplete: null, name: null, id: null, value: "sk-live0123456789abcdefXYZ" },
      ],
      texts: [
        { index: 0, texts: ["Hello", "world"] },
        { index: 1, texts: ["fine", "Authorization: Bearer abcdefghijkl0123"] },
      ],
    });
    assert.deepEqual(decision, { show: [1], unmask: [0] });
  });
});

describe("prepareRecordingRedaction", () => {
  it("reuses setup's unchanged document snapshot and verifies against a fresh one", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const held = await prepare(cdp).redaction;
    assert.equal(cdp.commands.filter((command) => command.method === "DOM.getDocument").length, 2);
    await held.cleanup();
  });
  it("backs off quiet document scans and scans immediately after a shadow-root event", async () => {
    const roots: number[] = [];
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, shadowRoots: roots, adopt: "bare" }] });
    const { redaction, clock, flags } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    const scans = () => cdp.commands.filter((command) => command.method === "DOM.getDocument").length;
    const before = scans();
    await run(clock, 8_000);
    assert.ok(scans() - before < 8);
    const quiet = scans();
    roots.push(55);
    cdp.emit("DOM.shadowRootPushed", {});
    await flush(200);
    assert.ok(scans() > quiet);
    assert.deepEqual(flags, [true, false]);
    await run(clock, 1_000);
    assert.ok(scans() > quiet + 1);
    await held.cleanup();
  });
  const sameProcessChild: FakeFrame = { frameId: "child", parentId: "top", ownerBackendNodeId: 77, fields: [{ value: "x" }] };
  const crossProcess: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "s1", ownerBackendNodeId: 88 };
  const child: FakeChildSession = { sessionId: "s1", targetId: "oopif", parentFrameId: "top" };

  it("hooks the main world of every existing frame and adds the new-document scripts before the first verification", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME, sameProcessChild, crossProcess], childSessions: [child] });
    const { redaction } = prepare(cdp);
    const held = await redaction;
    const firstVerify = commandIndex(cdp, evaluates("verify"));
    const installs = cdp.commands
      .map((command, index) => ({ command, index }))
      .filter(({ command }) => command.method === "Runtime.callFunctionOn" && String(command.params["functionDeclaration"]).includes("recordingMainWorldHook"));
    // The top document, its same-process child and the cross-process frame's document.
    assert.equal(installs.length, 3);
    assert.deepEqual(cdp.mainWorldCalls.map((call) => call.sessionId), [undefined, undefined, "s1"]);
    assert.ok(installs.every(({ index }) => index < firstVerify), "main world hooked before the first verify");
    // Both new-document scripts in both sessions: the isolated helper (with the world name) and the main-world hook.
    const scripts = cdp.commands.filter((command) => command.method === "Page.addScriptToEvaluateOnNewDocument");
    assert.deepEqual(
      scripts.map((command) => [command.sessionId, command.params["worldName"] ?? "main"]),
      [
        [undefined, "goat2-recording-redaction"],
        [undefined, "main"],
        ["s1", "goat2-recording-redaction"],
        ["s1", "main"],
      ],
    );
    assert.match(String(scripts[0]!.params["source"]), /^\(function captureRedactionPage[\s\S]*, true\)$/u);
    // Later frames attach paused.
    assert.deepEqual(
      cdp.commands.filter((command) => command.method === "Target.setAutoAttach").map((command) => [command.sessionId, command.params["waitForDebuggerOnStart"]]),
      [
        [undefined, true],
        ["s1", true],
      ],
    );
    // Verified frames show their elements.
    assert.deepEqual(
      cdp.nodeCalls.filter((call) => call.method === "showOwner").map((call) => call.backendNodeId).sort(),
      [77, 88],
    );
    assert.equal(held.isPrivate(), false);
    await held.cleanup();
  });

  it("refuses to start when the top frame's mask does not hold", async () => {
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [FAILED] }] });
    const { redaction } = prepare(cdp);
    await assert.rejects(redaction, (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch");
    // Refused = undone: the helper was cleaned and the scripts removed.
    assert.ok(cdp.helperCalls.some((call) => call.method === "cleanup"));
    assert.ok(cdp.methods().includes("Page.removeScriptToEvaluateOnNewDocument"));
  });

  it("holds a new cross-process frame paused until its scripts are in, then shows it once it is masked", async () => {
    const frames: FakeFrame[] = [TOP_FRAME];
    const childSessions: FakeChildSession[] = [];
    const cdp = makeFakeCdp({ frames, childSessions });
    const { redaction, clock } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    frames.push({ frameId: "late", parentId: "top", sessionId: "s2", ownerBackendNodeId: 91, fields: [{ type: "password", value: "pw" }] });
    childSessions.push({ sessionId: "s2", targetId: "late", parentFrameId: "top" });
    cdp.emit("Target.attachedToTarget", { sessionId: "s2", targetInfo: { type: "iframe", targetId: "late", parentFrameId: "top" }, waitingForDebugger: true });
    await flush(200);
    const resumed = commandIndex(cdp, (command) => command.method === "Runtime.runIfWaitingForDebugger" && command.sessionId === "s2");
    const scripts = cdp.commands
      .map((command, index) => ({ command, index }))
      .filter(({ command }) => command.method === "Page.addScriptToEvaluateOnNewDocument" && command.sessionId === "s2");
    assert.equal(scripts.length, 2);
    assert.ok(resumed > scripts[1]!.index, "resumed only after both scripts were added");
    // Still hidden: its document has not committed yet.
    assert.ok(!cdp.nodeCalls.some((call) => call.backendNodeId === 91));
    cdp.emit("Page.frameNavigated", { frame: { id: "late", parentId: "top" } }, "s2");
    await flush(200);
    const verifiedAt = cdp.helperCalls.findIndex((call) => call.frameId === "late" && call.method === "verify");
    const shownAt = cdp.helperCalls.findIndex((call) => call.method === "showOwner" && call.args[0] === 91);
    assert.ok(verifiedAt >= 0 && shownAt > verifiedAt, "shown after its masks were verified");
    // Its own element was hidden, so no private frame was needed.
    await run(clock, 500);
    assert.equal(held.isPrivate(), false);
    await held.cleanup();
  });

  it("resumes a new frame whose setup fails and keeps its element hidden", async () => {
    const frames: FakeFrame[] = [TOP_FRAME];
    const childSessions: FakeChildSession[] = [];
    const cdp = makeFakeCdp({ frames, childSessions, failScripts: new Set(["s3"]) });
    const { redaction, logs, clock } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    frames.push({ frameId: "bad", parentId: "top", sessionId: "s3", ownerBackendNodeId: 92 });
    childSessions.push({ sessionId: "s3", targetId: "bad", parentFrameId: "top" });
    cdp.emit("Target.attachedToTarget", { sessionId: "s3", targetInfo: { type: "iframe", targetId: "bad", parentFrameId: "top" }, waitingForDebugger: true });
    await flush(200);
    assert.ok(cdp.commands.some((command) => command.method === "Runtime.runIfWaitingForDebugger" && command.sessionId === "s3"));
    cdp.emit("Page.frameNavigated", { frame: { id: "bad", parentId: "top" } }, "s3");
    await run(clock, 1_000);
    assert.ok(!cdp.nodeCalls.some((call) => call.backendNodeId === 92), "element stays hidden");
    assert.ok(logs.some((line) => line.includes("stays hidden (setup")));
    await held.cleanup();
  });

  it("resumes a new frame after the 2 s setup timeout", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], childSessions: [], hang: new Set(["Page.enable@s4"]) });
    const { redaction, clock } = prepare(cdp);
    const held = await redaction;
    cdp.emit("Target.attachedToTarget", { sessionId: "s4", targetInfo: { type: "iframe", targetId: "slow", parentFrameId: "top" }, waitingForDebugger: true });
    await flush(100);
    const resumedOn = () => cdp.commands.some((command) => command.method === "Runtime.runIfWaitingForDebugger" && command.sessionId === "s4");
    assert.equal(resumedOn(), false);
    clock.advance(RECORDING_FRAME_SETUP_TIMEOUT_MS);
    await flush(100);
    assert.equal(resumedOn(), true);
    await held.cleanup();
  });

  it("goes private while a mask is unverified and back once it verifies", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const { redaction, flags, clock } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    await run(clock, 500);
    assert.deepEqual(flags, []);
    cdp.setVerify("top", [FAILED]);
    await run(clock, 250);
    assert.deepEqual(flags, [true]);
    cdp.setVerify("top", [OK]);
    await run(clock, 250);
    assert.deepEqual(flags, [true, false]);
    // A top-level navigation is private until the new document is admitted.
    cdp.emit("Page.frameNavigated", { frame: { id: "top" } });
    assert.deepEqual(flags, [true, false, true]);
    await flush(200);
    assert.deepEqual(flags, [true, false, true, false]);
    await held.cleanup();
  });

  it("treats a shadow root found without the mask as unverified until checked", async () => {
    const shadowRoots = [55];
    const cdp = makeFakeCdp({ frames: [{ ...TOP_FRAME, shadowRoots, adopt: "bare" }] });
    const { redaction, flags, logs } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    assert.deepEqual(flags, []);
    // A root the main-world hook never saw (say, declarative shadow DOM) shows up.
    shadowRoots.push(56);
    cdp.emit("Runtime.bindingCalled", { name: "goat2RecordingShadowt0", payload: "" });
    await flush(200);
    assert.deepEqual(flags, [true, false]);
    assert.ok(logs.some((line) => line.includes("had no mask until now")));
    await held.cleanup();
  });

  it("clears masks only through the shared ruleset, every 500 ms", async () => {
    const cdp = makeFakeCdp({
      frames: [
        {
          ...TOP_FRAME,
          liveCandidates: [
            {
              fields: [
                { index: 0, type: "password", autocomplete: null, name: null, id: null, value: "hunter2" },
                { index: 1, type: "search", autocomplete: null, name: "q", id: null, value: "cats" },
              ],
              texts: [{ index: 0, texts: ["Bearer abcdefghijklmnop"] }, { index: 1, texts: ["plain"] }],
            },
            { fields: [], texts: [] },
          ],
        },
      ],
    });
    const { redaction, clock } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    await run(clock, 250);
    assert.equal(cdp.helperCalls.filter((call) => call.method === "liveCandidates").length, 0);
    await run(clock, 250);
    const clears = cdp.helperCalls.filter((call) => call.method === "clear");
    assert.deepEqual(clears.map((call) => call.args[0]), [{ show: [1], unmask: [1] }]);
    await run(clock, 1_000);
    // Nothing new to decide: no further clear.
    assert.equal(cdp.helperCalls.filter((call) => call.method === "clear").length, 1);
    await held.cleanup();
  });

  it("undoes everything on cleanup and lowers the private flag", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME, crossProcess], childSessions: [child] });
    const { redaction, flags, clock } = prepare(cdp);
    const held = await redaction;
    held.startHold();
    cdp.setVerify("top", [FAILED]);
    await run(clock, 250);
    assert.deepEqual(flags, [true]);
    await held.cleanup();
    assert.deepEqual(flags, [true, false]);
    assert.deepEqual(
      cdp.helperCalls.filter((call) => call.method === "cleanup").map((call) => call.frameId).sort(),
      ["oopif", "top"],
    );
    assert.equal(cdp.mainWorldCalls.filter((call) => call.kind === "uninstall").length, 2);
    assert.equal(cdp.commands.filter((command) => command.method === "Page.removeScriptToEvaluateOnNewDocument").length, 4);
    assert.ok(cdp.commands.some((command) => command.method === "Runtime.removeBinding"));
    assert.ok(cdp.commands.some((command) => command.method === "Target.detachFromTarget" && command.params["sessionId"] === "s1"));
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);
    // No tick after cleanup.
    const count = cdp.commands.length;
    await run(clock, 1_000);
    assert.equal(cdp.commands.length, count);
  });
});
