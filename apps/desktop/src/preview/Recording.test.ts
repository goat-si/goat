// Ports of GOAT v1 apps/desktop/src/preview/Manager.test.ts @ 916b5ccc1b2 recording cases (v1 line in brackets) on
// node:test, plus the GOAT 2 recording rules of plan 2b: the page is masked and verified before the stream is armed,
// refused without a control session, the masks come off only after the frame capture stopped, pointer input and the
// private flag reach the app page.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { normalizeCaptureFailure } from "./captureErrors.ts";
import { createPreviewManager } from "./Manager.ts";
import { RECORDING_ARM_GRACE_MS } from "./Recording.ts";
import { RECORDING_VERIFY_INTERVAL_MS } from "./RecordingRedaction.ts";
import { makeArtifactPort, makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { calls, flush, makeTestPort } from "../test-fixtures/previewTestkit.ts";

const makeHost = () => {
  let handler: ((request: { frame: unknown }, callback: (value: { video?: unknown }) => void) => void) | undefined;
  const host = {
    id: 7,
    mainFrame: { frameTreeNodeId: 7 },
    isDestroyed: () => false,
    send: mock.fn(),
    focus: mock.fn(),
    setBackgroundThrottling: mock.fn((_enabled: boolean) => undefined),
    session: { setDisplayMediaRequestHandler: mock.fn((next: typeof handler) => (handler = next)) },
    executeJavaScript: mock.fn(async (_code: string, _userGesture?: boolean): Promise<unknown> => true),
  };
  return {
    host,
    /** v1 host.displayMediaHandler()?.({ frame }, callback): the grant the requesting frame gets. */
    grant: (frame: unknown = host.mainFrame) => {
      const grants: Array<{ video?: unknown }> = [];
      handler?.({ frame }, (value) => grants.push(value));
      return grants[0];
    },
  };
};

const makeKit = () => {
  const kit = makeTestPort();
  const graceHandles: unknown[] = [];
  const clearedHandles: unknown[] = [];
  const setTimer = kit.port.setTimeout;
  const clearTimer = kit.port.clearTimeout;
  Object.assign(kit.port, {
    setTimeout: (callback: () => void, delay: number) => {
      const handle = setTimer(callback, delay);
      if (delay === RECORDING_ARM_GRACE_MS) graceHandles.push(handle);
      return handle;
    },
    clearTimeout: (handle: unknown) => { clearedHandles.push(handle); clearTimer(handle); },
  });
  const artifacts = makeArtifactPort();
  const manager = createPreviewManager(kit.port, { artifacts });
  const guests = new Map<number, ReturnType<typeof makeCaptureGuest>>();
  kit.setFromId((id) => guests.get(id)?.wc ?? null);
  const { host, grant } = makeHost();
  const register = async (tabId: string, id: number, options?: { readonly cdp?: ReturnType<typeof makeFakeCdp>; readonly devTools?: boolean }) => {
    const guest = makeCaptureGuest({
      id,
      capturePage: async () => pngImage(Buffer.from("warm")),
      host,
      ...(options?.cdp === undefined ? {} : { cdp: options.cdp }),
    });
    if (options?.devTools) Object.assign(guest.wc, { isDevToolsOpened: () => true });
    guests.set(id, guest);
    await manager.createTab(tabId);
    await manager.registerWebview(tabId, id);
    await flush();
    return guest;
  };
  return { ...kit, manager, artifacts, host, grant, register, graceHandles, clearedHandles };
};

const cursorSends = (guest: ReturnType<typeof makeCaptureGuest>) =>
  calls(guest.wc.send).filter(([channel]) => channel === "preview:recording-cursor").map((call) => call[1]);
const helperMethods = (guest: ReturnType<typeof makeCaptureGuest>) => guest.cdp.helperCalls.map((call) => call.method);

describe("PreviewManager recordings", () => {
  it("clears the grace timer when an arm is replaced or stopped", async () => {
    const kit = makeKit();
    const a = await kit.register("tab_a", 41);
    await kit.register("tab_b", 42);
    await kit.manager.startRecording("tab_a");
    Object.assign(a.wc, { isDestroyed: () => true });
    await kit.manager.startRecording("tab_b");
    assert.ok(kit.clearedHandles.includes(kit.graceHandles[0]));
    await kit.manager.stopRecording("tab_b");
    assert.ok(kit.clearedHandles.includes(kit.graceHandles[1]));
  });
  // v1 :1727 and :1799.
  it("grants each recording its own tab frame, and only to the host frame that armed it", async () => {
    const kit = makeKit();
    await kit.register("tab_a", 41);
    await kit.register("tab_b", 42);
    await kit.manager.startRecording("tab_a");
    assert.deepEqual(calls(kit.host.executeJavaScript).at(-1), [
      'globalThis["__goat2DesktopPreviewRecordingCapture"]?.("tab_a") === true',
      true,
    ]);
    assert.deepEqual(kit.grant({ frameTreeNodeId: 999 }), {});
    assert.deepEqual(kit.grant(), { video: { routingId: 41 } });
    assert.deepEqual(kit.grant(), {}, "a grant is claimed once");
    await kit.manager.startRecording("tab_b");
    assert.deepEqual(kit.grant(), { video: { routingId: 42 } });
    assert.equal(kit.host.session.setDisplayMediaRequestHandler.mock.callCount(), 1);
    await kit.manager.stopRecording("tab_a");
    await kit.manager.stopRecording("tab_b");
    assert.deepEqual(kit.manager.screencast.activeTabs(), []);
  });

  // v1 armPendingRecording :2980-3023.
  it("refuses another tab's arm within the grace period and allows it after", async () => {
    const kit = makeKit();
    await kit.register("tab_a", 41);
    const b = await kit.register("tab_b", 42);
    await kit.manager.startRecording("tab_a");
    let refused: unknown;
    await assert.rejects(kit.manager.startRecording("tab_b"), (error: unknown) => {
      refused = error;
      return (error as { _tag?: string; armedTabId?: string })._tag === "PreviewRecordingArmConflictError" && (error as { armedTabId: string }).armedTabId === "tab_a";
    });
    assert.deepEqual(normalizeCaptureFailure(refused as Error, "recording-start"), {
      _tag: "PreviewCaptureFailure",
      reason: "recording-conflict",
      stage: "recording-start",
    });
    // The refused start left nothing behind on its own tab.
    assert.deepEqual(kit.manager.screencast.activeTabs(), ["tab_a"]);
    assert.deepEqual(kit.manager.recording.maskedTabs(), ["tab_a"]);
    assert.equal(helperMethods(b).at(-1), "cleanup");
    kit.clock.advance(RECORDING_ARM_GRACE_MS);
    await flush();
    await kit.manager.startRecording("tab_b");
    assert.deepEqual(kit.grant(), { video: { routingId: 42 } });
    await kit.manager.stopRecording("tab_a");
    await kit.manager.stopRecording("tab_b");
  });

  // v1 :1817.
  it("reclaims the arm slot from a destroyed webContents", async () => {
    const kit = makeKit();
    const a = await kit.register("tab_a", 41);
    await kit.register("tab_b", 42);
    await kit.manager.startRecording("tab_a");
    Object.assign(a.wc, { isDestroyed: () => true });
    await kit.manager.startRecording("tab_b");
    assert.deepEqual(kit.grant(), { video: { routingId: 42 } });
    await kit.manager.stopRecording("tab_b");
  });

  // v1 stopRecording :3124-3133.
  it("clears the arm under the tab lock and takes the masks off only after the frame capture stopped", async () => {
    const kit = makeKit();
    const guest = await kit.register("tab_a", 41);
    const capture = Promise.withResolvers<unknown>();
    kit.host.executeJavaScript.mock.mockImplementation(() => capture.promise);
    const cleanupSawCapture: boolean[] = [];
    const send = guest.cdp.debuggee.sendCommand;
    guest.wc.debugger.sendCommand = mock.fn(async (method: string, params?: Record<string, unknown>, sessionId?: string) => {
      if (method === "Runtime.evaluate" && String(params?.["expression"]).includes(".cleanup("))
        cleanupSawCapture.push(kit.manager.screencast.activeTabs().includes("tab_a"));
      return send(method, params, sessionId);
    }) as never;
    const start = kit.manager.startRecording("tab_a");
    while (kit.host.executeJavaScript.mock.callCount() === 0) await flush(5);
    const stop = kit.manager.stopRecording("tab_a");
    await flush();
    // The stop waits for the in-flight start, which armed already.
    assert.equal(kit.manager.recording.pendingTabId(), "tab_a");
    capture.resolve(true);
    await start;
    await stop;
    assert.equal(kit.manager.recording.pendingTabId(), null);
    assert.ok(kit.clearedHandles.includes(kit.graceHandles[0]), "stop clears its grace timeout");
    assert.deepEqual(kit.grant(), {});
    assert.deepEqual(kit.manager.screencast.activeTabs(), []);
    assert.deepEqual(cleanupSawCapture, [false]);
    assert.deepEqual(cursorSends(guest), [true, false]);
  });

  // v1 :229 and saveRecording :3135-3175.
  it("saves recordings exclusively (wx) with the MIME type's extension", async () => {
    const kit = makeKit();
    const first = await kit.manager.saveRecording("tab_a", "video/webm;codecs=vp9", new Uint8Array([1, 2, 3]));
    const second = await kit.manager.saveRecording("tab_b", "video/webm", new Uint8Array([4, 5, 6]));
    const third = await kit.manager.saveRecording("tab_c", "video/x-matroska;codecs=avc1", new Uint8Array([7]));
    assert.notEqual(first.path, second.path);
    assert.match(first.id, /^browser-recording-[a-z0-9]+-[0-9a-f]{8}$/u);
    assert.equal(first.path, `/tmp/t3/dev/browser-artifacts/${first.id}.webm`);
    assert.ok(third.path.endsWith(".matroska"));
    assert.deepEqual(calls(kit.artifacts.writeFile).map((call) => call[2]), [{ flag: "wx" }, { flag: "wx" }, { flag: "wx" }]);
    assert.deepEqual(
      { ...first, createdAt: "" },
      { id: first.id, tabId: "tab_a", path: first.path, mimeType: "video/webm;codecs=vp9", sizeBytes: 3, createdAt: "" },
    );
  });

  // v1 startRecording Effect.onError :3116-3121.
  it("cleans up a start whose capture request the app page declines", async () => {
    const kit = makeKit();
    const guest = await kit.register("tab_a", 41);
    kit.host.executeJavaScript.mock.mockImplementation(async () => false);
    let failure: unknown;
    await assert.rejects(kit.manager.startRecording("tab_a"), (error: unknown) => {
      failure = error;
      return (error as { _tag?: string })._tag === "PreviewRecordingCaptureUnavailableError";
    });
    assert.equal(normalizeCaptureFailure(failure as Error, "recording-start").reason, "capture-unavailable");
    assert.equal(kit.manager.recording.pendingTabId(), null);
    assert.ok(kit.clearedHandles.includes(kit.graceHandles[0]), "failed start clears its grace timeout");
    assert.deepEqual(kit.manager.screencast.activeTabs(), []);
    assert.deepEqual(kit.manager.recording.maskedTabs(), []);
    assert.equal(helperMethods(guest).at(-1), "cleanup");
    assert.deepEqual(cursorSends(guest), [true, false]);
    assert.deepEqual(kit.grant(), {});
  });

  it("refuses to record a page it cannot mask, before any stream is armed", async () => {
    const kit = makeKit();
    await kit.register("tab_a", 41, { devTools: true });
    let failure: unknown;
    await assert.rejects(kit.manager.startRecording("tab_a"), (error: unknown) => {
      failure = error;
      return (error as { reason?: string }).reason === "no-control-session";
    });
    assert.deepEqual(normalizeCaptureFailure(failure as Error, "recording-start"), {
      _tag: "PreviewCaptureFailure",
      reason: "redaction-refused",
      stage: "recording-start",
    });
    assert.equal(kit.host.session.setDisplayMediaRequestHandler.mock.callCount(), 0);
    assert.equal(kit.host.executeJavaScript.mock.callCount(), 0);
    assert.deepEqual(kit.manager.screencast.activeTabs(), []);
  });

  it("refuses to record when the page's mask does not hold, before any stream is armed", async () => {
    const kit = makeKit();
    await kit.register("tab_a", 41, { cdp: makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [{ ok: false, forced: 1, failures: 1 }] }] }) });
    await assert.rejects(kit.manager.startRecording("tab_a"), (error: unknown) => (error as { reason?: string }).reason === "verification-mismatch");
    assert.equal(kit.host.executeJavaScript.mock.callCount(), 0);
    assert.equal(kit.manager.recording.pendingTabId(), null);
  });

  // v1 :1476 (stopAllRecordings on window close, :567-575 / :1478-1486).
  it("stops every recording, drops the arm and the masks when the main window closes", async () => {
    const kit = makeKit();
    await kit.register("tab_a", 41);
    await kit.register("tab_b", 42);
    let close: (() => void) | undefined;
    kit.manager.setMainWindow({
      isDestroyed: () => false,
      once: (event: string, listener: () => void) => {
        if (event === "closed") close = listener;
      },
      webContents: kit.host,
    } as never);
    await kit.manager.startRecording("tab_a");
    assert.equal(kit.manager.recording.pendingTabId(), "tab_a");
    close?.();
    await assert.rejects(kit.manager.startRecording("tab_b"), (error: unknown) => (error as { _tag?: string })._tag === "PreviewMainWindowClosedError");
    await flush(300);
    assert.equal(kit.manager.recording.pendingTabId(), null);
    assert.ok(kit.clearedHandles.includes(kit.graceHandles[0]), "stopAll clears its grace timeout");
    assert.deepEqual(kit.manager.screencast.activeTabs(), []);
    assert.deepEqual(kit.manager.recording.maskedTabs(), []);
    assert.deepEqual(kit.grant(), {});
  });

  // v1 :1940 (recording input gating), adapted: GOAT 2 forwards pointer moves (video px) and presses, no key labels.
  it("forwards the guest's pointer only while its tab records, and the private flag", async () => {
    const kit = makeKit();
    const guest = await kit.register("tab_a", 41);
    const received: unknown[] = [];
    const privateFlags: unknown[] = [];
    kit.manager.subscribeRecordingInputs(() => {
      throw new Error("renderer unavailable");
    });
    kit.manager.subscribeRecordingInputs((event) => received.push(event));
    kit.manager.subscribeRecordingPrivate((event) => privateFlags.push(event));
    const listener = calls(guest.wc.ipc.on).find(([channel]) => channel === "preview:recording-input")?.[1] as (event: unknown, input: unknown) => void;
    const move = { type: "pointer-move", x: 200, y: 100 };
    const press = { type: "pointer", phase: "down", x: 100, y: 50, width: 800, height: 600 };
    listener(null, move);
    assert.deepEqual(received, []);
    await kit.manager.startRecording("tab_a");
    listener(null, move);
    listener(null, press);
    listener(null, { type: "key", label: "⌘C", held: true, width: 800 });
    listener(null, { type: "pointer-move", x: Number.NaN, y: 1 });
    listener(null, { ...press, width: 0 });
    assert.deepEqual(received, [
      { tabId: "tab_a", input: move },
      { tabId: "tab_a", input: press },
    ]);
    // dom-ready (a new document) gets the recording flag again (v1 restoreRecordingCursor).
    const domReady = calls(guest.wc.on).find(([event]) => event === "dom-ready")?.[1] as () => void;
    domReady();
    assert.deepEqual(cursorSends(guest), [true, true]);
    // A mask that stops holding makes the recording private until it holds again.
    guest.cdp.setVerify("top", [{ ok: false, forced: 1, failures: 1 }]);
    kit.clock.advance(RECORDING_VERIFY_INTERVAL_MS);
    await flush(300);
    guest.cdp.setVerify("top", [{ ok: true, forced: 0, failures: 0 }]);
    kit.clock.advance(RECORDING_VERIFY_INTERVAL_MS);
    await flush(300);
    assert.deepEqual(privateFlags, [
      { tabId: "tab_a", private: true },
      { tabId: "tab_a", private: false },
    ]);
    await kit.manager.stopRecording("tab_a");
    listener(null, move);
    assert.equal(received.length, 2);
    assert.ok(kit.logs.some((line) => line.includes("eventKind=recording-input")));
  });
});
