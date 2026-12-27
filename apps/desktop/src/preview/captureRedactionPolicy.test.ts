// The person's browserCaptureRedaction setting in screenshots and recordings, and what it never lifts: the fake CDP of
// test-fixtures/captureTestkit.ts answers for the page.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createSecretFence } from "./automation/AutomationSecretFence.ts";
import { installAgentBrowserPolicy, type CaptureRedactionMode } from "./automation/browserPolicy.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { captureExemption, onScreeningChanged, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { prepareRecordingRedaction, RECORDING_VERIFY_INTERVAL_MS } from "./RecordingRedaction.ts";
import { makeFakeCdp, type FakeFrame } from "../test-fixtures/captureTestkit.ts";
import { flush, makeClock } from "../test-fixtures/previewTestkit.ts";

const LOCAL = "http://localhost:3000";
const PAY = "https://pay.example.com";
const TAB = "tab_1";
const VALUE = "filled-value-1";
const secretPage = (origin: string): FakeFrame => ({
  frameId: "top",
  origin,
  fields: [{ type: "password", value: "hunter2" }],
  texts: ["Authorization: Bearer abcdefghijkl0123"],
});
const SHOWN = { show: [0], mask: [], maskAllText: false, plain: [] };
const HIDDEN = { show: [], mask: [0], maskAllText: false };

const setting = (initial: CaptureRedactionMode) => {
  const fence = createSecretFence();
  const state = { mode: initial };
  return { fence, state, exemption: captureExemption(() => fence.captureTaint(TAB, "thread"), () => state.mode) };
};
const capture = (cdp: ReturnType<typeof makeFakeCdp>, exemption: CaptureExemption, filledSecrets?: ReadonlyArray<string>) =>
  prepareCaptureRedaction({
    debuggee: cdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, token: "t0", exemption,
    ...(filledSecrets ? { filledSecrets } : {}),
  });
const applied = (cdp: ReturnType<typeof makeFakeCdp>, frameId = "top") =>
  cdp.helperCalls.filter((call) => call.method === "apply" && call.frameId === frameId).map((call) => call.args[0]);
const decisionFor = async (mode: CaptureRedactionMode, origin: string) => {
  const cdp = makeFakeCdp({ frames: [secretPage(origin)] });
  const redaction = await capture(cdp, setting(mode).exemption);
  await redaction.verify();
  await redaction.cleanup();
  return applied(cdp).at(-1);
};

/** The page has more text than a capture reads: what is past the limit is not in its answer. */
const overflowing = (cdp: ReturnType<typeof makeFakeCdp>): ReturnType<typeof makeFakeCdp> => {
  const answer = cdp.debuggee.sendCommand;
  const sendCommand = async (method: string, params?: Record<string, unknown>, sessionId?: string): Promise<unknown> => {
    const reply = await answer(method, params, sessionId);
    if (method !== "Runtime.evaluate" || !String(params?.["expression"]).includes("].collect(")) return reply;
    const { result } = reply as { result: { value: object } };
    return { result: { value: { ...result.value, overflow: true } } };
  };
  return { ...cdp, debuggee: { ...cdp.debuggee, sendCommand } } as unknown as ReturnType<typeof makeFakeCdp>;
};

