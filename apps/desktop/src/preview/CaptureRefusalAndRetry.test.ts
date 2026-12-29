import assert from "node:assert/strict";
import { describe, it, mock, type TestContext } from "node:test";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME, type FakeFrame } from "../test-fixtures/captureTestkit.ts";
import { flush, makeSourcePng, makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import { PreviewCaptureRedactionError } from "./ManagerErrors.ts";
import { createPreviewManager } from "./Manager.ts";
import { decodePngRgba, encodePngRgba } from "./pngRedaction.ts";
import { prepareCaptureRedaction } from "./CaptureRedaction.ts";
import type { FrameVerification, RedactionRect } from "./captureRedactionPage.ts";
import { MAX_REDACTION_DRIFT_PX, mergeDriftedGeometry } from "./redactionDrift.ts";

const box = (x: number, y = 20, width = 40, height = 20): RedactionRect => ({ x, y, width, height });
const verified = (rects: RedactionRect[], over: Partial<FrameVerification> = {}): FrameVerification => ({
  ok: true, forced: 0, failures: 0, rects, childFrameRects: {}, dpr: 1, viewportWidth: 300, viewportHeight: 200, ...over,
});

const white = (width: number, height: number) => encodePngRgba(width, height, new Uint8Array(width * height * 4).fill(255));
function gray(png: Uint8Array) {
  const { rgba, width } = decodePngRgba(png);
  return (x: number, y: number) => rgba[(y * width + x) * 4] === 128;
}

type Guest = ReturnType<typeof makeCaptureGuest>;
function setup(guest: Guest, fast = false) {
  const artifacts = makeArtifactPort();
  const { port, logs, setFromId } = makeTestPort();
  setFromId(() => guest.wc);
  const manager = createPreviewManager({
    ...port, now: () => Date.UTC(2026, 10, 29, 12),
    // discipline-allow: test-fixed-sleep the port's own timers, shortened for retry tests
    setTimeout: (run, ms) => setTimeout(run, fast ? (ms >= 1_000 ? 15 : 0) : ms),
    clearTimeout: handle => clearTimeout(handle as NodeJS.Timeout),
  }, { artifacts, egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] } });
  const register = async (id: string) => {
    await manager.createTab(id);
    await manager.registerWebview(id, guest.wc.id);
  };
  return { manager, logs, register, artifacts };
}

async function openTab(cdp: Guest["cdp"], capturePage: Parameters<typeof makeCaptureGuest>[0]["capturePage"]) {
  const { manager, logs, register } = setup(makeCaptureGuest({ id: 61, cdp, capturePage }), true);
  const agent = manager.automation.portFor("goat2-local:thread-retry");
  manager.subscribeAgentTabRequests(request => {
    if (request.action !== "open") return;
    const id = runtimeTabIdFor(request.threadKey, request.tabId);
    if (id) void register(id);
  });
  const tab = await agent.openAgentTab({ requestId: agent.epoch + ".c:1", url: "https://example.com" });
  assert.ok("tabId" in tab);
  await flush();
  return { agent, tab, logs };
}

describe("a screenshot that gets no frame in time", () => {
  const PNG_1X1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
  const hang = () => new Promise<never>(() => {});
  for (const [name, succeeds] of [
    ["is taken by the second try, with new masks", true],
    ["is refused as capture_timeout after two tries, never more", false],
  ] as const) {
    it(name, async t => {
      const captureScreenshot = mock.fn<() => Promise<{ data: string }>>(hang);
      if (succeeds) captureScreenshot.mock.mockImplementationOnce(async () => ({ data: PNG_1X1 }), 1);
      const cdp = makeFakeCdp({ frames: [TOP_FRAME], captureScreenshot });
      const { agent, tab, logs } = await openTab(cdp, hang);
      t.after(() => agent.dispose());
      const shot = await agent.capturePng(tab);
      assert.equal(captureScreenshot.mock.callCount(), 2);
      if (!succeeds) return assert.equal("kind" in shot && shot.reason, "capture_timeout");
      assert.ok(!("kind" in shot), JSON.stringify(shot));
      for (const key of ["collect", "cleanup"]) assert.equal(cdp.helperCalls.filter(c => c.method === key).length, 2);
      assert.ok(logs.some(line => line.includes("retrying once")));
    });
  }
});

