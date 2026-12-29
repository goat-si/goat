// Regression tests for managed popup (:popup:<n>) screenshots, Retina CDP region crops,
// and sanitized redaction diagnostics (kept separate from Screencast.test.ts to respect 1000-line budget).
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { createPreviewManager } from "./Manager.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import type { PreviewPort } from "./previewPort.ts";
import {
  makeArtifactPort,
  makeCaptureGuest,
  makeFakeCdp,
  pngImage,
  TOP_FRAME,
} from "../test-fixtures/captureTestkit.ts";
import { calls, flush } from "../test-fixtures/previewTestkit.ts";

// Agent opens re-check DNS (Manager.ts egress.dnsCheck); a fixed public answer keeps these tests off the host resolver,
// which may hand back a fake-IP proxy address (198.18.0.0/15) that the egress guard rightly refuses.
const PUBLIC_DNS_EGRESS = { lookup: async () => [{ address: "93.184.216.34", family: 4 as const }] };

const makePngHeader = (width: number, height: number): Buffer => {
  const buf = Buffer.alloc(33);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
};
const makeJpegHeader = (width: number, height: number): Buffer => {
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

const makeManager = () => {
  const logs: string[] = [];
  const byId = new Map<number, Electron.WebContents>();
  const croppedRects: Electron.Rectangle[] = [];
  const makeNative = (width: number, height: number, pngBytes: Uint8Array = makePngHeader(width, height)) => ({
    isEmpty: () => false,
    toPNG: () => pngBytes,
    toJPEG: () => makeJpegHeader(width, height),
    getSize: () => ({ width, height }),
    crop: (rect: Electron.Rectangle) => {
      croppedRects.push(rect);
      return makeNative(rect.width, rect.height);
    },
    resize: ({ width: w, height: h }: { width?: number; height?: number }) => makeNative(w ?? width, h ?? height),
  });
  const port: PreviewPort = {
    fromId: (id) => byId.get(id) ?? null,
    platform: "darwin",
    now: () => Date.UTC(2026, 10, 29, 12),
    setTimeout,
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
    imageFromBuffer: (buf) => {
      const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
      return makeNative(view.getUint32(16, false), view.getUint32(20, false), buf);
    },
  };
  const manager = createPreviewManager(port, { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
  const add = (guest: ReturnType<typeof makeCaptureGuest>) => {
    byId.set(guest.wc.id, guest.wc as unknown as Electron.WebContents);
  };
  async function open(guest: ReturnType<typeof makeCaptureGuest>) {
    add(guest);
    const autoPort = manager.automation.portFor("goat2-local:thread-popup-cap");
    manager.subscribeAgentTabRequests((req) => {
      if (req.action !== "open") return;
      const runtime = runtimeTabIdFor(req.threadKey, req.tabId)!;
      void manager.createTab(runtime).then(() => manager.registerWebview(runtime, guest.wc.id));
    });
    const ref = await autoPort.openAgentTab({ requestId: `${autoPort.epoch}.c:1`, url: "https://example.com" });
    assert.ok("tabId" in ref);
    await flush();
    return { autoPort, ref };
  }
  return { manager, add, open, makeNative, croppedRects, logs };
};

describe("Preview managed popup screenshots and redaction diagnostics", () => {
  it("captures managed popup :popup:1 via hidden CDP fast-path, live_frame JPEG, and visible capturePage with CaptureRedaction verify+cleanup", async () => {
    const { manager, add, open, makeNative } = makeManager();
    const openerGuest = makeCaptureGuest({ id: 51, capturePage: async () => pngImage(makePngHeader(800, 600)) });
    let openerWindowOpen: ((details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) | undefined;
    let openerDidCreateWindow: ((win: Electron.BrowserWindow) => void) | undefined;
    Object.assign(openerGuest.wc, {
      setWindowOpenHandler: (fn: (details: Electron.HandlerDetails) => Electron.WindowOpenHandlerResponse) => {
        openerWindowOpen = fn;
      },
      on: mock.fn((event: string, listener: (...args: unknown[]) => void) => {
        if (event === "did-create-window") openerDidCreateWindow = listener as (win: Electron.BrowserWindow) => void;
      }),
    });
    const { autoPort, ref: openerRef } = await open(openerGuest);

    // Open a hidden managed popup (:popup:1) via the opener's windowOpenHandler + did-create-window.
    const cdpPng = makePngHeader(640, 480);
    const visiblePng = makePngHeader(500, 400);
    const popupCdp = makeFakeCdp({
      frames: [TOP_FRAME],
      captureScreenshot: () => ({ data: cdpPng.toString("base64") }),
    });
    const popupGuest = makeCaptureGuest({
      id: 52,
      cdp: popupCdp,
      capturePage: async () => makeNative(500, 400, visiblePng),
    });
    Object.assign(popupGuest.wc, {
      getURL: () => "https://accounts.example.com/oauth",
      getTitle: () => "OAuth",
    });
    add(popupGuest);

    assert.ok(openerWindowOpen, "opener must have windowOpenHandler");
    const openDecision = openerWindowOpen({
      url: "https://accounts.example.com/oauth",
      disposition: "new-window",
      features: "width=500,height=600",
    } as Electron.HandlerDetails);
    assert.equal(openDecision.action, "allow");
    let popupHostDestroyed = false;
    const popupHost = {
      webContents: popupGuest.wc,
      isDestroyed: () => popupHostDestroyed,
      destroy: () => {
        popupHostDestroyed = true;
      },
      show: mock.fn(),
      once: mock.fn(),
      off: mock.fn(),
    };
    openerDidCreateWindow?.(popupHost as unknown as Electron.BrowserWindow);

    const listedPopups = manager.listPopups(openerRef.tabId);
    assert.equal(listedPopups.length, 1);
    const popupRecord = listedPopups[0]!;
    assert.equal(popupRecord.hidden, true);
    assert.match(popupRecord.tabId, /:popup:1$/);

    const adopted = await autoPort.selectTab({ tabId: popupRecord.tabId });
    assert.ok(!("kind" in adopted), `expected adopted popup ref, got ${JSON.stringify(adopted)}`);

    // 1. Hidden popup screenshot takes CDP fast-path (zero capturePage calls) with pre+post verify & cleanup.
    const hiddenShot = await autoPort.capturePng(adopted.tabRef);
    assert.ok(!("kind" in hiddenShot), `hidden popup screenshot must succeed, got ${JSON.stringify(hiddenShot)}`);
    assert.equal(popupGuest.wc.capturePage.mock.callCount(), 0, "hidden popup fast-path must skip capturePage");
    assert.equal(hiddenShot.mimeType, "image/png");
    assert.equal(hiddenShot.width, 640);
    assert.equal(hiddenShot.height, 480);
    const hiddenMethods = popupCdp.helperCalls.map((call) => call.method);
    assert.equal(hiddenMethods.filter((method) => method === "verify").length, 3, "collect+pre+post verify must run");
    assert.equal(hiddenMethods.at(-1), "cleanup");

    // 2. Hidden popup live_frame (the person's own view) takes the CDP fast path without capturePage and without
    // CaptureRedaction (LiveFrameCapture.ts).
    assert.ok(autoPort.captureLiveFrame, "captureLiveFrame must be wired on automation port");
    const helperCallsBeforeLive = popupCdp.helperCalls.length;
    const liveFrame = await autoPort.captureLiveFrame(adopted.tabRef, { quality: 75 });
    assert.ok(!("kind" in liveFrame), `hidden popup live_frame must succeed, got ${JSON.stringify(liveFrame)}`);
    assert.equal(liveFrame.mimeType, "image/jpeg");
    assert.equal(liveFrame.png[0], 0xff);
    assert.equal(liveFrame.png[1], 0xd8);
    assert.equal(popupGuest.wc.capturePage.mock.callCount(), 0);
    assert.equal(popupCdp.helperCalls.length, helperCallsBeforeLive, "live_frame runs no CaptureRedaction script");

    // 3. After reveal (hidden=false), visible popup captures via capturePage with CaptureRedaction verify+cleanup.
    popupRecord.reveal();
    assert.equal(manager.getPopup(popupRecord.tabId)?.hidden, false);
    const visibleShot = await autoPort.capturePng(adopted.tabRef);
    assert.ok(!("kind" in visibleShot), `visible popup screenshot must succeed, got ${JSON.stringify(visibleShot)}`);
    assert.ok(popupGuest.wc.capturePage.mock.callCount() >= 1, "visible popup should use capturePage");
    assert.equal(visibleShot.width, 500);
    assert.equal(visibleShot.height, 400);
    assert.equal(popupCdp.helperCalls.at(-1)?.method, "cleanup");

    autoPort.dispose();
    await manager.destroy();
  });

  it("scales CSS region to physical pixels and clamps bounds on Retina CDP Page.captureScreenshot captures", async () => {
    const { manager, add, croppedRects } = makeManager();
    const retinaCdpPng = makePngHeader(1600, 1200);
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME],
      captureScreenshot: () => ({ data: retinaCdpPng.toString("base64") }),
      layoutMetrics: { cssLayoutViewport: { clientWidth: 800, clientHeight: 600 } },
    });
    const guest = makeCaptureGuest({
      id: 53,
      cdp,
      capturePage: async () => {
        throw new Error("Current display surface not available for capture");
      },
    });
    add(guest);
    await manager.createTab("tab_retina_cdp_crop");
    await manager.registerWebview("tab_retina_cdp_crop", 53);
    await flush();

    const shot = await manager.screencast.captureRedactedPng("tab_retina_cdp_crop", {
      region: { x: 100, y: 50, width: 300, height: 150 },
    });
    assert.deepEqual(croppedRects, [{ x: 200, y: 100, width: 600, height: 300 }]);
    assert.equal(shot.width, 300);
    assert.equal(shot.height, 150);
    assert.equal(shot.cssWidth, 300);
    assert.equal(shot.cssHeight, 150);
    await manager.destroy();
  });

  it("maps no-control-session with DevTools open to devtools_open and logs sanitized redaction metadata", async () => {
    const kit = makeManager();
    let devToolsOpened = false;
    const cdpBadVerify = makeFakeCdp({
      frames: [
        {
          ...TOP_FRAME,
          verify: [
            { ok: true, forced: 0, failures: 0 },
            { ok: false, forced: 1, failures: 1 },
          ],
        },
      ],
    });
    const guest = makeCaptureGuest({
      id: 54,
      cdp: cdpBadVerify,
      capturePage: async () => pngImage(Buffer.from("png")),
    });
    Object.assign(guest.wc, {
      getURL: () => "https://secret.example.com/private?token=super_secret_token_value",
      isDevToolsOpened: () => devToolsOpened,
    });
    const { autoPort, ref } = await kit.open(guest);

    const refused = await autoPort.capturePng(ref);
    assert.equal("kind" in refused && refused.kind, "refused");
    if ("kind" in refused) assert.equal(refused.reason, "redaction_refused");
    const redactionLog = kit.logs.find((line) => line.includes("verification-mismatch"));
    assert.ok(redactionLog, `expected sanitized redaction log, got: ${JSON.stringify(kit.logs)}`);
    assert.equal(redactionLog.includes("super_secret_token_value"), false, "diagnostic log must never include URLs or secrets");

    const detachAndOpenDevTools = () => {
      devToolsOpened = true;
      kit.manager.controlSession(54)?.close();
    };
    guest.wc.setBackgroundThrottling.mock.mockImplementationOnce(() => {
      detachAndOpenDevTools();
      const detachListeners = calls(cdpBadVerify.debuggee.on)
        .filter(([ev]) => ev === "detach")
        .map(([, fn]) => fn as () => void);
      for (const fn of detachListeners) fn();
    });
    devToolsOpened = false;
    const dtRes = await autoPort.capturePng(ref);
    assert.equal("kind" in dtRes && dtRes.kind, "refused");
    if ("kind" in dtRes) assert.equal(dtRes.reason, "devtools_open");

    autoPort.dispose();
    await kit.manager.destroy();
  });
});
