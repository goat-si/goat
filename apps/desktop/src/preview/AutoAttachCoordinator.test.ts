// Concurrency/lifecycle guards for the shared CDP auto-attach switch.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { autoAttachCoordinatorFor } from "./AutoAttachCoordinator.ts";
import { createControlSessions } from "./ControlSession.ts";
import { createTabStore } from "./TabLife.ts";
import { makeAutoAttachDebugger } from "./automation/testing/autoAttach.test.harness.ts";
import { flush, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const FRAME = { frameId: "oopif", parentFrameId: "top", url: "https://embed.example/" };
const NESTED = { frameId: "nested", parentFrameId: "oopif", under: "oopif", url: "https://deep.example/" };

describe("AutoAttachCoordinator", () => {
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

  it("attaches new frames paused while a recording asks for it, and resumes waiting frames even if a holder stalls", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME] });
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const capture = coordinator.acquire({
      send: (method, params, sessionId) =>
        method === "Runtime.runIfWaitingForDebugger" ? new Promise(() => undefined) : cdp.debuggee.sendCommand(method, params, sessionId),
    });
    const recording = coordinator.acquire({ paused: true });
    await recording.enable();
    const observation = coordinator.acquire();
    await observation.enable();
    await recording.release();
    assert.deepEqual(cdp.switchCalls(), [["", true, true], ["", true, true], ["", true, false]]);
    const resumed = () => cdp.commands.filter((command) => command.method === "Runtime.runIfWaitingForDebugger").map((command) => command.sessionId);
    assert.deepEqual(resumed(), [cdp.sessionOf("oopif")]);
    cdp.emit("Target.attachedToTarget", { sessionId: "late", targetInfo: { targetId: "late", type: "iframe" }, waitingForDebugger: true });
    await flush();
    assert.equal(resumed().at(-1), "late");
    await observation.release();
    await capture.release();
  });

  it("keeps shared sessions until all holders drop and forgets descendants when a parent detaches", async () => {
    const cdp = makeAutoAttachDebugger({ oopifs: [FRAME, NESTED] });
    const gone: string[] = [];
    const coordinator = autoAttachCoordinatorFor(cdp.debuggee);
    const observation = coordinator.acquire({ onSessionGone: (sessionId) => gone.push(sessionId.split("#")[0] ?? "") });
    await observation.enable();
    await observation.enable(cdp.sessionOf("oopif"));
    const capture = coordinator.acquire();
    observation.dropSession(cdp.sessionOf("oopif") as string);
    assert.deepEqual(cdp.attachedFrames(), ["oopif", "nested"]);
    cdp.emit("Target.detachedFromTarget", { sessionId: cdp.sessionOf("oopif") });
    assert.deepEqual(gone, ["nested", "oopif"]);
    await capture.release();
    await observation.release();
    assert.equal(cdp.autoAttach(), false);
    assert.equal(cdp.listenerCount(), 0);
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
    attached = false;
    cdp.dropDebugger();
    for (const listener of [...detachListeners]) listener();
    assert.equal(lost, 1);
    assert.equal(lease.active(), false);
    await assert.rejects(lease.enable(), /lease ended/);
    await flush();
    const next = (await control.ensureControlSession(wc as never)).autoAttach.acquire();
    await next.enable();
    assert.deepEqual(next.targets().map((target) => target.targetId), ["oopif"]);
    await control.detachControlSession(wc.id);
    assert.equal(next.active(), false);
  });
});
