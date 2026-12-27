// The owner's live view goes through LiveFrameCapture, not the agent screenshot's CaptureRedaction (owner report
// 2026-12-16: naver.com showed "Hidden while the page shows private content"). The same tab's agent screenshot still
// refuses when its masks cannot be verified or no control session can attach.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { CapturePageTimeoutError, PreviewOperationError } from "./ManagerErrors.ts";
import { createLiveFrameCapture, encodeLiveJpeg } from "./LiveFrameCapture.ts";
import { createPreviewManager } from "./Manager.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import type { PreviewPort } from "./previewPort.ts";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { flush } from "../test-fixtures/previewTestkit.ts";

const PUBLIC_DNS_EGRESS = { lookup: async () => [{ address: "93.184.216.34", family: 4 as const }] };

const jpegHeader = (width: number, height: number): Buffer => {
  const buf = Buffer.alloc(20);
  buf[0] = 0xff;
  buf[1] = 0xd8;
  buf[2] = 0xff;
  buf[3] = 0xc0;
  buf.writeUInt16BE(11, 4);
  buf[6] = 8;
  buf.writeUInt16BE(height, 7);
  buf.writeUInt16BE(width, 9);
  buf[18] = 0xff;
  buf[19] = 0xd9;
  return buf;
};

/** A NativeImage stand-in whose JPEG is a valid SOF header of its size (encodeLiveJpeg reads the size back). */
const nativeImage = (width: number, height: number, jpegBytes?: (w: number, h: number, q: number) => Buffer) => {
  const toJPEG = mock.fn((quality: number) => (jpegBytes ?? ((w, h) => jpegHeader(w, h)))(width, height, quality));
  const image: {
    isEmpty(): boolean;
    toPNG(): Uint8Array;
    toJPEG: typeof toJPEG;
    getSize(): { width: number; height: number };
    resize(options: { width?: number; height?: number }): ReturnType<typeof nativeImage>;
  } = {
    isEmpty: () => false,
    toPNG: () => Buffer.from("png"),
    toJPEG,
    getSize: () => ({ width, height }),
    resize: ({ width: w, height: h }) => nativeImage(w ?? width, h ?? height, jpegBytes),
  };
  return image;
};