describe("screenshots", () => {
  it("all screens local pages too, skip-localhost shows only those", async () => {
    assert.deepEqual(await decisionFor("all", LOCAL), HIDDEN);
    for (const origin of [LOCAL, "http://127.0.0.1:5173", "http://[::1]:8080", "http://app.localhost"]) {
      assert.deepEqual(await decisionFor("skip-localhost", origin), SHOWN, origin);
    }
    for (const origin of ["https://localhost.evil.com", "https://127.0.0.1.evil.com", "https://example.com", "null"]) {
      assert.deepEqual(await decisionFor("skip-localhost", origin), HIDDEN, origin);
    }
  });

  it("keeps a site embedded in a local page screened", async () => {
    const cdp = makeFakeCdp({ frames: [
      secretPage(LOCAL),
      { ...secretPage(PAY), frameId: "pay", parentId: "top", ownerBackendNodeId: 70 },
    ] });
    const redaction = await capture(cdp, setting("skip-localhost").exemption);
    assert.deepEqual(applied(cdp), [SHOWN]);
    assert.deepEqual(applied(cdp, "pay"), [HIDDEN]);
    await redaction.cleanup();
  });

  it("off reads nothing on any site, and a capture is void once the page must be screened again", async () => {
    const cdp = makeFakeCdp({ frames: [secretPage("https://example.com")] });
    const { exemption, state } = setting("off");
    const redaction = await capture(cdp, exemption);
    await redaction.verify();
    assert.deepEqual(cdp.helperCalls, []);
    assert.equal(redaction.hasRects(), false);
    state.mode = "all";
    await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
  });

  it("voids a capture of a local page when the setting becomes all meanwhile", async () => {
    const { exemption, state } = setting("skip-localhost");
    const redaction = await capture(makeFakeCdp({ frames: [secretPage(LOCAL)] }), exemption);
    await redaction.verify();
    state.mode = "all";
    await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
    await redaction.cleanup();
  });

  it("shows a local page whatever its text changes to while it is captured", async () => {
    const changed = { texts: [{ index: 0, text: "Bearer abcdefghijkl0123" }], fields: [] };
    const frame: FakeFrame = { ...secretPage(LOCAL), verify: [{ ok: true, forced: 0, failures: 0, hides: false, changed }] };
    const redaction = await capture(makeFakeCdp({ frames: [frame] }), setting("skip-localhost").exemption);
    await redaction.verify();
    await redaction.cleanup();
    await assert.rejects(capture(makeFakeCdp({ frames: [frame] }), setting("all").exemption), PreviewCaptureRedactionError);
  });

  it("a secret GOAT filled keeps its tab, its thread and its origin screened in every mode", async () => {
    for (const mode of ["skip-localhost", "off"] as const) {
      for (const [tab, thread, origin] of [[TAB, "other", PAY], ["other", "thread", PAY], ["other", "other", LOCAL]] as const) {
        const { fence, exemption } = setting(mode);
        fence.beginFill(tab, thread, origin, [VALUE]);
        const cdp = makeFakeCdp({ frames: [secretPage(LOCAL)] });
        const redaction = await capture(cdp, exemption);
        assert.deepEqual(applied(cdp), [HIDDEN], [mode, tab, thread, origin].join(" "));
        await redaction.cleanup();
      }
      const cdp = makeFakeCdp({ frames: [secretPage(LOCAL)] });
      const redaction = await capture(cdp, setting(mode).exemption, ["filled-secret-1"]);
      assert.deepEqual(applied(cdp), [HIDDEN], "the secrets of the thread that asks");
      await redaction.cleanup();
    }
  });

  it("a value is hidden on any other page from the moment before it is typed", async () => {
    for (const mode of ["skip-localhost", "off"] as const) {
      const { fence, exemption } = setting(mode);
      fence.beginFill("other", "other", PAY, [VALUE]);
      const read = async (texts: ReadonlyArray<string>) => {
        const cdp = makeFakeCdp({ frames: [{ ...secretPage(LOCAL), texts }] });
        await (await capture(cdp, exemption)).cleanup();
        return applied(cdp)[0];
      };
      assert.deepEqual(await read(["plain"]), SHOWN);
      assert.deepEqual(await read(["filled-", "value-1"]), { ...HIDDEN, mask: [0, 1] });
      const changed = { texts: [{ index: 0, text: "filled-value-1" }], fields: [] };
      const later = makeFakeCdp({ frames: [{ ...secretPage(LOCAL), texts: [], verify: [{ ok: true, forced: 0, failures: 0, hides: false, changed }] }] });
      await assert.rejects(capture(later, exemption, undefined), PreviewCaptureRedactionError);
    }
  });

  it("a page with more text than is read is screened once GOAT filled a value anywhere", async () => {
    for (const mode of ["skip-localhost", "off"] as const) {
      const { fence, exemption } = setting(mode);
      fence.beginFill("other", "other", PAY, [VALUE]);
      const cdp = overflowing(makeFakeCdp({ frames: [secretPage(LOCAL)] }));
      const redaction = await capture(cdp, exemption);
      assert.deepEqual(applied(cdp), [{ ...HIDDEN, maskAllText: true }], mode);
      assert.equal(redaction.sensitive(), true);
      await redaction.cleanup();
    }
  });

  it("a page with more text than is read is shown while nothing was filled, and void once a value is", async () => {
    const { fence, exemption } = setting("skip-localhost");
    const cdp = overflowing(makeFakeCdp({ frames: [secretPage(LOCAL)] }));
    const redaction = await capture(cdp, exemption);
    assert.deepEqual(applied(cdp), [SHOWN]);
    await redaction.verify();
    fence.beginFill("other", "other", PAY, [VALUE]);
    await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
    await redaction.cleanup();
  });

  it("a fill that starts during a capture voids it", async () => {
    for (const mode of ["skip-localhost", "off"] as const) {
      const { fence, exemption } = setting(mode);
      const redaction = await capture(makeFakeCdp({ frames: [secretPage(LOCAL)] }), exemption);
      await redaction.verify();
      fence.beginFill(TAB, "thread", LOCAL, [VALUE]);
      await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
      await redaction.cleanup();
    }
  });

  it("an evaluate, which fills nothing, does not bring screening back", () => {
    const { fence, exemption } = setting("off");
    fence.recordEvaluate({ threadKey: "thread", origin: LOCAL, runtimeTabId: TAB, docs: [] });
    assert.equal(fence.hasTabFence(TAB), true);
    assert.equal(exemption.everything(), true);
  });

  it("off with a fill elsewhere shows other sites but not a document without an origin", () => {
    const { fence, exemption } = setting("off");
    fence.beginFill("other", "other", PAY, [VALUE]);
    assert.equal(exemption.everything(), false);
    assert.equal(exemption.frame("https://example.com"), true);
    assert.equal(exemption.frame(PAY), false);
    assert.equal(exemption.frame("null"), false);
    assert.equal(exemption.frame(undefined), false);
  });
});