describe("a refused screenshot", () => {
  it("says which check refused it and nothing about the page", async () => {
    const SECRET = "hunter2-zebra";
    const cdp = makeFakeCdp({ frames: [TOP_FRAME] });
    const send = cdp.debuggee.sendCommand.bind(cdp.debuggee);
    let verified = 0;
    cdp.debuggee.sendCommand = (async (method: string, params?: object, sessionId?: string) => {
      const expression = String((params as { expression?: unknown } | undefined)?.expression);
      if (method === "Runtime.evaluate" && expression.includes("].collect("))
        return { result: { value: { fields: [{ index: 0, type: "password", autocomplete: null, name: "pw-" + SECRET, id: null, label: SECRET, value: SECRET }], texts: [], used: 10, overflow: false } } };
      if (method === "Runtime.evaluate" && expression.includes("].verify(") && (verified += 1) > 1)
        return { result: { value: { ok: false, forced: 0, failures: 1, masked: true, hides: true } } };
      return send(method, params as never, sessionId);
    }) as typeof cdp.debuggee.sendCommand;
    const { agent, tab, logs } = await openTab(cdp, async () => pngImage(Buffer.from("png")));
    const shot = await agent.capturePng(tab);
    assert.ok("kind" in shot);
    assert.equal(shot.reason, "redaction_refused");
    assert.deepEqual(shot.diagnostic, { rule: "mask_moved", category: "sensitive_field", phase: "verify", elementRole: "field", frameKind: "top" });
    assert.ok(!JSON.stringify(shot).includes(SECRET) && !logs.join("\n").includes(SECRET), "nothing of the page is told");
    assert.ok(logs.some((line) => line.includes("rule=mask_moved")), "the log says why too");
    agent.dispose();
  });
  it("always has a reason, also where none was worked out", () => {
    const error = new PreviewCaptureRedactionError({ tabId: "t", webContentsId: 1, reason: "no-control-session" });
    assert.equal(error.diagnostic.rule, "no_control_session");
  });
});

async function registered(id: string, guest: Guest) {
  const { manager, register, artifacts } = setup(guest);
  await register(id);
  await flush();
  assert.ok(manager.controlSession(guest.wc.id), "control session attached");
  const save = async () => {
    await manager.captureScreenshot(id);
    const bytes = artifacts.writeFile.mock.calls[0]?.arguments[1];
    assert.ok(bytes, "screenshot written");
    return bytes;
  };
  const shot = (maxBytes?: number) => manager.screencast.captureRedactedPng(id, maxBytes ? { maxBytes } : {});
  return { save, shot, cdp: guest.cdp };
}

