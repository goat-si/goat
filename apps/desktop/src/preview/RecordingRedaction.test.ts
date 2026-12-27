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

  it("B4: masks fields and texts echoing filledSecrets and split-node secrets in live recordings", () => {
    const decision = (decideLive as (
      c: Parameters<typeof decideLive>[0],
      opts?: { readonly filledSecrets?: ReadonlyArray<string> },
    ) => ReturnType<typeof decideLive>)(
      {
        fields: [
          { index: 0, type: "text", autocomplete: null, name: "notes", id: null, value: "my-filled-secret-9988" },
          { index: 1, type: "text", autocomplete: null, name: "safe", id: null, value: "hello" },
          { index: 2, type: "text", autocomplete: null, name: "masked", id: null, value: "plain", maskedByCss: true } as never,
        ],
        texts: [
          { index: 0, texts: ["Safe", "text"] },
          { index: 1, texts: ["Echo:", "my-filled-secret-9988"] },
          { index: 2, texts: ["sk-", "live0123456789abcdefXYZ"] },
        ],
      },
      { filledSecrets: ["my-filled-secret-9988"] },
    );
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
    assert.match(String(scripts[0]!.params["source"]), /^\(function captureRedactionPage[\s\S]*, true, undefined, undefined, function captureRedactionGenerated[\s\S]*\)$/u);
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

  it("B4: masks filledSecrets across initial setup, navigation admit, and live clear rounds", async () => {
    const liveSecrets = ["live-secret-alpha-1234"];
    const cdp = makeFakeCdp({
      frames: [
        {
          ...TOP_FRAME,
          fields: [
            { name: "notes", value: "live-secret-alpha-1234" },
            { name: "ok", value: "ordinary" },
          ],
          texts: ["Echo: live-secret-alpha-1234", "safe text"],
          liveCandidates: [
            {
              fields: [
                { index: 0, type: "text", autocomplete: null, name: "dyn", id: null, value: "late-secret-beta-5678" },
                { index: 1, type: "text", autocomplete: null, name: "safe2", id: null, value: "harmless" },
              ],
              texts: [
                { index: 0, texts: ["Echo:", "late-secret-beta-5678"] },
                { index: 1, texts: ["plain"] },
              ],
            },
            { fields: [], texts: [] },
          ],
        },
      ],
    });
    const clock = makeClock();
    const secretListeners = new Set<() => void>();
    const privateTransitions: boolean[] = [];
    const held = await prepareRecordingRedaction({
      debuggee: cdp.debuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: () => {},
      timers: clock,
      onPrivate: (isPrivate) => privateTransitions.push(isPrivate),
      token: "t0",
      getFilledSecrets: () => liveSecrets,
      subscribeFilledSecrets: (listener) => {
        secretListeners.add(listener);
        return () => secretListeners.delete(listener);
      },
    } as Parameters<typeof prepareRecordingRedaction>[0]);
    const initialApply = cdp.helperCalls.find((call) => call.method === "apply");
    assert.deepEqual(initialApply?.args[0], { show: [1], mask: [0], maskAllText: false });

    // A secret filled mid-recording must synchronously mark private BEFORE any tick advances,
    // immediately trigger apply(decision, true) remask of already-shown fields, and stay masked.
    liveSecrets.push("ordinary");
    liveSecrets.push("late-secret-beta-5678");
    for (const listener of secretListeners) listener();
    assert.equal(held.isPrivate(), true, "recording must go private synchronously when a filled secret is added");
    await flush(50);
    assert.equal(held.isPrivate(), false, "recording leaves private once remask completes");
    assert.deepEqual(privateTransitions.slice(0, 2), [true, false]);
    held.startHold();
    await run(clock, 500);
    const remaskApply = cdp.helperCalls.find((call) => call.method === "apply" && call.args[1] === true);
    assert.ok(remaskApply, "mid-recording filledSecrets growth must trigger apply(decision, true) remask");
    assert.deepEqual(
      remaskApply?.args[0],
      { show: [], mask: [0], maskAllText: false },
      "previously-shown field 'ordinary' must be removed from show on remask",
    );
    const clearCall = cdp.helperCalls.find((call) => call.method === "clear");
    assert.deepEqual(clearCall?.args[0], { show: [1], unmask: [1] });
    await held.cleanup();
    assert.equal(secretListeners.size, 0, "cleanup must unsubscribe filled-secret listener");
  });

  it("B4 R1-P1-3: decideLive never clears split-secret spans piece-by-piece when groupTexts form a secret", () => {
    const decision = decideLive(
      {
        fields: [],
        texts: [
          {
            index: 0,
            texts: ["sk-"],
            groupTexts: [
              { text: "sk-", own: true },
              { text: "live0123456789abcdefXYZ" },
            ],
          },
          {
            index: 1,
            texts: ["live0123456789abcdefXYZ"],
            groupTexts: [
              { text: "sk-" },
              { text: "live0123456789abcdefXYZ", own: true },
            ],
          },
          {
            index: 2,
            texts: ["eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U"],
            groupTexts: [
              { text: "Bearer" },
              {
                text: "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U",
                leadingSep: " ",
                own: true,
              },
            ],
          },
          {
            index: 3,
            texts: ["my"],
            groupTexts: [
              { text: "my", own: true },
              { text: "secret", leadingSep: " " },
              { text: "pass", leadingSep: " " },
            ],
          },
          {
            index: 4,
            texts: ["Hello"],
            groupTexts: [
              { text: "Hello", own: true },
              { text: "sk-live0123456789abcdefXYZ", leadingSep: " " },
            ],
          },
        ],
      },
      { filledSecrets: ["my secret pass"] },
    );
    assert.deepEqual(decision.unmask, [4], "split-secret spans stay masked while unrelated sibling may clear");
  });

  it("B4: bounds hung CDP send commands with a timeout so tick() cannot deadlock", async () => {
    const cdp = makeFakeCdp({ frames: [TOP_FRAME, crossProcess], childSessions: [child] });
    let hangOopif = false;
    const wrappedDebuggee = {
      on: cdp.debuggee.on.bind(cdp.debuggee),
      off: cdp.debuggee.off.bind(cdp.debuggee),
      sendCommand: (method: string, params?: object, sessionId?: string) => {
        if (hangOopif && method === "Runtime.evaluate" && sessionId === "s1") return new Promise(() => {});
        return cdp.debuggee.sendCommand(method, params as Record<string, unknown> | undefined, sessionId);
      },
    };
    const clock = makeClock();
    const logs: string[] = [];
    const held = await prepareRecordingRedaction({
      debuggee: wrappedDebuggee,
      tabId: "tab_1",
      webContentsId: 42,
      log: (line) => logs.push(line),
      timers: clock,
      onPrivate: () => {},
      token: "t0",
    });
    held.startHold();
    hangOopif = true;
    // Advance past one tick + command timeout (2s); tick must recover rather than hanging forever.
    clock.advance(RECORDING_VERIFY_INTERVAL_MS);
    await flush(50);
    clock.advance(RECORDING_FRAME_SETUP_TIMEOUT_MS + 100);
    await flush(200);
    assert.ok(
      logs.some((line) => line.includes("timed out")),
      `expected hung OOPIF command to time out, logs=${JSON.stringify(logs)}`,
    );
    // Cleanup also stays bounded when s1 hangs: advance the manual clock so cleanup's send timeout fires.
    const cleanupPromise = held.cleanup();
    for (let i = 0; i < 4; i += 1) {
      await flush(50);
      clock.advance(RECORDING_FRAME_SETUP_TIMEOUT_MS + 100);
    }
    await cleanupPromise;
  });
});
