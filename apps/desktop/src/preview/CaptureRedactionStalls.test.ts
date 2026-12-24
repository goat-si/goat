// Capture-time redaction when the page's debugger stalls (lane P3-B plan 2a): CDP commands that never answer, a frame
// whose unmask does not answer and shown frames whose shadow roots cannot be checked. Every command is bounded, so a
// stalled capture settles, refuses where a mask could not be proven and frees the tab. The rest of the capture
// redaction tests are in CaptureRedaction.test.ts; the fake CDP of test-fixtures/captureTestkit.ts answers here too.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { AsyncLock } from "./asyncLock.ts";
import { makeFakeCdp, type FakeFrame, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";

describe("prepareCaptureRedaction with CDP commands that never answer", () => {
  // A cross-process ad frame that drops a CDP command mid-redirect used to hold the tab's capture lock and the
  // auto-attach hold until the tab closed. Every command is bounded now; each test fails as "wedged" without that.
  const FAST = { commandMs: 25, documentMs: 25 } as const;
  const settlesWithin = async <A>(ms: number, work: Promise<A>): Promise<A> => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        work,
        new Promise<never>((_resolve, reject) => {
          // discipline-allow: test-fixed-sleep watchdog only: turns a wedged capture into a failure, never read back
          timer = setTimeout(() => reject(new Error(`capture still pending after ${ms}ms (wedged)`)), ms);
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  };
  const OOPIF: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, texts: ["ad"] };
  const captureOnTab = (lock: AsyncLock, cdp: ReturnType<typeof makeFakeCdp>, logs: string[], token: string) =>
    lock.run(async () => {
      const redaction = await prepareCaptureRedaction({
        debuggee: cdp.debuggee,
        tabId: "tab_1",
        webContentsId: 42,
        log: (line) => logs.push(line),
        token,
        timeouts: FAST,
      });
      try {
        await redaction.verify();
        return "captured" as const;
      } finally {
        await redaction.cleanup();
      }
    });
  const rootAutoAttachOn = (cdp: ReturnType<typeof makeFakeCdp>) =>
    cdp.autoAttachCalls().filter((call) => call.autoAttach === true && call.sessionId === undefined).length;

  it("settles a capture whose nested auto-attach never answers, keeps that frame masked and frees the tab", async () => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, OOPIF],
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
      hang: new Set(["Target.setAutoAttach@S1"]),
    });
    const lock = new AsyncLock();
    const logs: string[] = [];

    assert.equal(await settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w1")), "captured");
    assert.equal(lock.locked, false);
    // The silent session is never used again: its frame stays behind the parent's mask.
    assert.equal(cdp.nodeCalls.filter((call) => call.method === "showOwner").length, 0);
    assert.equal(cdp.commands.filter((command) => command.sessionId === "S1").length, 1);
    assert.ok(logs.some((line) => /Target\.setAutoAttach timed out after 25ms/u.test(line)), logs.join("\n"));
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(cdp.listenerCount(), 0);

    // The next screenshot on the same tab runs its own auto-attach (the hold was released) and completes.
    assert.equal(await settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w2")), "captured");
    assert.equal(rootAutoAttachOn(cdp), 2);
    assert.equal(lock.locked, false);
  });

  it("refuses a capture whose top-level auto-attach never answers and lets the next one succeed", async () => {
    const hang = new Set(["Target.setAutoAttach@"]);
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], hang });
    const lock = new AsyncLock();
    const logs: string[] = [];

    await assert.rejects(
      settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w1")),
      (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "mask-failed",
    );
    assert.equal(lock.locked, false);
    assert.equal(cdp.listenerCount(), 0);
    // Nothing was installed in a page that did not answer, and no pixels were allowed.
    assert.equal(cdp.helperCalls.length, 0);

    hang.clear();
    assert.equal(await settlesWithin(2_000, captureOnTab(lock, cdp, logs, "w2")), "captured");
    assert.equal(rootAutoAttachOn(cdp), 2);
    assert.deepEqual(cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
  });

  it("asks every stalled cross-process frame at once, so stalls do not add up", async () => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, OOPIF, { frameId: "oopif2", parentId: "top", sessionId: "S2", ownerBackendNodeId: 72 }],
      childSessions: [
        { sessionId: "S1", targetId: "oopif", parentFrameId: "top" },
        { sessionId: "S2", targetId: "oopif2", parentFrameId: "top" },
      ],
      hang: new Set(["Target.setAutoAttach@S1", "Target.setAutoAttach@S2"]),
    });
    const nestedAsked = () =>
      cdp.autoAttachCalls().filter((call) => call.sessionId === "S1" || call.sessionId === "S2").length;
    let askedAtFirstTimeout: number | undefined;
    const redaction = await settlesWithin(
      2_000,
      prepareCaptureRedaction({
        debuggee: cdp.debuggee,
        tabId: "tab_1",
        webContentsId: 42,
        log: (line) => {
          if (askedAtFirstTimeout === undefined && line.includes("timed out")) askedAtFirstTimeout = nestedAsked();
        },
        token: "w1",
        timeouts: FAST,
      }),
    );
    await redaction.cleanup();
    assert.equal(askedAtFirstTimeout, 2);
    assert.equal(cdp.nodeCalls.filter((call) => call.method === "showOwner").length, 0);
  });

  it("refuses the capture when the top page does not say that it painted, and goes on without an iframe that does not", async () => {
    for (const [silent, answered] of [["top", false], ["child", true]] as const) {
      const cdp = makeFakeCdp({ frames: [TOP_FRAME, { frameId: "child", parentId: "top", ownerBackendNodeId: 9 }] });
      const contexts: string[] = [];
      const debuggee = {
        ...cdp.debuggee,
        sendCommand: async (method: string, params: Record<string, unknown> = {}, sessionId?: string) => {
          if (method === "Page.createIsolatedWorld") {
            const world = (await cdp.debuggee.sendCommand(method, params, sessionId)) as { executionContextId: number };
            contexts[world.executionContextId] = String(params["frameId"]);
            return world;
          }
          if (String(params["expression"]).includes(".painted(") && contexts[Number(params["contextId"])] === silent) return new Promise(() => undefined);
          return cdp.debuggee.sendCommand(method, params, sessionId);
        },
      };
      const redaction = await prepareCaptureRedaction({ debuggee, tabId: "tab_1", webContentsId: 42, log: () => undefined, token: silent, timeouts: FAST });
      const checked = await settlesWithin(2_000, redaction.verify().then(() => true, () => false));
      assert.equal(checked, answered, silent);
      await redaction.cleanup();
    }
  });

  it("bounds verify and cleanup commands too", async () => {
    const hang = new Set<string>();
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], hang });
    const logs: string[] = [];
    const redaction = await prepareCaptureRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: (line) => logs.push(line),
      token: "w1",
      timeouts: FAST,
    });
    // The page stops answering between masking and capture: verify refuses instead of waiting.
    hang.add("Runtime.evaluate@");
    hang.add("DOM.getDocument@");
    await assert.rejects(
      settlesWithin(2_000, redaction.verify()),
      (error: unknown) => error instanceof PreviewCaptureRedactionError,
    );
    hang.add("Runtime.releaseObjectGroup@");
    hang.add("Target.setAutoAttach@");
    hang.add("DOM.disable@");
    await settlesWithin(2_000, redaction.cleanup());
    assert.equal(cdp.listenerCount(), 0);
    assert.ok(logs.some((line) => line.includes("auto-attach not restored")), logs.join("\n"));

    // The hold is gone even though the restore did not answer: a later capture attaches again.
    hang.clear();
    const next = await prepareCaptureRedaction({ debuggee: cdp.debuggee, tabId: "tab_1", webContentsId: 42, log: () => {}, token: "w2", timeouts: FAST });
    await next.cleanup();
    assert.equal(rootAutoAttachOn(cdp), 2);
  });
});

