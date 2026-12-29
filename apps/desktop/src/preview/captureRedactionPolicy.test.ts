// Security policy guards for capture redaction modes (all/skip-localhost/off), sticky secret-fill taint, and cap fail-closed.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createSecretFence } from "./automation/AutomationSecretFence.ts";
import { installAgentBrowserPolicy, type CaptureRedactionMode } from "./automation/browserPolicy.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import { captureExemption, onScreeningChanged, type CaptureExemption } from "./captureRedactionPolicy.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { prepareRecordingRedaction } from "./RecordingRedaction.ts";
import { makeFakeCdp, type FakeFrame } from "../test-fixtures/captureTestkit.ts";
import { flush, makeClock } from "../test-fixtures/previewTestkit.ts";

const LOCAL = "http://localhost:3000";
const PAY = "https://pay.example.com";
const TAB = "tab_1";
const VALUE = "filled-value-1";
const secretPage = (origin: string): FakeFrame => ({
  frameId: "top", origin, fields: [{ type: "password", value: "hunter2" }], texts: ["Authorization: Bearer abcdefghijkl0123"],
});
const SHOWN = { show: [0], mask: [], maskAllText: false, plain: [] };
const HIDDEN = { show: [], mask: [0], maskAllText: false };

const setting = (initial: CaptureRedactionMode) => {
  const fence = createSecretFence();
  const state = { mode: initial };
  return { fence, state, exemption: captureExemption(() => fence.captureTaint(TAB, "thread"), () => state.mode) };
};
const capture = (cdp: ReturnType<typeof makeFakeCdp>, exemption: CaptureExemption, filledSecrets?: ReadonlyArray<string>) =>
  prepareCaptureRedaction({ debuggee: cdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, token: "t0", exemption, ...(filledSecrets ? { filledSecrets } : {}) });
const applied = (cdp: ReturnType<typeof makeFakeCdp>, frameId = "top") =>
  cdp.helperCalls.filter((call) => call.method === "apply" && call.frameId === frameId).map((call) => call.args[0]);

describe("captureRedactionPolicy security", () => {
  it("screens non-loopback origins and foreign frames embedded in localhost under skip-localhost, and voids when tightened mid-capture", async () => {
    for (const [origin, expected] of [[LOCAL, SHOWN], ["http://[::1]:8080", SHOWN], ["https://localhost.evil.com", HIDDEN], ["https://127.0.0.1.evil.com", HIDDEN], ["null", HIDDEN]] as const) {
      const cdp = makeFakeCdp({ frames: [secretPage(origin)] });
      const redaction = await capture(cdp, setting("skip-localhost").exemption);
      await redaction.verify();
      await redaction.cleanup();
      assert.deepEqual(applied(cdp).at(-1), expected, origin);
    }

    const embedCdp = makeFakeCdp({ frames: [secretPage(LOCAL), { ...secretPage(PAY), frameId: "pay", parentId: "top", ownerBackendNodeId: 70 }] });
    const embedRedaction = await capture(embedCdp, setting("skip-localhost").exemption);
    assert.deepEqual(applied(embedCdp), [SHOWN]);
    assert.deepEqual(applied(embedCdp, "pay"), [HIDDEN]);
    await embedRedaction.cleanup();

    const { exemption, state } = setting("off");
    const redaction = await capture(makeFakeCdp({ frames: [secretPage("https://example.com")] }), exemption);
    await redaction.verify();
    state.mode = "all";
    await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
  });

  it("keeps secret-filled tabs/threads/origins screened in every mode and voids a capture when a fill starts mid-capture", async () => {
    for (const mode of ["skip-localhost", "off"] as const) {
      for (const [tab, thread, origin] of [[TAB, "other", PAY], ["other", "thread", PAY], ["other", "other", LOCAL]] as const) {
        const { fence, exemption } = setting(mode);
        fence.beginFill(tab, thread, origin, [VALUE]);
        const cdp = makeFakeCdp({ frames: [secretPage(LOCAL)] });
        const redaction = await capture(cdp, exemption);
        assert.deepEqual(applied(cdp), [HIDDEN], [mode, tab, thread, origin].join(" "));
        await redaction.cleanup();
      }
      const { fence, exemption } = setting(mode);
      const redaction = await capture(makeFakeCdp({ frames: [secretPage(LOCAL)] }), exemption);
      await redaction.verify();
      fence.beginFill(TAB, "thread", LOCAL, [VALUE]);
      await assert.rejects(redaction.verify(), PreviewCaptureRedactionError);
      await redaction.cleanup();
    }
    const { fence, exemption } = setting("off");
    fence.beginFill("other", "other", PAY, [VALUE]);
    assert.equal(exemption.frame("https://example.com"), true);
    assert.equal(exemption.frame(PAY), false);
    assert.equal(exemption.frame("null"), false);
  });

  it("fails closed past filled-secret bound for captures and forces recordings private immediately on stricter policy", async () => {
    const { fence, exemption } = setting("off");
    const running = await capture(makeFakeCdp({ frames: [secretPage("https://example.com")] }), exemption);
    const recCdp = makeFakeCdp({ frames: [secretPage("https://example.com")] });
    const rec = await prepareRecordingRedaction({
      debuggee: recCdp.debuggee, tabId: TAB, webContentsId: 42, log: () => undefined, timers: makeClock(), token: "t0", exemption,
      onPrivate: () => undefined, subscribeFilledSecrets: (l) => fence.onSecretsChanged(l),
    });
    fence.beginFill("other", "other", PAY, Array.from({ length: 4_097 }, (_, i) => "value-number-" + String(i)));
    await flush(400);
    assert.equal(rec.isPrivate(), true);
    await rec.cleanup();
    await assert.rejects(running.verify(), PreviewCaptureRedactionError);
    await assert.rejects(capture(makeFakeCdp({ frames: [secretPage(LOCAL)] }), exemption), PreviewCaptureRedactionError);

    const pFence = createSecretFence();
    let gen = 2_000_000;
    const install = (captureRedaction: CaptureRedactionMode) =>
      installAgentBrowserPolicy({ generation: ++gen, agentAccess: true, blockedBrowserHosts: [], captureRedaction });
    install("off");
    const flags: boolean[] = [];
    const rec2 = await prepareRecordingRedaction({
      debuggee: makeFakeCdp({ frames: [secretPage("https://example.com")] }).debuggee,
      tabId: TAB, webContentsId: 42, log: () => undefined, timers: makeClock(), token: "t0",
      exemption: captureExemption(() => pFence.captureTaint(TAB, "thread")),
      onPrivate: (p) => flags.push(p),
      subscribeFilledSecrets: onScreeningChanged(pFence.onSecretsChanged),
    });
    install("all");
    assert.deepEqual(flags, [true]);
    await flush(200);
    assert.equal(rec2.isPrivate(), false);
    await rec2.cleanup();
  });
});
