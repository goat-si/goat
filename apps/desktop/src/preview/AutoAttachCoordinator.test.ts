// One auto-attach switch per debugger, shared by observation, screenshots and recordings.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { autoAttachCoordinatorFor } from "./AutoAttachCoordinator.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { createControlSessions } from "./ControlSession.ts";
import { prepareRecordingRedaction } from "./RecordingRedaction.ts";
import { createTabStore } from "./TabLife.ts";
import { makeAutoAttachDebugger } from "./automation/testing/autoAttach.test.harness.ts";
import { makeFakeCdp, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { flush, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const FRAME = { frameId: "oopif", parentFrameId: "top", url: "https://embed.example/" };
const NESTED = { frameId: "nested", parentFrameId: "oopif", under: "oopif", url: "https://deep.example/" };

describe("AutoAttachCoordinator", () => {
  it("keeps auto-attach and every frame session until the last lease is released", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME, NESTED] });
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const observation = coordinator.acquire();
    await observation.enable();
    await observation.enable(cdp.sessionOf("oopif"));
    const capture = coordinator.acquire();
    // Chromium does not report the frames again: the later lease reads them.
    assert.deepEqual(capture.targets().map((target) => target.targetId), ["oopif", "nested"]);
    assert.equal(capture.targets()[1]?.parentSessionId, cdp.sessionOf("oopif"));
    await capture.release();
    assert.equal(cdp.autoAttach(), true);
    assert.deepEqual(cdp.attachedFrames(), ["oopif", "nested"]);
    assert.equal(cdp.commands.some((command) => command.method === "Target.detachFromTarget"), false);
    await observation.release();
    assert.equal(cdp.autoAttach(), false);
    assert.deepEqual(cdp.attachedFrames(), []);
    assert.equal(cdp.listenerCount(), 0);
  });

  it("never lets a release turn off what a lease taken in the same turn turned on", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME] });
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const first = coordinator.acquire();
    await first.enable();
    const released = first.release();
    const second = coordinator.acquire();
    await Promise.all([released, second.enable()]);
    assert.deepEqual(cdp.switchCalls().map(([, on]) => on), [true, false, true]);
    assert.deepEqual(second.targets().map((target) => target.targetId), ["oopif"]);
    await second.release();
  });

  it("attaches new frames paused while a recording asks for it, then lets them run", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME] });
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const recording = coordinator.acquire({ paused: true });
    await recording.enable();
    const observation = coordinator.acquire();
    // An observe during the recording must not let new frames run before the recording's masks are in them.
    await observation.enable();
    await recording.release();
    assert.deepEqual(cdp.switchCalls(), [["", true, true], ["", true, true], ["", true, false]]);
    const resumed = () => cdp.commands.filter((command) => command.method === "Runtime.runIfWaitingForDebugger").map((command) => command.sessionId);
    assert.deepEqual(resumed(), [cdp.sessionOf("oopif")]);
    // Attached for the recording, reported after it ended: nobody else would let this frame run.
    cdp.emit("Target.attachedToTarget", { sessionId: "late", targetInfo: { targetId: "late", type: "iframe" }, waitingForDebugger: true });
    await flush();
    assert.equal(resumed().at(-1), "late");
    await observation.release();
  });

  it("resumes a waiting frame although a holder's own channel is stuck", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME] });
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const asked: string[] = [];
    const capture = coordinator.acquire({
      send: (method, params, sessionId) => {
        asked.push(method);
        return method === "Runtime.runIfWaitingForDebugger" ? new Promise(() => undefined) : cdp.debuggee.sendCommand(method, params, sessionId);
      },
    });
    const recording = coordinator.acquire({ paused: true });
    await recording.enable();
    await recording.release();
    assert.ok(cdp.commands.some((command) => command.method === "Runtime.runIfWaitingForDebugger" && command.sessionId === cdp.sessionOf("oopif")));
    assert.equal(asked.includes("Runtime.runIfWaitingForDebugger"), false);
    await capture.release();
  });

  it("keeps a session another lease may use when one holder drops it, and detaches it after", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME] });
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const observation = coordinator.acquire();
    await observation.enable();
    const capture = coordinator.acquire();
    const sessionId = cdp.sessionOf("oopif") as string;
    observation.dropSession(sessionId);
    assert.deepEqual(cdp.attachedFrames(), ["oopif"]);
    await capture.release();
    assert.deepEqual(cdp.attachedFrames(), []);
    assert.equal(cdp.autoAttach(), true);
    await observation.release();
  });

  it("forgets the sessions below one that ended and tells the holders", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME, NESTED] });
    const gone: string[] = [];
    const lease = autoAttachCoordinatorFor(cdp.debuggee).acquire({ onSessionGone: (sessionId) => gone.push(sessionId.split("#")[0] ?? "") });
    await lease.enable();
    await lease.enable(cdp.sessionOf("oopif"));
    cdp.emit("Target.detachedFromTarget", { sessionId: cdp.sessionOf("oopif") });
    assert.deepEqual(lease.targets(), []);
    assert.deepEqual(gone, ["nested", "oopif"]);
    await lease.release();
  });

  it("ends every lease when the control session's debugger detaches, and a new one starts over", async () => {
    const { port } = makeTestPort();
    const wc = makeTestPreviewWebContents();
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME] });
    let attached = false;
    const detachListeners = new Set<() => void>();
    Object.assign(wc.debugger, {
      isAttached: () => attached,
      attach: () => { attached = true; },
      detach: () => { attached = false; },
      sendCommand: cdp.debuggee.sendCommand,
      on: (event: string, listener: () => void) => { if (event === "detach") detachListeners.add(listener); else cdp.debuggee.on("message", listener); },
      off: (event: string, listener: () => void) => { if (event === "detach") detachListeners.delete(listener); else cdp.debuggee.off("message", listener); },
    });
    const control = createControlSessions({ port, store: createTabStore(port) });
    const session = await control.ensureControlSession(wc as never);
    let lost = 0;
    const lease = session.autoAttach.acquire({ onLost: () => { lost += 1; } });
    await lease.enable();
    assert.equal(lease.isEnabled(), true);
    attached = false;
    cdp.dropDebugger();
    for (const listener of [...detachListeners]) listener();
    assert.equal(lost, 1);
    assert.equal(lease.active(), false);
    assert.equal(lease.isEnabled(), false);
    await assert.rejects(lease.enable(), /lease ended/);
    const sent = cdp.commands.length;
    await lease.release();
    assert.equal(cdp.commands.length, sent, "a lost lease has nothing left to undo");
    await flush();
    const again = await control.ensureControlSession(wc as never);
    const next = again.autoAttach.acquire();
    await next.enable();
    assert.deepEqual(next.targets().map((target) => target.targetId), ["oopif"]);
    await control.detachControlSession(wc.id);
    assert.equal(next.active(), false);
  });
});

