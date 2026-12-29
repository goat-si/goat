// Ports of GOAT v1 apps/desktop/src/preview/Manager.test.ts @ 916b5ccc1b2 screenshot, frame-capture and artifact
// cases (v1 line in brackets; still images stand in for v1's recordings where v1 drove frame capture through
// startRecording, which is slice 2b) plus the GOAT 2 capture rules of plan 2a: masked before any pixel, refused
// without a control session, re-verified right before capturePage, one capture per tab at a time.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { createPreviewManager } from "./Manager.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import type { PreviewPort } from "./previewPort.ts";
import { createBackgroundThrottlingController } from "../window/backgroundThrottling.ts";
import {
  makeArtifactPort,
  makeCaptureGuest,
  makeFakeCdp,
  pngImage,
  TOP_FRAME,
} from "../test-fixtures/captureTestkit.ts";
import { calls, flush, makeClock } from "../test-fixtures/previewTestkit.ts";

// Agent opens re-check DNS (Manager.ts egress.dnsCheck); a fixed public answer keeps these tests off the host resolver,
// which may hand back a fake-IP proxy address (198.18.0.0/15) that the egress guard rightly refuses.
const PUBLIC_DNS_EGRESS = { lookup: async () => [{ address: "93.184.216.34", family: 4 as const }] };

const makePngHeader = (width: number, height: number, bytes = 33): Buffer => {
  const buf = Buffer.alloc(Math.max(33, bytes));
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
};

/** Real timers (capture retries wait 120 ms), a fixed clock for the artifact names. */
const makeManager = (clock?: ReturnType<typeof makeClock>, backgroundThrottling?: ReturnType<typeof createBackgroundThrottlingController>) => {
  const logs: string[] = [];
  let fromId: (id: number) => unknown = () => null;
  const port: PreviewPort = {
    fromId: (id) => fromId(id) as Electron.WebContents | null,
    platform: "darwin",
    now: clock?.now ?? (() => Date.UTC(2026, 10, 29, 12)),
    setTimeout: clock?.setTimeout ?? ((callback, delayMs) => setTimeout(callback, delayMs)),
    clearTimeout: clock?.clearTimeout ?? ((handle) => clearTimeout(handle as ReturnType<typeof setTimeout>)),
    log: (line) => logs.push(line),
  };
  const artifacts = makeArtifactPort();
  const manager = createPreviewManager(port, { artifacts, egress: PUBLIC_DNS_EGRESS, ...(backgroundThrottling ? { backgroundThrottling } : {}) });
  return {
    manager,
    artifacts,
    logs,
    setFromId: (next: (id: number) => unknown) => {
      fromId = next;
    },
  };
};

const register = async (
  kit: ReturnType<typeof makeManager>,
  tabId: string,
  guest: ReturnType<typeof makeCaptureGuest>,
) => {
  await kit.manager.createTab(tabId);
  await kit.manager.registerWebview(tabId, guest.wc.id);
  // registerWebview opens the control session in the background (v1 restoreControlSession).
  await flush();
  assert.ok(kit.manager.controlSession(guest.wc.id), "control session attached");
};

const mainWindow = (setBackgroundThrottling = mock.fn((_enabled: boolean) => undefined)) => {
  let close: (() => void) | undefined;
  const window = {
    isDestroyed: () => false,
    once: mock.fn((event: string, listener: () => void) => {
      if (event === "closed") close = listener;
    }),
    webContents: { setBackgroundThrottling },
  };
  return { window: window as unknown as Electron.BrowserWindow, setBackgroundThrottling, close: () => close?.() };
};