describe("prepareCaptureRedaction when unmasking a frame does not answer", () => {
  // A deadline does not cancel a CDP command: a showOwner that timed out may still unhide the frame's element.
  const FAST = { commandMs: 25, documentMs: 25 } as const;
  const OOPIF: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, texts: ["ad"] };
  const setup = async (hang: Set<string>) => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, OOPIF],
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
      hang,
    });
    const redaction = await prepareCaptureRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: () => {},
      token: "u1",
      timeouts: FAST,
    });
    return { cdp, redaction };
  };
  const refused = (error: unknown) =>
    error instanceof PreviewCaptureRedactionError &&
    error.reason === "verification-mismatch" &&
    error.subreason === "subframe-navigated";

  it("refuses the capture when a frame whose unmask timed out navigates", async () => {
    // The top session's only node call is the frame owner's showOwner (no shadow roots).
    const { cdp, redaction } = await setup(new Set(["Runtime.callFunctionOn@"]));
    try {
      cdp.emit("Page.frameNavigated", { frame: { id: "oopif" } });
      await assert.rejects(() => redaction.verify(), refused);
    } finally {
      await redaction.cleanup();
    }
  });

  it("refuses the capture when a frame whose unmask timed out stops verifying", async () => {
    const hang = new Set(["Runtime.callFunctionOn@"]);
    const { redaction } = await setup(hang);
    try {
      hang.add("Runtime.evaluate@S1");
      await assert.rejects(() => redaction.verify(), refused);
    } finally {
      await redaction.cleanup();
    }
  });
});

describe("prepareCaptureRedaction when a shown frame's shadow roots cannot be checked", () => {
  const FAST = { commandMs: 25, documentMs: 25 } as const;
  const SHOWN: FakeFrame = { frameId: "oopif", parentId: "top", sessionId: "S1", ownerBackendNodeId: 71, shadowRoots: [81], texts: ["x"] };
  const setup = async (hang: Set<string>) => {
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME, SHOWN],
      childSessions: [{ sessionId: "S1", targetId: "oopif", parentFrameId: "top" }],
      hang,
    });
    const redaction = await prepareCaptureRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: () => {},
      token: "v1",
      timeouts: FAST,
    });
    assert.ok(cdp.nodeCalls.some((call) => call.method === "showOwner" && call.backendNodeId === 71));
    return redaction;
  };

  for (const [what, command] of [
    ["the document read", "DOM.getDocument@S1"],
    ["the shadow root adoption", "Runtime.callFunctionOn@S1"],
  ] as const) {
    it(`refuses the capture when ${what} of a shown frame does not answer`, async () => {
      const hang = new Set<string>();
      const redaction = await setup(hang);
      try {
        hang.add(command);
        await assert.rejects(
          () => redaction.verify(),
          (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch",
        );
      } finally {
        await redaction.cleanup();
      }
    });
  }
});