describe("filled values", () => {
  it("stay hidden after the thread's own list forgot them, and past the bound everything is screened", () => {
    const { fence, exemption } = setting("off");
    const fill = (value: string) => {
      fence.beginFill("other", "other", PAY, [value]);
      fence.recordFill({ runtimeTabId: "other", threadKey: "other", origin: PAY, failClosed: false, loaderIds: ["l"], historyEntryIds: [1], secrets: [value] });
    };
    for (let index = 0; index < 300; index += 1) fill("value-number-" + String(index));
    assert.equal(exemption.holdsFilled(["value-number-0"]), true);
    assert.equal(exemption.frame("https://example.com"), true);
    for (let index = 300; index <= 4_096; index += 1) fill("value-number-" + String(index));
    assert.equal(exemption.frame("https://example.com"), false);
  });

  it("past the bound no capture is taken and a running recording stays private", async () => {
    const { fence, state, exemption } = setting("off");
    const cdp = makeFakeCdp({ frames: [secretPage("https://example.com")] });
    const recording = await prepareRecordingRedaction({
      debuggee: cdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, timers: makeClock(), token: "t0", exemption,
      onPrivate: () => undefined,
      subscribeFilledSecrets: (listener) => fence.onSecretsChanged(listener),
    });
    const running = await capture(makeFakeCdp({ frames: [secretPage("https://example.com")] }), exemption);
    fence.beginFill("other", "other", PAY, Array.from({ length: 4_097 }, (_, index) => "value-number-" + String(index)));
    await flush(400);
    assert.equal(recording.isPrivate(), true);
    await recording.cleanup();
    await assert.rejects(running.verify(), PreviewCaptureRedactionError);
    for (const mode of ["all", "skip-localhost", "off"] as const) {
      state.mode = mode;
      for (const secrets of [undefined, ["another-value"]]) {
        await assert.rejects(capture(makeFakeCdp({ frames: [secretPage(LOCAL)] }), exemption, secrets), PreviewCaptureRedactionError, mode);
      }
    }
  });

  it("of every thread are looked for in a capture that brings its own thread's values", async () => {
    for (const mode of ["all", "skip-localhost", "off"] as const) {
      const { fence, exemption } = setting(mode);
      fence.beginFill("other", "other", PAY, [VALUE]);
      const cdp = makeFakeCdp({ frames: [{ frameId: "top", origin: LOCAL, texts: ["own-value-22", VALUE, "plain"] }] });
      await (await capture(cdp, exemption, ["own-value-22"])).cleanup();
      assert.deepEqual(applied(cdp), [{ show: [], mask: [0, 1], maskAllText: false }], mode);
    }
  });
});