describe("PreviewManager screenshots", () => {

  // v1 :1696.
  it("discards a screenshot that resolves after its guest is replaced", async () => {
    const kit = makeManager();
    const pending = Promise.withResolvers<ReturnType<typeof pngImage>>();
    const first = makeCaptureGuest({ id: 42, capturePage: () => pending.promise });
    const replacement = makeCaptureGuest({ id: 43, capturePage: async () => pngImage(Buffer.from("new")) });
    let current: unknown = first.wc;
    kit.setFromId(() => current);
    await register(kit, "tab_1", first);
    const capture = kit.manager.captureScreenshot("tab_1");
    while (first.wc.capturePage.mock.callCount() === 0) await new Promise((resolve) => setTimeout(resolve, 1));
    current = replacement.wc;
    await kit.manager.registerWebview("tab_1", 43);
    pending.resolve(pngImage(Buffer.from("stale-png")));
    await assert.rejects(capture, (error: unknown) => (error as { _tag?: string })._tag === "PreviewWebContentsNotFoundError");
    assert.equal(first.wc.capturePage.mock.callCount(), 1);
    assert.equal(kit.artifacts.writeFile.mock.callCount(), 0);
    // The masks came off the replaced guest's page anyway.
    assert.equal(first.cdp.helperCalls.at(-1)?.method, "cleanup");
  });

  it("refuses a screenshot without a control session and takes no pixels", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("png")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_1");
    // DevTools open: no control session can attach (ControlSession.ts), so nothing can be masked.
    Object.assign(guest.wc, { isDevToolsOpened: () => true });
    await kit.manager.registerWebview("tab_1", 42);
    await flush();
    assert.equal(kit.manager.controlSession(42), undefined);
    await assert.rejects(kit.manager.captureScreenshot("tab_1"), (error: unknown) => {
      assert.equal((error as { _tag?: string })._tag, "PreviewCaptureRedactionError");
      assert.equal((error as { reason?: string }).reason, "no-control-session");
      return true;
    });
    assert.equal(guest.wc.capturePage.mock.callCount(), 0);
    assert.equal(kit.manager.screencast.activeTabs().length, 0);
  });

  it("refuses when a mask fails its last check and writes nothing", async () => {
    const kit = makeManager();
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, verify: [{ ok: true, forced: 0, failures: 0 }, { ok: false, forced: 1, failures: 1 }] }],
    });
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("png")), cdp });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_1", guest);
    await assert.rejects(kit.manager.captureScreenshot("tab_1"), (error: unknown) => (error as { reason?: string }).reason === "verification-mismatch");
    // Only the discarded warmup ran; the kept capture never did.
    assert.equal(guest.wc.capturePage.mock.callCount(), 1);
    assert.equal(kit.artifacts.writeFile.mock.callCount(), 0);
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
  });

  it("runs one capture of a tab at a time", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("png")) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_1", guest);
    await Promise.all([kit.manager.captureScreenshot("tab_1"), kit.manager.captureScreenshot("tab_1")]);
    // The second capture's masks (auto-attach on) start only after the first one's are gone (auto-attach off).
    assert.deepEqual(
      guest.cdp.autoAttachCalls().map((call) => call.autoAttach),
      [true, false, true, false],
    );
    const methods = guest.cdp.helperCalls.map((call) => call.method);
    assert.ok(methods.indexOf("cleanup") < methods.lastIndexOf("collect"));
  });
});

describe("PreviewManager frame capture", () => {
  it("refuses navigation while an idle reservation holds the guest", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_reserved_navigation");
    await kit.manager.registerWebview("tab_reserved_navigation", 42);
    const id = await kit.manager.reserveIdleTabClose("tab_reserved_navigation", 42, 1);
    assert.ok(id);
    await assert.rejects(kit.manager.navigate("tab_reserved_navigation", "https://example.net/"), { _tag: "PreviewTabNotFoundError" });
    await kit.manager.cancelIdleTabClose("tab_reserved_navigation", id, 1);
  });
  it("does not lose an explicit close while idle cleanup is active", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    const states: Array<{ webContentsId: number | null }> = [];
    kit.manager.subscribeStateChanges((_id, state) => states.push(state));
    await kit.manager.createTab("tab_close_reserved");
    await kit.manager.registerWebview("tab_close_reserved", 42);
    const id = await kit.manager.reserveIdleTabClose("tab_close_reserved", 42, 1);
    assert.ok(id);
    assert.equal(await kit.manager.beginIdleTabCleanup("tab_close_reserved", id, 1), true);
    const closing = kit.manager.closeTab("tab_close_reserved");
    await flush();
    assert.equal(states.at(-1)?.webContentsId, 42);
    await kit.manager.cancelIdleTabClose("tab_close_reserved", id, 1);
    await closing;
    assert.equal(states.at(-1)?.webContentsId, null);
  });

  // v1 :1319.
  it("does not commit failed starts and retries throttle restoration", async () => {
    const kit = makeManager();
    const setBackgroundThrottling = mock.fn((_enabled: boolean) => undefined);
    const window = mainWindow(setBackgroundThrottling);
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_capture_throttling_failure");
    await kit.manager.registerWebview("tab_capture_throttling_failure", 42);
    kit.manager.setMainWindow(window.window);
    const consumer = Symbol("still-image");

    setBackgroundThrottling.mock.mockImplementationOnce(() => {
      throw new Error("start throttling update failed");
    });
    await assert.rejects(kit.manager.screencast.startFrameCapture("tab_capture_throttling_failure", consumer));
    await kit.manager.screencast.startFrameCapture("tab_capture_throttling_failure", consumer);
    assert.deepEqual(calls(setBackgroundThrottling), [[false], [false]]);

    setBackgroundThrottling.mock.mockImplementationOnce(() => {
      throw new Error("stop throttling update failed");
    }, 2);
    await kit.manager.screencast.stopFrameCapture("tab_capture_throttling_failure", consumer);
    assert.deepEqual(calls(setBackgroundThrottling), [[false], [false], [true], [true]]);

    await kit.manager.screencast.startFrameCapture("tab_capture_throttling_failure", consumer);
    await kit.manager.screencast.stopFrameCapture("tab_capture_throttling_failure", consumer);
    assert.deepEqual(calls(setBackgroundThrottling), [[false], [false], [true], [true], [false], [true]]);
  });

  // v1 :1476.
  it("refuses frame capture once the main window has closed", async () => {
    const kit = makeManager();
    const window = mainWindow();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_window_close_race");
    await kit.manager.registerWebview("tab_window_close_race", 42);
    kit.manager.setMainWindow(window.window);
    window.close();
    await assert.rejects(kit.manager.screencast.startFrameCapture("tab_window_close_race", Symbol("still")), (error: unknown) => {
      assert.equal((error as { _tag?: string })._tag, "PreviewMainWindowClosedError");
      assert.equal((error as { tabId?: string }).tabId, "tab_window_close_race");
      return true;
    });
    const replacement = mainWindow();
    kit.manager.setMainWindow(replacement.window);
    await kit.manager.screencast.startFrameCapture("tab_window_close_race", Symbol("still"));
  });
});