const size = (png: Uint8Array) => [Buffer.from(png).readUInt32BE(16), Buffer.from(png).readUInt32BE(20)];
describe("still capture viewport", () => {
  const viewport = (
    id: string, surface: readonly [number, number], [width, height, ratio]: [number, number, number],
    frame = TOP_FRAME, layoutMetrics = {}, png: Uint8Array = makeSourcePng(...surface),
  ) => {
    const cdp = makeFakeCdp({
      frames: [frame], layoutMetrics,
      captureScreenshot: () => ({ data: makeSourcePng(width * ratio, height * ratio).toString("base64") }),
    });
    const send = cdp.debuggee.sendCommand;
    Object.assign(cdp.debuggee, {
      sendCommand: async (method: string, params?: Record<string, unknown>, session?: string) =>
        method === "Runtime.evaluate" && String(params?.expression).startsWith("[innerWidth")
          ? { result: { value: [width, height, ratio, 1] } }
          : send(method, params, session),
    });
    const capturePage = async () => ({ toPNG: () => png, getSize: () => ({ width: surface[0], height: surface[1] }) });
    return registered(id, makeCaptureGuest({ cdp, capturePage }));
  };
  it("saves an emulated 1240x780 viewport without the rest of a larger or smaller guest surface", async () => {
    for (const surface of [[1280, 800], [800, 500], [1240, 700]] as const) {
      const { save } = await viewport("tab_strip", surface, [1240, 780, 1]);
      assert.deepEqual(size(await save()), [1240, 780], surface.join("x"));
    }
  });
  it("keeps the guest surface when it already shows the viewport", async () => {
    const { save, cdp } = await viewport("tab_whole", [1920, 1201], [1280, 800, 1.5]);
    await save();
    assert.ok(!cdp.methods().includes("Page.captureScreenshot"));
  });

  const masked = (field: RedactionRect, pinch?: FrameVerification["pinch"]) => {
    const verify = [verified([field], { viewportWidth: 1280, viewportHeight: 800, ...(pinch && { pinch }) })];
    const metrics = {
      cssLayoutViewport: { clientWidth: pinch ? 1280 : 1265, clientHeight: 800 },
      ...(pinch && { cssVisualViewport: { offsetX: 200, offsetY: 100, clientWidth: 640, clientHeight: 400, scale: 2 } }),
    };
    return viewport(pinch ? "tab_pinch" : "tab_scrollbar", [1280, 800], [1280, 800, 1], { ...TOP_FRAME, verify }, metrics, white(1280, 800));
  };
  it("counts the scrollbar in the CSS size, so a mask at the right edge stays on its field", async () => {
    const { shot } = await masked({ x: 1200, y: 100, width: 40, height: 20 });
    const { width, cssWidth, cssHeight, dpr, png } = await shot();
    assert.deepEqual([width, cssWidth, cssHeight, dpr], [1280, 1280, 800, 1]);
    const isGray = gray(png);
    assert.deepEqual([1200, 1239, 1248].map(x => isGray(x, 110)), [true, true, false]);
  });
  it("places masks in what a pinch zoomed page shows, for an agent and for a person", async () => {
    const { shot, save } = await masked({ x: 300, y: 150, width: 100, height: 40 }, { x: 200, y: 100, scale: 2 });
    for (const png of [(await shot()).png, await save()]) {
      const isGray = gray(png);
      const samples = [isGray(200, 100), isGray(399, 179), isGray(190, 140), isGray(410, 140), isGray(300, 190)];
      assert.deepEqual(samples, [true, true, false, false, false]);
    }
  });
  it("reports the pixel ratio of the delivered picture after every resize", async () => {
    const sized = (width: number, height: number) => ({
      getSize: () => ({ width, height }),
      resize: ({ width: w, height: h }: { width: number; height: number }) => sized(w, h),
      // Too large for the budget until the picture is at most 1024 px wide.
      toPNG: () => Buffer.concat([makeSourcePng(width, height), Buffer.alloc(width > 1024 ? 40_000 : 100)]),
    });
    const cdp = makeFakeCdp({ frames: [TOP_FRAME], layoutMetrics: { cssLayoutViewport: { clientWidth: 1280, clientHeight: 800 } } });
    const guest = makeCaptureGuest({ cdp, capturePage: async () => sized(2560, 1600) });
    const { shot: capture } = await registered("tab_ratio", guest);
    const shot = await capture(20_000);
    assert.deepEqual(size(shot.png), [shot.width, shot.height]);
    assert.deepEqual([shot.width, shot.height, shot.cssWidth, shot.cssHeight, shot.dpr], [960, 600, 1280, 800, 0.75]);
  });
});

const mismatch = (error: unknown) => error instanceof PreviewCaptureRedactionError && error.reason === "verification-mismatch";
async function verifyCapture(t: TestContext, top: FakeFrame, child?: FakeFrame) {
  const { debuggee } = makeFakeCdp({ frames: child ? [top, child] : [top] });
  const masks = await prepareCaptureRedaction({ debuggee, tabId: "tab", webContentsId: 1, log: () => {}, token: "t" });
  t.after(() => masks.cleanup());
  await masks.verify();
  return masks;
}