describe("screenshots and recordings on the shared switch", () => {
  const frames = [TOP_FRAME, { frameId: "oopif", parentId: "top", sessionId: "s1", ownerBackendNodeId: 88 }];
  const childSessions = [{ sessionId: "s1", targetId: "oopif", parentFrameId: "top" }];
  const input = (cdp: ReturnType<typeof makeFakeCdp>) => ({ debuggee: cdp.debuggee, tabId: "tab", webContentsId: 1, log: () => undefined, token: "t" });

  it("a screenshot shows a frame observation attached before it, and leaves it attached", async () => {
    const cdp = makeFakeCdp({ frames, childSessions, attachOnce: true });
    const observation = autoAttachCoordinatorFor(cdp.debuggee).acquire();
    await observation.enable();
    const redaction = await prepareCaptureRedaction(input(cdp));
    assert.deepEqual(cdp.nodeCalls.filter((call) => call.method === "showOwner").map((call) => call.backendNodeId), [88]);
    await redaction.cleanup();
    assert.equal(cdp.autoAttachCalls().some((call) => call.autoAttach === false), false);
    assert.equal(cdp.methods().includes("Target.detachFromTarget"), false);
    assert.equal(observation.isEnabled(), true);
    // The session outlives the screenshot, so its DOM events are turned off again.
    assert.ok(cdp.commands.some((command) => command.method === "DOM.disable" && command.sessionId === "s1"));
    await observation.release();
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
  });

  it("a recording masks a frame that was attached before it, and hands the switch back", async () => {
    const cdp = makeFakeCdp({ frames, childSessions, attachOnce: true });
    const observation = autoAttachCoordinatorFor(cdp.debuggee).acquire();
    await observation.enable();
    await observation.enable("s1");
    const { clock } = makeTestPort();
    const recording = await prepareRecordingRedaction({ ...input(cdp), timers: clock, onPrivate: () => undefined });
    assert.ok(cdp.commands.some((command) => command.method === "Page.addScriptToEvaluateOnNewDocument" && command.sessionId === "s1"));
    assert.ok(cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 88));
    await recording.cleanup();
    const last = (sessionId: string | undefined) =>
      cdp.commands.filter((command) => command.method === "Target.setAutoAttach" && command.sessionId === sessionId).at(-1)?.params;
    assert.equal(last(undefined)?.["autoAttach"], true);
    assert.equal(last(undefined)?.["waitForDebuggerOnStart"], false);
    assert.equal(last("s1")?.["waitForDebuggerOnStart"], false);
    assert.equal(observation.targets().length, 1);
    await observation.release();
  });
});
