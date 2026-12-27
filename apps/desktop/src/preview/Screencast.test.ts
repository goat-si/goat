// Ports of GOAT v1 apps/desktop/src/preview/Manager.test.ts @ 916b5ccc1b2 screenshot, frame-capture and artifact
// cases (v1 line in brackets; still images stand in for v1's recordings where v1 drove frame capture through
// startRecording, which is slice 2b) plus the GOAT 2 capture rules of plan 2a: masked before any pixel, refused
// without a control session, re-verified right before capturePage, one capture per tab at a time.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { installPreviewIpc, type PreviewIpcEvent } from "./ipc.ts";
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
import { calls, flush, makeClock, makeTestHostWebContents } from "../test-fixtures/previewTestkit.ts";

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

/** Real timers (capture retries wait 120 ms), a fixed clock for the artifact names. */
const makeManager = (clock?: ReturnType<typeof makeClock>) => {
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
  const manager = createPreviewManager(port, { artifacts, egress: PUBLIC_DNS_EGRESS });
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
  // v1 :1236.
  it("preserves both screenshots of the same site in the same millisecond", async () => {
    const kit = makeManager();
    const firstPng = Buffer.from("first-preview-png");
    const secondPng = Buffer.from("second-preview-png");
    const images = [firstPng, firstPng, secondPng, secondPng];
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(images.shift()!) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_1", guest);
    const first = await kit.manager.captureScreenshot("tab_1");
    const second = await kit.manager.captureScreenshot("tab_1");

    assert.equal(first.createdAt, second.createdAt);
    assert.notEqual(first.id, second.id);
    assert.notEqual(first.path, second.path);
    assert.match(first.id, /^browser-screenshot-example-com-[a-z0-9]+-[0-9a-f]{8}$/);
    assert.match(second.id, /^browser-screenshot-example-com-[a-z0-9]+-[0-9a-f]{8}$/);
    assert.equal(first.path, `/tmp/t3/dev/browser-artifacts/${first.id}.png`);
    assert.deepEqual(calls(kit.artifacts.writeFile), [
      [first.path, firstPng],
      [second.path, secondPng],
    ]);
    assert.deepEqual(first, { ...first, tabId: "tab_1", mimeType: "image/png", sizeBytes: firstPng.byteLength });
  });

  // v1 :200-203 / :361-394: a cold guest may reject capturePage; each capture gets three tries.
  it("retries a rejected capturePage and keeps the masks until the pixels are taken", async () => {
    const kit = makeManager();
    const png = Buffer.from("png");
    let calls_ = 0;
    const guest = makeCaptureGuest({
      capturePage: async () => {
        calls_ += 1;
        if (calls_ <= 2) throw new Error("UnknownVizError");
        return pngImage(png);
      },
    });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_1", guest);
    const artifact = await kit.manager.captureScreenshot("tab_1");
    // Warmup: two rejections and a success; then the capture that is kept.
    assert.equal(guest.wc.capturePage.mock.callCount(), 4);
    assert.equal(artifact.sizeBytes, png.byteLength);
    // The masks were verified once more after the paint check, and taken off only after the capture.
    const methods = guest.cdp.helperCalls.map((call) => call.method);
    // Verified when masked, again right before the pixels and once more after them.
    assert.equal(methods.filter((method) => method === "verify").length, 3);
    assert.equal(methods.at(-1), "cleanup");
  });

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

  it("removes the masks and restores throttling when the capture throws", async () => {
    const kit = makeManager();
    const window = mainWindow();
    const guest = makeCaptureGuest({
      capturePage: async () => {
        throw new Error("Current display surface not available for capture");
      },
    });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_1", guest);
    kit.manager.setMainWindow(window.window);
    await assert.rejects(kit.manager.captureScreenshot("tab_1"), (error: unknown) => (error as { operation?: string }).operation === "captureScreenshot.capturePage");
    assert.equal(guest.wc.capturePage.mock.callCount(), 6);
    assert.equal(guest.cdp.helperCalls.at(-1)?.method, "cleanup");
    assert.deepEqual(guest.cdp.autoAttachCalls().at(-1), { autoAttach: false, sessionId: undefined });
    assert.equal(guest.cdp.listenerCount(), 1, "only the control session still listens");
    assert.deepEqual(calls(guest.wc.setBackgroundThrottling), [[false], [true]]);
    assert.deepEqual(calls(window.setBackgroundThrottling), [[false], [true]]);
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

  it("answers the IPC call with v1's encoded failure", async () => {
    const kit = makeManager();
    const host = makeTestHostWebContents();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("png")), host });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_1");
    Object.assign(guest.wc, { isDevToolsOpened: () => true });
    await kit.manager.registerWebview("tab_1", 42);
    const handlers = new Map<string, (event: PreviewIpcEvent, payload: unknown) => unknown>();
    const sender = { isDestroyed: () => false, mainFrame: {} };
    kit.manager.setMainWindow({ isDestroyed: () => false, once: () => undefined, webContents: Object.assign(sender, { setBackgroundThrottling: () => undefined }) } as never);
    installPreviewIpc({
      ipcMain: { handle: (channel, listener) => handlers.set(channel, listener), removeHandler: () => undefined },
      manager: kit.manager,
      isTrustedAppFrame: () => true,
    });
    const event = { sender, senderFrame: sender.mainFrame } as unknown as PreviewIpcEvent;
    const failure = await handlers.get("desktop:preview-capture-screenshot")!(event, { tabId: "tab_1" });
    assert.deepEqual(failure, { _tag: "PreviewCaptureFailure", reason: "redaction-refused", stage: "screenshot" });
    const missing = await handlers.get("desktop:preview-capture-screenshot")!(event, { tabId: "tab_none" });
    assert.deepEqual(missing, { _tag: "PreviewCaptureFailure", reason: "renderer-unavailable", stage: "screenshot" });
    await assert.rejects(
      Promise.resolve().then(() => handlers.get("desktop:preview-reveal-artifact")!(event, { path: " /x" })),
      /path must be a trimmed/,
    );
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
  it("expires before begin without closing, and holds an active cleanup closed until cancellation", async () => {
    const clock = makeClock();
    const kit = makeManager(clock);
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_expiry");
    await kit.manager.registerWebview("tab_expiry", 42);
    const first = await kit.manager.reserveIdleTabClose("tab_expiry", 42, 1);
    assert.ok(first);
    clock.advance(60_000);
    await flush();
    assert.equal(await kit.manager.beginIdleTabCleanup("tab_expiry", first, 1), false);
    const second = await kit.manager.reserveIdleTabClose("tab_expiry", 42, 2);
    assert.ok(second);
    assert.equal(await kit.manager.beginIdleTabCleanup("tab_expiry", second, 2), true);
    clock.advance(60_000);
    await flush();
    assert.equal(await kit.manager.finishIdleTabClose("tab_expiry", second, 2), false);
    await assert.rejects(kit.manager.screencast.startFrameCapture("tab_expiry", Symbol("still")));
    await kit.manager.cancelIdleTabClose("tab_expiry", second, 2);
    const consumer = Symbol("after");
    await kit.manager.screencast.startFrameCapture("tab_expiry", consumer);
    await kit.manager.screencast.stopFrameCapture("tab_expiry", consumer);
  });
  it("refuses finish when an idle guest becomes unresponsive", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_hung_reserved");
    await kit.manager.registerWebview("tab_hung_reserved", 42);
    const id = await kit.manager.reserveIdleTabClose("tab_hung_reserved", 42, 1);
    assert.ok(id);
    assert.equal(await kit.manager.beginIdleTabCleanup("tab_hung_reserved", id, 1), true);
    const unresponsive = calls(guest.wc.on).find(([name]) => name === "unresponsive")?.[1] as (() => void);
    unresponsive();
    assert.equal(await kit.manager.finishIdleTabClose("tab_hung_reserved", id, 1), false);
    await kit.manager.cancelIdleTabClose("tab_hung_reserved", id, 1);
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
  it("refuses a reservation during capture and capture during a reservation", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    await kit.manager.createTab("tab_reserved");
    await kit.manager.registerWebview("tab_reserved", 42);
    const consumer = Symbol("still");
    await kit.manager.screencast.startFrameCapture("tab_reserved", consumer);
    assert.equal(await kit.manager.reserveIdleTabClose("tab_reserved", 42, 1), null);
    await kit.manager.screencast.stopFrameCapture("tab_reserved", consumer);
    const reservation = await kit.manager.reserveIdleTabClose("tab_reserved", 42, 1);
    assert.ok(reservation);
    await assert.rejects(kit.manager.screencast.startFrameCapture("tab_reserved", consumer));
    assert.equal(await kit.manager.beginIdleTabCleanup("tab_reserved", reservation, 1), true);
    assert.equal(await kit.manager.finishIdleTabClose("tab_reserved", reservation, 1), true);
  });
  it("publishes capture activity until the final overlapping consumer stops", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    kit.setFromId(() => guest.wc);
    const states: boolean[] = [];
    kit.manager.subscribeStateChanges((_id, state) => states.push(state.capturing));
    await kit.manager.createTab("tab_activity");
    await kit.manager.registerWebview("tab_activity", 42);
    const still = Symbol("still");
    await kit.manager.screencast.startFrameCapture("tab_activity", still);
    assert.equal(states.at(-1), true);
    await kit.manager.screencast.startFrameCapture("tab_activity", "recording");
    await kit.manager.screencast.stopFrameCapture("tab_activity", still);
    assert.equal(states.at(-1), true);
    await kit.manager.screencast.stopFrameCapture("tab_activity", "recording");
    assert.equal(states.at(-1), false);
  });
  // v1 :1271 (still images for v1's recordings).
  it("keeps every captured guest unthrottled until its frame capture stops", async () => {
    const kit = makeManager();
    const window = mainWindow();
    const host = makeTestHostWebContents();
    const first = makeCaptureGuest({ id: 41, host, capturePage: async () => pngImage(Buffer.from("a")) });
    const second = makeCaptureGuest({ id: 42, host, capturePage: async () => pngImage(Buffer.from("b")) });
    const byId = new Map<number, unknown>([[41, first.wc], [42, second.wc]]);
    kit.setFromId((id) => byId.get(id) ?? null);
    await kit.manager.createTab("tab_capture_throttling_1");
    await kit.manager.createTab("tab_capture_throttling_2");
    await kit.manager.registerWebview("tab_capture_throttling_1", 41);
    await kit.manager.registerWebview("tab_capture_throttling_2", 42);
    kit.manager.setMainWindow(window.window);
    const one = Symbol("one");
    const two = Symbol("two");
    await kit.manager.screencast.startFrameCapture("tab_capture_throttling_1", one);
    await kit.manager.screencast.startFrameCapture("tab_capture_throttling_2", two);
    assert.deepEqual(calls(window.setBackgroundThrottling), [[false]]);
    assert.deepEqual(calls(first.wc.setBackgroundThrottling), [[false]]);
    assert.deepEqual(calls(second.wc.setBackgroundThrottling), [[false]]);

    await kit.manager.screencast.stopFrameCapture("tab_capture_throttling_1", one);
    assert.deepEqual(calls(window.setBackgroundThrottling), [[false]]);
    assert.deepEqual(calls(first.wc.setBackgroundThrottling), [[false], [true]]);
    assert.deepEqual(calls(second.wc.setBackgroundThrottling), [[false]]);

    await kit.manager.screencast.stopFrameCapture("tab_capture_throttling_2", two);
    assert.deepEqual(calls(window.setBackgroundThrottling), [[false], [true]]);
    assert.deepEqual(calls(second.wc.setBackgroundThrottling), [[false], [true]]);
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

  it("coordinates with a shared backgroundThrottling controller so window reveal never breaks active capture", async () => {
    const controller = createBackgroundThrottlingController();
    const logs: string[] = [];
    let fromId: (id: number) => unknown = () => null;
    const port: PreviewPort = {
      fromId: (id) => fromId(id) as Electron.WebContents | null,
      platform: "darwin",
      now: () => Date.UTC(2026, 10, 29, 12),
      setTimeout: (callback, delayMs) => setTimeout(callback, delayMs),
      clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
      log: (line) => logs.push(line),
    };
    const manager = createPreviewManager(port, {
      artifacts: makeArtifactPort(),
      egress: PUBLIC_DNS_EGRESS,
      backgroundThrottling: controller,
    });
    let throttled = true;
    const setBackgroundThrottling = mock.fn((enabled: boolean) => {
      throttled = enabled;
    });
    let close: (() => void) | undefined;
    const win = {
      isDestroyed: () => false,
      once: (event: string, listener: () => void) => {
        if (event === "closed") close = listener;
      },
      webContents: {
        isDestroyed: () => false,
        getBackgroundThrottling: () => throttled,
        setBackgroundThrottling,
      },
    } as unknown as Electron.BrowserWindow;
    const guest = makeCaptureGuest({ capturePage: async () => pngImage(Buffer.from("a")) });
    fromId = () => guest.wc;

    await manager.createTab("tab_shared_throttle");
    await manager.registerWebview("tab_shared_throttle", guest.wc.id);
    controller.attachWindow(win, { observeClose: false });
    manager.setMainWindow(win);

    // Default state: throttled
    assert.equal(throttled, true);
    assert.equal(controller.isUnthrottled(), false);

    // Start capture: unthrottled; reconciling on reveal preserves unthrottled state
    const consumer = Symbol("capture");
    await manager.screencast.startFrameCapture("tab_shared_throttle", consumer);
    assert.equal(throttled, false);
    assert.equal(controller.isUnthrottled(), true);
    controller.reconcile(win);
    assert.equal(throttled, false);

    // Stop capture: throttling restored immediately
    await manager.screencast.stopFrameCapture("tab_shared_throttle", consumer);
    assert.equal(throttled, true);
    assert.equal(controller.isUnthrottled(), false);
    close?.();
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

  it("copies an artifact's PNG to the clipboard and refuses an empty image", async () => {
    const kit = makeManager();
    await kit.manager.copyArtifactToClipboard("/tmp/t3/dev/browser-artifacts/a.png");
    assert.deepEqual(calls(kit.artifacts.writeClipboardPng), [[Uint8Array.from(Buffer.from("png"))]]);
    kit.artifacts.loadImage.mock.mockImplementationOnce(() => ({ isEmpty: () => true, toPNG: () => Buffer.alloc(0) }));
    await assert.rejects(kit.manager.copyArtifactToClipboard("/tmp/t3/dev/browser-artifacts/b.png"), (error: unknown) => (error as { _tag?: string })._tag === "PreviewArtifactImageLoadError");
  });

  for (const [width, height, factor, fullPage] of [[1440, 900, 1, false], [390, 844, 2, false], [900, 600, 1, true]] as const) {
    it(`captures requested pixels from a 1280x800 guest at ${width}x${height}@${factor}, fullPage=${fullPage}`, async () => {
      const kit = makeManager();
      const documentHeight = 1900;
      const clipHeight = fullPage ? documentHeight : height;
      const cdp = makeFakeCdp({
        frames: [TOP_FRAME],
        layoutMetrics: {
          cssContentSize: { x: 0, y: 0, width, height: documentHeight },
          cssVisualViewport: { pageX: 0, pageY: 0, clientWidth: width, clientHeight: height, scale: 1 },
          cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: width, clientHeight: height },
        },
        captureScreenshot: () => ({ data: makePngHeader(width * factor, clipHeight * factor).toString("base64") }),
      });
      const guest = makeCaptureGuest({ cdp, capturePage: async () => pngImage(makePngHeader(1280, 800)) });
      kit.setFromId(() => guest.wc);
      await register(kit, "tab_emulated", guest);
      const shot = await kit.manager.screencast.captureRedactedPng("tab_emulated", {
        viewport: { width, height, deviceScaleFactor: factor, isMobile: factor === 2 }, fullPage,
      });
      assert.deepEqual([shot.width, shot.height, shot.dpr], [width * factor, clipHeight * factor, factor]);
      const capture = cdp.commands.find((c) => c.method === "Page.captureScreenshot");
      assert.deepEqual(capture?.params["clip"], { x: 0, y: 0, width, height: clipHeight, scale: 1 });
      assert.equal(capture?.params["captureBeyondViewport"], fullPage);
      assert.equal(guest.wc.capturePage.mock.callCount(), 0);
      assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup");
    });
  }

  it("resizes Retina 2x and >1280px automation captures via captureRedactedPng while reporting CSS viewport size", async () => {
    const resizableImage = (pxW: number, pxH: number, dipW: number, dipH: number) => ({
      toPNG: () => makePngHeader(pxW, pxH),
      getSize: () => ({ width: dipW, height: dipH }),
      resize: ({ width, height }: { width?: number; height?: number }) => {
        const w = width ?? dipW;
        const h = height ?? dipH;
        return { toPNG: () => makePngHeader(w, h), getSize: () => ({ width: w, height: h }) };
      },
    });
    const kit = makeManager();
    let currentImage = resizableImage(800, 536, 400, 268);
    const guest = makeCaptureGuest({ capturePage: async () => currentImage });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_retina", guest);

    // 2x Retina 800x536 (400x268 CSS) resizes to 400x268 CSS pixels
    const retinaShot = await kit.manager.screencast.captureRedactedPng("tab_retina");
    assert.deepEqual(
      { width: retinaShot.width, height: retinaShot.height, cssWidth: retinaShot.cssWidth, cssHeight: retinaShot.cssHeight },
      { width: 400, height: 268, cssWidth: 400, cssHeight: 268 },
    );

    // Wide 1920x1080 CSS (3840x2160 Retina) caps at 1280x720 while preserving cssWidth/cssHeight = 1920x1080
    currentImage = resizableImage(3840, 2160, 1920, 1080);
    const wideShot = await kit.manager.screencast.captureRedactedPng("tab_retina");
    assert.deepEqual(
      { width: wideShot.width, height: wideShot.height, cssWidth: wideShot.cssWidth, cssHeight: wideShot.cssHeight },
      { width: 1280, height: 720, cssWidth: 1920, cssHeight: 1080 },
    );
  });

  it("resizes before encoding and avoids PNG encoding for JPEG", async () => {
    const calls: string[] = [];
    const makeImage = (width: number, height: number): any => ({
      isEmpty: () => (calls.push("empty"), false),
      getSize: () => (calls.push("size"), { width, height }),
      resize: ({ width: w, height: h }: { width: number; height: number }) => {
        calls.push("resize");
        return makeImage(w, h);
      },
      toPNG: () => (calls.push("png"), Buffer.from("png")),
      toJPEG: () => (calls.push("jpeg"), Buffer.from("jpeg")),
    });
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => makeImage(2000, 1000) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_encoding", guest);
    await kit.manager.screencast.captureRedactedPng("tab_encoding");
    assert.equal(calls.filter((call) => call === "png").length, 1);
    assert.ok(calls.includes("empty") && calls.includes("size"));
    assert.ok(calls.indexOf("resize") < calls.indexOf("png"));
    calls.length = 0;
    await kit.manager.screencast.captureRedactedPng("tab_encoding", { format: "jpeg" });
    assert.equal(calls.filter((call) => call === "png").length, 0);
    assert.equal(calls.filter((call) => call === "jpeg").length, 1);
    assert.ok(calls.indexOf("resize") < calls.indexOf("jpeg"));
  });

  it("uses the encoded image representation size for Retina JPEG resizing", async () => {
    const calls: string[] = [];
    const image = (width: number, height: number, retina: boolean): any => ({
      isEmpty: () => false,
      getSize: (scale?: number) => {
        calls.push(`size:${scale ?? "default"}`);
        return scale === 1 && retina ? { width: width * 2, height: height * 2 } : { width, height };
      },
      resize: ({ width: w, height: h }: { width: number; height: number }) => {
        calls.push(`resize:${w}x${h}`);
        return image(w, h, false);
      },
      toPNG: () => (calls.push("png"), Buffer.from("png")),
      toJPEG: () => (calls.push("jpeg"), Buffer.from("jpeg")),
    });
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => image(400, 268, true) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_retina_jpeg", guest);
    const shot = await kit.manager.screencast.captureRedactedPng("tab_retina_jpeg", { format: "jpeg" });
    assert.ok(calls.includes("size:1"));
    assert.ok(calls.includes("resize:400x268"));
    assert.deepEqual([shot.width, shot.height, shot.cssWidth, shot.cssHeight], [400, 268, 400, 268]);
    assert.equal(calls.filter((call) => call === "png").length, 0);
    assert.equal(calls.filter((call) => call === "jpeg").length, 1);
  });

  it("flips TabStore capturing true during frame capture and resets false on completion and error", async () => {
    const kit = makeManager();
    const seenCapturing: boolean[] = [];
    const latestCapturing = new Map<string, boolean>();
    kit.manager.subscribeStateChanges((tabId, state) => {
      latestCapturing.set(tabId, state.capturing);
      if (tabId === "tab_cap_flag") seenCapturing.push(state.capturing);
    });
    const guest = makeCaptureGuest({
      capturePage: async () => {
        // While capturePage runs, capturing MUST be true so HostedBrowserWebview composites offscreen guests.
        assert.equal(latestCapturing.get("tab_cap_flag"), true);
        return pngImage(Buffer.from("png"));
      },
    });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_cap_flag", guest);
    seenCapturing.length = 0;

    await kit.manager.screencast.captureRedactedPng("tab_cap_flag");
    assert.equal(latestCapturing.get("tab_cap_flag"), false);
    assert.deepEqual(seenCapturing, [true, false]);

    // Also resets to false when capture fails completely.
    seenCapturing.length = 0;
    const failGuest = makeCaptureGuest({
      id: 43,
      capturePage: async () => {
        throw new Error("Current display surface not available for capture");
      },
    });
    kit.setFromId(() => failGuest.wc);
    await register(kit, "tab_cap_fail", failGuest);
    await assert.rejects(kit.manager.screencast.captureRedactedPng("tab_cap_fail"));
    assert.equal(latestCapturing.get("tab_cap_fail"), false);
  });

  it("crops by region and encodes JPEG with SOF dimensions in captureRedactedPng (S2-08)", async () => {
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
    const croppedRects: Array<{ x: number; y: number; width: number; height: number }> = [];
    const jpegQualities: number[] = [];
    const croppable = (w: number, h: number) => ({
      toPNG: () => makePngHeader(w, h),
      toJPEG: (q: number) => {
        jpegQualities.push(q);
        return makeJpegHeader(w, h);
      },
      getSize: () => ({ width: w, height: h }),
      crop: (rect: { x: number; y: number; width: number; height: number }) => {
        croppedRects.push(rect);
        return croppable(rect.width, rect.height);
      },
    });
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => croppable(800, 600) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_crop", guest);

    const shot = await kit.manager.screencast.captureRedactedPng("tab_crop", {
      region: { x: 15, y: 25, width: 300, height: 150 },
      format: "jpeg",
      quality: 72,
    });
    assert.deepEqual(croppedRects, [{ x: 15, y: 25, width: 300, height: 150 }]);
    assert.deepEqual(jpegQualities, [72]);
    assert.equal(shot.mimeType, "image/jpeg");
    assert.equal(shot.width, 300);
    assert.equal(shot.height, 150);
    assert.equal(shot.cssWidth, 300);
    assert.equal(shot.cssHeight, 150);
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

  it("iteratively downscales oversized automation PNGs to fit budget while preserving CSS viewport dimensions", async () => {
    const makeOversizedPng = (width: number, height: number, bytes: number): Buffer => {
      const buf = Buffer.alloc(Math.max(33, bytes));
      Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
      buf.writeUInt32BE(13, 8);
      buf.write("IHDR", 12, "ascii");
      buf.writeUInt32BE(width, 16);
      buf.writeUInt32BE(height, 20);
      return buf;
    };
    const resizedWidths: number[] = [];
    const makeResizable = (w: number, h: number) => ({
      toPNG: () => makeOversizedPng(w, h, w >= 1200 ? 3 * 1024 * 1024 : 512 * 1024),
      getSize: () => ({ width: w, height: h }),
      resize: ({ width, height }: { width?: number; height?: number }) => {
        const nextW = width ?? w;
        const nextH = height ?? h;
        resizedWidths.push(nextW);
        return makeResizable(nextW, nextH);
      },
    });
    const kit = makeManager();
    const guest = makeCaptureGuest({ capturePage: async () => makeResizable(1280, 720) });
    kit.setFromId(() => guest.wc);
    await register(kit, "tab_oversized", guest);

    const shot = await kit.manager.screencast.captureRedactedPng("tab_oversized");
    assert.ok(shot.png.byteLength <= 2 * 1024 * 1024, `expected <= 2 MiB, got ${shot.png.byteLength}`);
    assert.ok(shot.width < 1280, `expected downscaled width < 1280, got ${shot.width}`);
    assert.equal(shot.cssWidth, 1280);
    assert.equal(shot.cssHeight, 720);
    assert.ok(resizedWidths.length >= 1);
  });

  it("logs diagnostics and maps unrecoverable capturePage failures to capture_surface_unavailable via Manager automation", async () => {
    const kit = makeManager();
    const guest = makeCaptureGuest({
      id: 45,
      capturePage: async () => {
        throw new Error("Current display surface not available for capture");
      },
    });
    kit.setFromId(() => guest.wc);
    const port = kit.manager.automation.portFor("goat2-local:thread-diag");
    kit.manager.subscribeAgentTabRequests((req) => {
      if (req.action === "open") {
        const runtimeTabId = runtimeTabIdFor(req.threadKey, req.tabId);
        if (!runtimeTabId) return;
        void (async () => {
          await kit.manager.createTab(runtimeTabId);
          await kit.manager.registerWebview(runtimeTabId, guest.wc.id);
        })();
      }
    });
    const opened = await port.openAgentTab({ requestId: `${port.epoch}.c:1`, url: "https://example.com" });
    assert.ok("tabId" in opened, "expected opened tab ref");
    await flush();
    const res = await port.capturePng(opened);
    assert.equal("kind" in res && res.kind, "refused");
    if ("kind" in res) {
      assert.equal(res.reason, "capture_surface_unavailable");
    }
    assert.ok(
      kit.logs.some((line) => line.includes("Preview automation screenshot failed") && line.includes("captureScreenshot.capturePage")),
      `expected diagnostic log, got: ${JSON.stringify(kit.logs)}`,
    );
    port.dispose();
  });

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
    const autoPort = manager.automation.portFor("goat2-local:thread-hang");
    let openedRuntimeId: string | undefined;
    manager.subscribeAgentTabRequests((req) => {
      if (req.action === "open") {
        const runtimeTabId = runtimeTabIdFor(req.threadKey, req.tabId);
        if (!runtimeTabId) return;
        openedRuntimeId = runtimeTabId;
        void (async () => {
          await manager.createTab(runtimeTabId);
          await manager.registerWebview(runtimeTabId, guest.wc.id);
        })();
      }
    });
    const opened = await autoPort.openAgentTab({ requestId: `${autoPort.epoch}.c:1`, url: "https://example.com" });
    assert.ok("tabId" in opened, "expected opened tab ref");
    await flush();

    const res = await autoPort.capturePng(opened);
    assert.equal("kind" in res && res.kind, "refused");
    if ("kind" in res) {
      assert.equal(res.reason, "capture_timeout");
    }
    assert.ok(openedRuntimeId, "expected runtimeTabId");
    assert.equal(latestCapturing.get(openedRuntimeId), false, "capturing must reset false after hung fallback timeout");
    assert.equal(cdp.helperCalls.at(-1)?.method, "cleanup", "redaction masks must be cleaned up after hung fallback timeout");
    assert.ok(logs.some((line) => line.includes("Preview CDP screenshot fallback failed")));
    autoPort.dispose();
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

    // Layer 1 + 2: Ad iframe navigates on attempt 1 AND keeps navigating on attempt 2 ->
    // attempt 2 keeps ownerShown=false (opaque parent mask, zero pixel leak) and screenshot succeeds!
    const logs1: string[] = [];
    const cdp1 = makeFakeCdp({ frames: [TOP_FRAME, adFrame] });
    let captureCount1 = 0;
    const guest1 = makeCaptureGuest({
      id: 91,
      cdp: cdp1,
      capturePage: async () => {
        captureCount1 += 1;
        // Emit navigation on every real capture pass (warmup + attempt 1 + attempt 2)
        cdp1.emit("Page.frameNavigated", { frame: { id: adFrame.frameId } });
        return pngImage(Buffer.from("redacted-png"));
      },
    });
    const manager1 = createPreviewManager(makeFastPort(logs1, () => guest1.wc), { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
    const autoPort1 = manager1.automation.portFor("goat2-local:thread-brn1-ok");
    manager1.subscribeAgentTabRequests((req) => {
      if (req.action === "open") {
        const rt = runtimeTabIdFor(req.threadKey, req.tabId);
        if (!rt) return;
        void (async () => {
          await manager1.createTab(rt);
          await manager1.registerWebview(rt, guest1.wc.id);
        })();
      }
    });
    const opened1 = await autoPort1.openAgentTab({ requestId: `${autoPort1.epoch}.c:1`, url: "https://www.naver.com" });
    assert.ok("tabId" in opened1);
    await flush();
    const shot1 = await autoPort1.capturePng(opened1);
    assert.ok(!("kind" in shot1), `expected screenshot success after settle+mask retry, got ${JSON.stringify(shot1)}`);
    assert.equal(cdp1.nodeCalls.filter((c) => c.method === "showOwner").length, 1, "attempt 2 must keep churning ad subframe owner hidden");
    assert.ok(captureCount1 >= 2, "expected settle retry after subframe navigation");
    autoPort1.dispose();

    // Layer 3a: Top-frame navigation stays strictly fail-closed as transient_frame_navigation (not redaction_refused).
    const logs2: string[] = [];
    const cdp2 = makeFakeCdp({ frames: [TOP_FRAME] });
    const guest2 = makeCaptureGuest({
      id: 92,
      cdp: cdp2,
      capturePage: async () => {
        cdp2.emit("Page.frameNavigated", { frame: { id: TOP_FRAME.frameId } });
        return pngImage(Buffer.from("leaked-top-nav"));
      },
    });
    const manager2 = createPreviewManager(makeFastPort(logs2, () => guest2.wc), { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
    const autoPort2 = manager2.automation.portFor("goat2-local:thread-brn1-top");
    manager2.subscribeAgentTabRequests((req) => {
      if (req.action === "open") {
        const rt = runtimeTabIdFor(req.threadKey, req.tabId);
        if (!rt) return;
        void (async () => {
          await manager2.createTab(rt);
          await manager2.registerWebview(rt, guest2.wc.id);
        })();
      }
    });
    const opened2 = await autoPort2.openAgentTab({ requestId: `${autoPort2.epoch}.c:1`, url: "https://www.naver.com" });
    assert.ok("tabId" in opened2);
    await flush();
    const shot2 = await autoPort2.capturePng(opened2);
    assert.equal("kind" in shot2 && shot2.kind, "refused");
    if ("kind" in shot2) {
      assert.equal(shot2.reason, "transient_frame_navigation");
    }
    autoPort2.dispose();
  });
});