/** A sign-in portal tab of an agent thread; its CaptureRedaction masks never verify. */
const signInPortal = async () => {
  const byId = new Map<number, Electron.WebContents>();
  const port: PreviewPort = {
    fromId: (id) => byId.get(id) ?? null,
    platform: "darwin",
    now: () => Date.UTC(2026, 11, 16, 12),
    setTimeout: (callback, delayMs) => setTimeout(callback, delayMs), // discipline-allow: test-fixed-sleep PreviewPort timer adapter
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: () => undefined,
    imageFromBuffer: () => nativeImage(1440, 900),
  };
  const manager = createPreviewManager(port, { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
  const cdp = makeFakeCdp({
    frames: [
      {
        ...TOP_FRAME,
        fields: [{ type: "email", value: "owner@example.com" }, { type: "password", autocomplete: "current-password", value: "hunter2" }],
        verify: [{ ok: false, forced: 1, failures: 1 }],
      },
    ],
    captureScreenshot: () => ({ data: jpegHeader(1440, 900).toString("base64") }),
    layoutMetrics: { cssLayoutViewport: { clientWidth: 1440, clientHeight: 900 } },
  });
  const guest = makeCaptureGuest({ id: 61, cdp, capturePage: async () => nativeImage(1440, 900) });
  Object.assign(guest.wc, { getURL: () => "https://nid.naver.com/nidlogin.login" });
  byId.set(61, guest.wc as unknown as Electron.WebContents);
  const autoPort = manager.automation.portFor("goat2-local:thread-live-portal");
  manager.subscribeAgentTabRequests((req) => {
    if (req.action !== "open") return;
    const runtimeTabId = runtimeTabIdFor(req.threadKey, req.tabId);
    if (!runtimeTabId) return;
    void (async () => {
      await manager.createTab(runtimeTabId);
      await manager.registerWebview(runtimeTabId, 61);
    })();
  });
  const ref = await autoPort.openAgentTab({ requestId: `${autoPort.epoch}.c:1`, url: "https://nid.naver.com/nidlogin.login" });
  assert.ok("tabId" in ref, `expected a tab ref, got ${JSON.stringify(ref)}`);
  await flush();
  return { manager, autoPort, ref, guest, cdp };
};

describe("LiveFrameCapture: the paired person's live frame", () => {
  it("draws a sign-in page whose masks cannot be verified, while the agent screenshot still refuses", async () => {
    const { autoPort, ref, guest, cdp } = await signInPortal();
    assert.ok(autoPort.captureLiveFrame);
    const redactionCalls = cdp.helperCalls.length;
    const capturesBefore = guest.wc.capturePage.mock.callCount();
    const frame = await autoPort.captureLiveFrame(ref, { maxWidth: 720, quality: 70 });
    assert.ok(!("kind" in frame), `live frame must be drawn, got ${JSON.stringify(frame)}`);
    assert.equal(frame.mimeType, "image/jpeg");
    assert.deepEqual([frame.png[0], frame.png[1]], [0xff, 0xd8]);
    assert.deepEqual([frame.width, frame.height], [720, 450]);
    assert.equal(cdp.helperCalls.length, redactionCalls, "the live frame runs no CaptureRedaction script");
    assert.equal(guest.wc.capturePage.mock.callCount(), capturesBefore + 1);
    // The agent's screenshot of the same page keeps failing closed.
    const shot = await autoPort.capturePng(ref);
    assert.equal("kind" in shot && shot.kind === "refused" ? shot.reason : "captured", "redaction_refused");
    autoPort.dispose();
  });

  it("keeps drawing while DevTools holds the tab, while the agent screenshot refuses devtools_open", async () => {
    const { manager, autoPort, ref, guest } = await signInPortal();
    // The person opens DevTools on the tab: the control session steps aside (ControlSession.openDevTools).
    let devtoolsOpen = false;
    Object.assign(guest.wc, { isDevToolsOpened: () => devtoolsOpen, openDevTools: () => void (devtoolsOpen = true) });
    await manager.openDevTools(ref.tabId);
    assert.equal(devtoolsOpen, true);
    assert.equal(manager.controlSession(61), undefined, "DevTools open: no control session attached");
    const frame = await autoPort.captureLiveFrame!(ref, { maxWidth: 960, quality: 70 });
    assert.ok(!("kind" in frame), `live frame must be drawn, got ${JSON.stringify(frame)}`);
    assert.deepEqual([frame.width, frame.height], [960, 600]);
    // No control session reads the CSS viewport: the frame names none rather than guessing from device pixels.
    assert.equal(frame.cssWidth, undefined);
    assert.equal(guest.wc.capturePage.mock.callCount(), 1);
    const shot = await autoPort.capturePng(ref);
    assert.equal("kind" in shot && shot.kind === "refused" ? shot.reason : "captured", "devtools_open");
    autoPort.dispose();
  });

  it("lowers quality, then scale, until the frame fits the byte budget", async () => {
    // A busy page: 200 KiB at quality >= 55, else 1 byte per pixel of width.
    const busy = nativeImage(1440, 900, (w, h, q) => Buffer.concat([jpegHeader(w, h), Buffer.alloc(q >= 55 ? 200 * 1024 : w * 300)]));
    const frame = encodeLiveJpeg(busy, { width: 1440, height: 900 }, { maxWidth: 960, quality: 80, maxBytes: 128 * 1024 });
    assert.ok(frame !== null);
    assert.ok(frame.jpeg.byteLength <= 128 * 1024, `${frame.jpeg.byteLength}`);
    assert.ok(frame.width < 960 && frame.width >= 16, `${frame.width}`);
    assert.equal(encodeLiveJpeg(busy, { width: 1440, height: 900 }, { maxWidth: 960, quality: 80, maxBytes: 1024 }), null);
  });

  it("scales a frame by the viewer's DPR up to the captured pixels and maxWidth, and keeps the CSS viewport", async () => {
    // A 2x guest: 800 CSS px captured as 1600 device px.
    const retina = nativeImage(1600, 1000);
    const css = { width: 800, height: 500 };
    const sizeOf = (options: { maxWidth: number; dpr?: number }) => {
      const frame = encodeLiveJpeg(retina, css, { quality: 70, maxBytes: 256 * 1024, ...options });
      assert.ok(frame !== null);
      return [frame.width, frame.height];
    };
    assert.deepEqual(sizeOf({ maxWidth: 1920 }), [800, 500], "without a DPR a frame has CSS pixels");
    assert.deepEqual(sizeOf({ maxWidth: 1920, dpr: 1.5 }), [1200, 750]);
    assert.deepEqual(sizeOf({ maxWidth: 1920, dpr: 2 }), [1600, 1000]);
    assert.deepEqual(sizeOf({ maxWidth: 1920, dpr: 3 }), [1600, 1000], "never larger than the captured pixels");
    assert.deepEqual(sizeOf({ maxWidth: 1440, dpr: 2 }), [1440, 900]);
    // A picture Electron holds at 2x names its size in DIP.
    const dip = { ...nativeImage(800, 500), getScaleFactors: () => [1, 2] };
    const frame = encodeLiveJpeg(dip, css, { maxWidth: 1920, quality: 70, maxBytes: 256 * 1024, dpr: 2 });
    assert.deepEqual([frame?.width, frame?.height], [1600, 1000]);
  });

  it("serves a DPR-scaled frame of a guest with the CSS viewport the person's pointer maps onto", async () => {
    const { autoPort, ref, guest } = await signInPortal();
    guest.wc.capturePage.mock.mockImplementation(async () => nativeImage(2880, 1800));
    const frame = await autoPort.captureLiveFrame!(ref, { quality: 70, frameCap: { maxWidth: 1920, dpr: 1.25 } });
    assert.ok(!("kind" in frame), JSON.stringify(frame));
    assert.deepEqual([frame.width, frame.height], [1800, 1125]);
    assert.deepEqual([frame.cssWidth, frame.cssHeight], [1440, 900]);
    autoPort.dispose();
  });

  it("bounds a capture that never answers and gives the frame capture back (review P2)", async () => {
    // Armed timers by id; a cleared one is gone.
    const timers = new Map<number, () => void>();
    let nextTimer = 0;
    const port: PreviewPort = {
      fromId: () => null,
      platform: "darwin",
      now: () => 0,
      setTimeout: (callback) => {
        timers.set(++nextTimer, callback);
        return nextTimer;
      },
      clearTimeout: (handle) => void timers.delete(handle as number),
      log: () => undefined,
    };
    const started: unknown[] = [];
    const stopped: unknown[] = [];
    const hang = () => new Promise<never>(() => undefined);
    const wc = { id: 7, isDestroyed: () => false, capturePage: hang } as unknown as Electron.WebContents;
    const sendCommand = mock.fn(hang);
    const capture = (control: boolean, hidden: boolean) =>
      createLiveFrameCapture({
        port,
        screencast: {
          withCaptureLock: (_tabId, work) => work(),
          startFrameCapture: async (_tabId, consumer) => void started.push(consumer),
          stopFrameCapture: async (_tabId, consumer) => void stopped.push(consumer),
        },
        control: { get: () => (control ? ({ debugger: { sendCommand } } as never) : undefined) }, // justified: a fake ControlSession's CDP handle, not a debugger statement
        requireWebContents: () => wc,
        resolvePopup: () => (hidden ? { webContents: wc, hidden: true } : undefined),
      }).captureLiveJpeg("tab_hang", { maxWidth: 960, quality: 70, maxBytes: 256 * 1024 });
    const expectTimeout = async (pending: Promise<unknown>, operation: string) => {
      await flush();
      assert.equal(timers.size, 1, "one bounded attempt is armed");
      const [id, fire] = [...timers][0]!;
      timers.delete(id);
      fire();
      await assert.rejects(pending, (error: unknown) => {
        assert.ok(error instanceof PreviewOperationError);
        assert.equal(error.operation, operation);
        assert.ok(error.cause instanceof CapturePageTimeoutError);
        return true;
      });
    };
    // A guest whose capturePage never answers (no control session, so no CDP fallback).
    await expectTimeout(capture(false, false), "liveFrame.capturePage");
    // A hidden popup whose CDP capture never answers: a timeout, not "unavailable".
    await expectTimeout(capture(true, true), "liveFrame.cdpCapture");
    assert.equal(sendCommand.mock.callCount(), 1);
    assert.equal(started.length, 2);
    assert.deepEqual(stopped, started, "every frame capture it started is given back");
  });

  it("does not start a frame queued past its deadline, and gives back a wake that answers late (review round 2 P2)", async () => {
    let clock = 0;
    const timers: Array<() => void> = [];
    const port: PreviewPort = {
      fromId: () => null,
      platform: "darwin",
      now: () => 0,
      setTimeout: (callback) => timers.push(callback),
      clearTimeout: () => undefined,
      log: () => undefined,
    };
    let releaseLock!: () => void;
    const lockFree = new Promise<void>((resolve) => (releaseLock = resolve));
    const started: unknown[] = [];
    const stopped: unknown[] = [];
    let wake: Promise<void> = Promise.resolve();
    const capturePage = mock.fn(async () => {
      throw new Error("an expired frame must not be captured");
    });
    const wc = { id: 8, isDestroyed: () => false, capturePage } as unknown as Electron.WebContents;
    const frames = createLiveFrameCapture({
      port,
      now: () => clock,
      screencast: {
        withCaptureLock: async (_tabId, work) => {
          await lockFree;
          return work();
        },
        startFrameCapture: (_tabId, consumer) => {
          started.push(consumer);
          return wake;
        },
        stopFrameCapture: async (_tabId, consumer) => void stopped.push(consumer),
      },
      control: { get: () => undefined },
      requireWebContents: () => wc,
    });
    const options = { maxWidth: 960, quality: 70, maxBytes: 256 * 1024 };
    // 1. Another capture of the tab holds its lock until after this frame's deadline.
    const queued = frames.captureLiveJpeg("tab_queued", { ...options, deadlineAt: 2_500 });
    clock = 2_600;
    releaseLock();
    await assert.rejects(queued, (error: unknown) => error instanceof PreviewOperationError && error.operation === "liveFrame.queued");
    assert.equal(started.length, 0, "an expired frame never starts a frame capture");
    // 2. The guest's wake does not answer before the deadline: the frame fails then, and the capture the wake
    // registered later is given back.
    clock = 0;
    let finishWake!: () => void;
    wake = new Promise<void>((resolve) => (finishWake = resolve));
    const waking = frames.captureLiveJpeg("tab_waking", { ...options, deadlineAt: 300 });
    await flush();
    assert.equal(timers.length, 1, "the wake is bounded by the deadline");
    timers.shift()!();
    await assert.rejects(waking, (error: unknown) => error instanceof PreviewOperationError && error.operation === "liveFrame.wake");
    assert.equal(stopped.length, 0);
    finishWake();
    await flush();
    assert.deepEqual(stopped, started, "the late wake's frame capture is given back");
    assert.equal(capturePage.mock.callCount(), 0);
  });
});