describe("PreviewManager artifacts", () => {
  // v1 :2631.
  it("reveals only files inside the configured browser artifact directory", async () => {
    const kit = makeManager();
    await kit.manager.revealArtifact("/tmp/t3/dev/browser-artifacts/browser-screenshot-test.png");
    assert.deepEqual(calls(kit.artifacts.showItemInFolder), [["/tmp/t3/dev/browser-artifacts/browser-screenshot-test.png"]]);
    await assert.rejects(kit.manager.revealArtifact("/tmp/t3/dev/settings.json"), (error: unknown) => {
      assert.deepEqual(
        { ...(error as object), message: undefined },
        {
          _tag: "PreviewArtifactPathOutsideDirectoryError",
          name: "PreviewArtifactPathOutsideDirectoryError",
          artifactPath: "/tmp/t3/dev/settings.json",
          artifactDirectory: "/tmp/t3/dev/browser-artifacts",
          message: undefined,
        },
      );
      assert.equal("cause" in (error as object), false);
      return true;
    });
    await assert.rejects(kit.manager.copyArtifactToClipboard("/tmp/t3/dev/browser-artifacts/../settings.json"));
    assert.equal(kit.artifacts.writeClipboardPng.mock.callCount(), 0);
  });

  it("falls back to redacted CDP Page.captureScreenshot when capturePage fails or returns empty, still verifying masks before and after", async () => {
    const fallbackPng = makePngHeader(640, 480);
    const kit = makeManager();
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME],
      captureScreenshot: () => ({ data: fallbackPng.toString("base64") }),
    });
    const guest = makeCaptureGuest({
      cdp,
      capturePage: async () => {
        throw new Error("Current display surface not available for capture");
      },
    });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_cdp_fallback", guest);

    const shot = await kit.manager.screencast.captureRedactedPng("tab_cdp_fallback");
    assert.equal(shot.width, 640);
    assert.equal(shot.height, 480);
    assert.deepEqual(Buffer.from(shot.png), fallbackPng);
    const methods = cdp.helperCalls.map((c) => c.method);
    assert.equal(methods.filter((m) => m === "verify").length, 3);
    assert.equal(methods.at(-1), "cleanup");

    // Post-fallback redaction verification failure must still fail closed with PreviewCaptureRedactionError.
    const cdpBadVerify = makeFakeCdp({
      frames: [
        {
          ...TOP_FRAME,
          verify: [
            { ok: true, forced: 0, failures: 0 },
            { ok: true, forced: 0, failures: 0 },
            { ok: false, forced: 1, failures: 1 },
          ],
        },
      ],
      captureScreenshot: () => ({ data: fallbackPng.toString("base64") }),
    });
    const guestBad = makeCaptureGuest({
      id: 44,
      cdp: cdpBadVerify,
      capturePage: async () => ({ toPNG: () => Buffer.alloc(0), isEmpty: () => true }),
    });
    kit.setFromId(() => guestBad.wc);
    await register(kit, "tab_cdp_bad_verify", guestBad);
    await assert.rejects(
      kit.manager.screencast.captureRedactedPng("tab_cdp_bad_verify"),
      (err: unknown) => (err as { _tag?: string; reason?: string })._tag === "PreviewCaptureRedactionError" && (err as { reason?: string }).reason === "verification-mismatch",
    );
    assert.equal(cdpBadVerify.helperCalls.at(-1)?.method, "cleanup");
  });

  async function captureAgentTab(manager: ReturnType<typeof createPreviewManager>, guestId: number, url = "https://example.com") {
    const port = manager.automation.portFor("goat2-local:thread-diag");
    manager.subscribeAgentTabRequests((req) => {
      if (req.action !== "open") return;
      const runtime = runtimeTabIdFor(req.threadKey, req.tabId)!;
      void manager.createTab(runtime).then(() => manager.registerWebview(runtime, guestId));
    });
    const opened = await port.openAgentTab({ requestId: `${port.epoch}.c:1`, url });
    assert.ok("tabId" in opened);
    await flush();
    const res = await port.capturePng(opened);
    port.dispose();
    return { res, tabId: opened.tabId };
  }

  it("bounds hung CDP Page.captureScreenshot fallback with a timeout, cleans up masks, resets capturing, and maps to capture_timeout", async () => {
    const logs: string[] = [];
    let fromId: (id: number) => unknown = () => null;
    const port: PreviewPort = {
      fromId: (id) => fromId(id) as Electron.WebContents | null,
      platform: "darwin",
      now: () => Date.UTC(2026, 10, 29, 12),
      // Compress long capture timeouts so the test exercises the real timeout wiring in milliseconds.
      setTimeout: (callback, delayMs) => setTimeout(callback, delayMs >= 1_000 ? 15 : delayMs),
      clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
      log: (line) => logs.push(line),
    };
    const manager = createPreviewManager(port, { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
    const cdp = makeFakeCdp({
      frames: [TOP_FRAME],
      hang: new Set(["Page.captureScreenshot@"]),
    });
    const guest = makeCaptureGuest({
      id: 46,
      cdp,
      capturePage: () => new Promise(() => undefined),
    });
    fromId = () => guest.wc;
    const latestCapturing = new Map<string, boolean>();
    manager.subscribeStateChanges((tabId, state) => latestCapturing.set(tabId, state.capturing));
    const { res, tabId } = await captureAgentTab(manager, guest.wc.id);
    assert.ok("kind" in res && res.kind === "refused");
    assert.equal(res.reason, "capture_timeout");
    assert.equal(latestCapturing.get(tabId), false, "capturing must reset after timeout");
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup", "redaction masks must be cleaned up after hung fallback timeout");
    assert.ok(logs.some((line) => line.includes("Preview CDP screenshot fallback failed")));
    await manager.destroy();
  });

  it("BR-N1: retries once after 250ms settle on subframe-navigated, masks persistently churning ad iframes opaquely, and keeps main-frame/secret-fence fail-closed as transient_frame_navigation", async () => {
    const adFrame = {
      frameId: "ad-iframe-1",
      parentId: TOP_FRAME.frameId,
      url: "https://siape.veta.naver.com/ad",
      ownerBackendNodeId: 707,
    };
    const makeFastPort = (logs: string[], fromId: () => unknown): PreviewPort => ({
      fromId: () => fromId() as Electron.WebContents | null,
      platform: "darwin",
      now: () => Date.UTC(2026, 10, 29, 12),
      setTimeout: (cb, ms) => setTimeout(cb, ms >= 200 ? 10 : ms),
      clearTimeout: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
      log: (line) => logs.push(line),
    });

    async function navigateDuringCapture(frame: typeof TOP_FRAME) {
      const cdp = makeFakeCdp({ frames: frame === TOP_FRAME ? [TOP_FRAME] : [TOP_FRAME, frame] });
      const guest = makeCaptureGuest({
        cdp,
        capturePage: async () => {
          cdp.emit("Page.frameNavigated", { frame: { id: frame.frameId } });
          return pngImage(Buffer.from("frame"));
        },
      });
      const manager = createPreviewManager(makeFastPort([], () => guest.wc), { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
      const { res } = await captureAgentTab(manager, guest.wc.id, "https://www.naver.com");
      await manager.destroy();
      return { res, cdp, captures: guest.wc.capturePage.mock.callCount() };
    }

    const ad = await navigateDuringCapture(adFrame);
    assert.ok(!("kind" in ad.res), JSON.stringify(ad.res));
    assert.equal(ad.cdp.nodeCalls.filter((c) => c.method === "showOwner").length, 1, "keep the ad masked on retry");
    assert.ok(ad.captures >= 2);

    const top = await navigateDuringCapture(TOP_FRAME);
    assert.ok("kind" in top.res && top.res.kind === "refused");
    assert.equal(top.res.reason, "transient_frame_navigation");
  });
});