describe("recordings", () => {
  it("screen a page with more text than is read from the moment GOAT filled a value", async () => {
    for (const mode of ["skip-localhost", "off"] as const) {
      const cdp = overflowing(makeFakeCdp({ frames: [secretPage(LOCAL)] }));
      const { fence, exemption } = setting(mode);
      const recording = await prepareRecordingRedaction({
        debuggee: cdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, timers: makeClock(), token: "t0", exemption,
        onPrivate: () => undefined,
        getFilledSecrets: () => fence.allFilledSecrets(),
        subscribeFilledSecrets: (listener) => fence.onSecretsChanged(listener),
      });
      assert.deepEqual(applied(cdp).at(-1), SHOWN, mode);
      fence.beginFill("other", "other", PAY, [VALUE]);
      await flush(200);
      assert.deepEqual(applied(cdp).at(-1), { ...HIDDEN, maskAllText: true }, mode);
      await recording.cleanup();
    }
  });

  it("go private in the same turn a stricter setting arrives", async () => {
    const cdp = makeFakeCdp({ frames: [secretPage("https://example.com")] });
    const fence = createSecretFence();
    let generation = 2_000_000;
    const install = (captureRedaction: CaptureRedactionMode) =>
      installAgentBrowserPolicy({ generation: ++generation, agentAccess: true, blockedBrowserHosts: [], captureRedaction });
    install("off");
    const flags: boolean[] = [];
    const recording = await prepareRecordingRedaction({
      debuggee: cdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, timers: makeClock(), token: "t0",
      exemption: captureExemption(() => fence.captureTaint(TAB, "thread")),
      onPrivate: (isPrivate) => flags.push(isPrivate),
      subscribeFilledSecrets: onScreeningChanged(fence.onSecretsChanged),
    });
    assert.deepEqual(applied(cdp).at(-1), SHOWN);
    install("all");
    assert.deepEqual(flags, [true]);
    await flush(200);
    assert.deepEqual(applied(cdp).at(-1), HIDDEN);
    assert.equal(recording.isPrivate(), false);
    await recording.cleanup();
    install("all");
    assert.deepEqual(flags, [true, false], "nothing listens after the recording");
  });

  it("follow the setting and a fill while they run", async () => {
    const cdp = makeFakeCdp({ frames: [secretPage(LOCAL)] });
    const clock = makeClock();
    const { fence, state, exemption } = setting("skip-localhost");
    const flags: boolean[] = [];
    const recording = await prepareRecordingRedaction({
      debuggee: cdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, timers: clock, token: "t0", exemption,
      onPrivate: (isPrivate) => flags.push(isPrivate),
      subscribeFilledSecrets: (listener) => fence.onSecretsChanged(listener),
    });
    recording.startHold();
    const tick = async () => { clock.advance(RECORDING_VERIFY_INTERVAL_MS); await flush(200); };
    assert.deepEqual(applied(cdp).at(-1), SHOWN);
    state.mode = "all";
    await tick();
    assert.deepEqual(applied(cdp).at(-1), HIDDEN);
    state.mode = "off";
    await tick();
    assert.deepEqual(applied(cdp).at(-1), SHOWN);
    const before = flags.length;
    fence.beginFill(TAB, "thread", LOCAL, [VALUE]);
    assert.deepEqual(flags.slice(before), [true], "private before anything is typed");
    await flush(200);
    assert.deepEqual(applied(cdp).at(-1), HIDDEN);
    assert.equal(recording.isPrivate(), false, "and shown again once masked");
    await recording.cleanup();
  });
});
