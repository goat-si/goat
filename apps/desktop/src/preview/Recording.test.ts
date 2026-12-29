// Security, lifecycle & cleanup guards for PreviewManager recordings: arm isolation, wx save, fail-closed masking, window-close cleanup.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { createPreviewManager } from "./Manager.ts";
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
    grant: (frame: unknown = host.mainFrame) => {
      const grants: Array<{ video?: unknown }> = [];
      handler?.({ frame }, (value) => grants.push(value));
      return grants[0];
    },
  };
};

const makeKit = () => {
  const kit = makeTestPort();
  const artifacts = makeArtifactPort();
  const manager = createPreviewManager(kit.port, { artifacts });
  const guests = new Map<number, ReturnType<typeof makeCaptureGuest>>();
  kit.setFromId((id) => guests.get(id)?.wc ?? null);
  const { host, grant } = makeHost();
  const register = async (tabId: string, id: number, options?: { readonly cdp?: ReturnType<typeof makeFakeCdp>; readonly devTools?: boolean }) => {
    const guest = makeCaptureGuest({ id, capturePage: async () => pngImage(Buffer.from("warm")), host, ...(options?.cdp === undefined ? {} : { cdp: options.cdp }) });
    if (options?.devTools) Object.assign(guest.wc, { isDevToolsOpened: () => true });
    guests.set(id, guest);
    await manager.createTab(tabId);
    await manager.registerWebview(tabId, id);
    await flush();
    return guest;
  };
  return { ...kit, manager, artifacts, host, grant, register };
};

describe("PreviewManager recordings security & cleanup", () => {
  it("grants each recording strictly to the arming host frame once and removes masks only after frame capture stops", async () => {
    const kit = makeKit();
    const guest = await kit.register("tab_a", 41);
    const cleanupSawCapture: boolean[] = [];
    const send = guest.cdp.debuggee.sendCommand;
    guest.wc.debugger.sendCommand = mock.fn(async (method: string, params?: Record<string, unknown>, sessionId?: string) => {
      if (method === "Runtime.evaluate" && String(params?.["expression"]).includes(".cleanup("))
        cleanupSawCapture.push(kit.manager.screencast.activeTabs().includes("tab_a"));
      return send(method, params, sessionId);
    }) as never;

    await kit.manager.startRecording("tab_a");
    assert.deepEqual(kit.grant({ frameTreeNodeId: 999 }), {});
    assert.deepEqual(kit.grant(), { video: { routingId: 41 } });
    assert.deepEqual(kit.grant(), {}, "a grant is claimed once");
    await kit.manager.stopRecording("tab_a");
    assert.deepEqual(cleanupSawCapture, [false]);
  });

  it("refuses to record without a control session or when mask verification fails, before arming any stream", async () => {
    const kit = makeKit();
    await kit.register("tab_dt", 41, { devTools: true });
    await assert.rejects(kit.manager.startRecording("tab_dt"), (e: unknown) => (e as { reason?: string }).reason === "no-control-session");
    assert.equal(kit.host.executeJavaScript.mock.callCount(), 0);

    await kit.register("tab_fail", 42, { cdp: makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [{ ok: false, forced: 1, failures: 1 }] }] }) });
    await assert.rejects(kit.manager.startRecording("tab_fail"), (e: unknown) => (e as { reason?: string }).reason === "verification-mismatch");
    assert.equal(kit.host.executeJavaScript.mock.callCount(), 0);
    assert.equal(kit.manager.recording.pendingTabId(), null);
  });

  it("saves recordings exclusively with wx flag and stops every recording/mask when the main window closes", async () => {
    const kit = makeKit();
    const saved = await kit.manager.saveRecording("tab_a", "video/webm;codecs=vp9", new Uint8Array([1, 2, 3]));
    assert.ok(saved.path.endsWith(".webm"));
    assert.deepEqual(calls(kit.artifacts.writeFile).map((call) => call[2]), [{ flag: "wx" }]);

    await kit.register("tab_a", 41);
    await kit.register("tab_b", 42);
    let close: (() => void) | undefined;
    kit.manager.setMainWindow({ isDestroyed: () => false, once: (event: string, fn: () => void) => { if (event === "closed") close = fn; }, webContents: kit.host } as never);
    await kit.manager.startRecording("tab_a");
    close?.();
    await assert.rejects(kit.manager.startRecording("tab_b"), (e: unknown) => (e as { _tag?: string })._tag === "PreviewMainWindowClosedError");
    await flush(300);
    assert.equal(kit.manager.recording.pendingTabId(), null);
    assert.deepEqual(kit.manager.screencast.activeTabs(), []);
    assert.deepEqual(kit.manager.recording.maskedTabs(), []);
    assert.deepEqual(kit.grant(), {});
  });
});