it("host-side CaptureRedaction.verify refuses when post-capture rects drift from pre-capture rects", async t => {
  const at = (x: number) => verified([box(x, 20, 120, 32)], { dpr: 2, viewportWidth: 800, viewportHeight: 600 });
  const redaction = await verifyCapture(t, {
    frameId: "top", fields: [{ type: "password", name: "pw", id: "pw", value: "secret" }],
    verify: [at(10), at(10), at(150)],
  });
  await assert.rejects(() => redaction.verify(), mismatch);
});

describe("a screenshot of a page that moves", () => {
  const capture = async (t: TestContext, verify: FrameVerification[], child?: FakeFrame) => {
    const masks = await verifyCapture(t, { ...TOP_FRAME, verify }, child);
    await masks.verify();
    return gray(masks.redactPng(white(300, 200)));
  };
  const iframe = (x: number, drift?: number) => verified([], {
    childFrameRects: { child: box(x, 50, 100, 100) },
    ...(drift === undefined ? {} : { childFrameDrift: { child: drift } }),
  });
  const captureFrame = (t: TestContext, last?: FrameVerification) => {
    const first = verified([box(150, 50, 104, 104)]);
    const child = { frameId: "child", parentId: "top", ownerBackendNodeId: 7 };
    return capture(t, last ? [first, iframe(150), last] : [first, iframe(150)], {
      ...child, verify: [verified(last ? [box(10, 10)] : [])],
    });
  };
  it("covers a secret where it was before, after and in between", async t => {
    const first = verified([box(100)]);
    const isGray = await capture(t, [first, first, verified([box(130)], { sweptRects: [box(80, 20, 90)] })]);
    for (const x of [82, 101, 131, 168]) assert.equal(isGray(x, 30), true, `x=${x}`);
    assert.equal(isGray(60, 30), false);
    assert.equal(isGray(200, 30), false);
  });
  it("covers a secret inside an iframe that moved", async t => {
    const isGray = await captureFrame(t, iframe(170));
    for (const x of [161, 181, 218]) assert.equal(isGray(x, 70), true, `x=${x}`);
    assert.equal(isGray(20, 70), false);
  });
  it("covers a secret inside an iframe that went one way and came back past where it started", async t => {
    const isGray = await captureFrame(t, iframe(100, 100)); // painted at 200, last seen at 100
    for (let x = 210; x < 250; x += 1) assert.equal(isGray(x, 70), true, `x=${x}`);
  });
  it("does not take an iframe it showed for a box that disappeared", async t => {
    await captureFrame(t);
  });
  it("refuses a jump, a box that came or went, and a resized or rescaled page", async t => {
    const first = verified([box(10)]);
    for (const [name, last] of Object.entries({
      jump: verified([box(10 + MAX_REDACTION_DRIFT_PX + 1)]),
      gone: verified([]),
      added: verified([box(10), box(100)]),
      resized: verified([box(10)], { viewportWidth: 280 }),
      rescaled: verified([box(10)], { dpr: 2 }),
      unreadable: verified([box(Number.NaN)]),
    }))
      await assert.rejects(capture(t, [first, first, last]), mismatch, name);
  });
  it("refuses when an iframe jumped or was replaced", () => {
    const before = { rects: [], childFrameRects: { a: box(10) }, dpr: 1, viewportWidth: 300, viewportHeight: 200 };
    assert.equal(mergeDriftedGeometry(before, verified([], { childFrameRects: { a: box(100) } })), null);
    assert.equal(mergeDriftedGeometry(before, verified([], { childFrameRects: { b: box(10) } })), null);
    const drift = verified([], { childFrameRects: { a: box(14) }, childFrameDrift: { a: 9 } });
    assert.deepEqual(mergeDriftedGeometry(before, drift), { paintRects: [], childFramePad: { a: 9 } });
  });
});
