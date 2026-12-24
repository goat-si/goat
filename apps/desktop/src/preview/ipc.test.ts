// GOAT 2 tests for preview/ipc.ts: v1's sender rule (DesktopIpc.ts:98-126 @ 916b5ccc1b2) plus GOAT 2's app-origin
// check, v1's payload checks, and event forwarding.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  installPreviewEventForwarding,
  installPreviewIpc,
  type PreviewDownloadsIpcPort,
  type PreviewIpcEvent,
  type PreviewSessionsIpcPort,
} from "./ipc.ts";
import { resolvePartitionScope } from "./BrowserSession.ts";
import type { DesktopPreviewDownloadRecord } from "./previewContracts.ts";
import { calls, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const setup = (ports?: {
  readonly sessions?: PreviewSessionsIpcPort;
  readonly downloads?: PreviewDownloadsIpcPort;
  readonly onPersonNavigate?: () => void;
}) => {
  const { manager, setFromId } = makeTestManager();
  const mainFrame = { parent: null, url: "goat2-dev://app/" };
  const appContents = { isDestroyed: () => false, mainFrame };
  const window = { isDestroyed: () => false, webContents: appContents, once: () => undefined };
  manager.setMainWindow(window as never);
  const handlers = new Map<string, (event: PreviewIpcEvent, payload: unknown) => unknown>();
  const ipcMain = {
    handle: (channel: string, listener: (event: PreviewIpcEvent, payload: unknown) => unknown) => {
      handlers.set(channel, listener);
    },
    removeHandler: (channel: string) => {
      handlers.delete(channel);
    },
  };
  const uninstall = installPreviewIpc({
    ipcMain,
    manager,
    isTrustedAppFrame: (event) => event.senderFrame?.url.startsWith("goat2-dev://app") === true,
    sessions: ports?.sessions,
    downloads: ports?.downloads,
    onPersonNavigate: ports?.onPersonNavigate,
  });
  const invoke = (channel: string, payload: unknown, event: PreviewIpcEvent = { sender: appContents, senderFrame: mainFrame } as never) =>
    Promise.resolve().then(() => handlers.get(channel)!(event, payload));
  return { manager, setFromId, handlers, invoke, appContents, mainFrame, uninstall };
};

describe("preview ipc", () => {
  it("reports an address the person opened before the tab goes there, and nothing for a bad request", async () => {
    let opened = 0;
    const { manager, invoke } = setup({ onPersonNavigate: () => { opened += 1; } });
    await manager.createTab("tab");
    await invoke("desktop:preview-navigate", { tabId: "tab", url: "https://example.com/" });
    assert.equal(opened, 1);
    await assert.rejects(invoke("desktop:preview-navigate", { tabId: "tab", url: 7 }));
    await assert.rejects(invoke("desktop:preview-navigate", { url: "https://example.com/" }));
    assert.equal(opened, 1);
  });

  it("withholds guest config until the default session finishes installing its handlers", async () => {
    const started = Promise.withResolvers<void>();
    const ready = Promise.withResolvers<object>();
    const { invoke } = setup({
      sessions: {
        getSession: () => { started.resolve(); return ready.promise; },
        clearCookies: async () => undefined,
        clearCache: async () => undefined,
      },
    });
    const config = invoke("desktop:preview-get-config", { environmentId: "local" });
    await started.promise;
    const unavailable = new Error("session initialization failed");
    ready.reject(unavailable);
    await assert.rejects(config, (error) => error === unavailable);
  });

  it("answers only the manager window's top frame on the app origin", async () => {
    const { invoke, appContents, mainFrame } = setup();
    await invoke("desktop:preview-create-tab", { tabId: "tab_ok" });
    const refused = { _tag: "DesktopIpcSenderRefusedError" };
    const guest = { isDestroyed: () => false, mainFrame: {} };
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }, { sender: guest, senderFrame: guest.mainFrame } as never), {
      ...refused,
      reason: "untrusted-window",
    });
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }, { sender: appContents, senderFrame: { parent: mainFrame, url: "goat2-dev://app/" } } as never), {
      ...refused,
      reason: "not-top-frame",
    });
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }, { sender: appContents, senderFrame: null } as never), {
      ...refused,
      reason: "frame-detached",
    });
    Object.assign(mainFrame, { url: "https://evil.test/" });
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }), { ...refused, reason: "not-app-origin" });
  });

  it("checks payloads as v1's schemas did and returns the one browser partition", async () => {
    const { invoke, setFromId, appContents } = setup();
    const payloadError = { _tag: "PreviewIpcPayloadError" };
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: " padded " }), payloadError);
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t", zoomFactor: 0 }), payloadError);
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t", colorScheme: "sepia" }), payloadError);
    await assert.rejects(invoke("desktop:preview-register-webview", { tabId: "t", webContentsId: 1.5 }), payloadError);
    await assert.rejects(invoke("desktop:preview-set-audio-muted", { tabId: "t", audioMuted: "yes" }), payloadError);
    await assert.rejects(invoke("desktop:preview-set-forwarded-shortcuts", [{ command: "x", shortcut: { key: "a" } }]), payloadError);
    await assert.rejects(invoke("desktop:preview-get-config", {}), payloadError);
    assert.deepEqual(await invoke("desktop:preview-get-config", { environmentId: "local" }), {
      partition: "persist:goat2-browser",
      webPreferences: "contextIsolation=true,sandbox=true,nodeIntegration=false",
    });
    await invoke("desktop:preview-set-forwarded-shortcuts", [
      { command: "view.reopenClosed", shortcut: { key: "t", metaKey: false, ctrlKey: false, shiftKey: true, altKey: false, modKey: true } },
    ]);
    const guest = makeTestPreviewWebContents(42, appContents);
    const foreign = makeTestPreviewWebContents(43);
    setFromId((id) => (id === 42 ? guest : id === 43 ? foreign : null));
    await invoke("desktop:preview-create-tab", { tabId: "tab_1", zoomFactor: 1.3, colorScheme: undefined });
    // A guest that another page hosts is not this window's tab (v1 registerWebview :1635-1642).
    await assert.rejects(invoke("desktop:preview-register-webview", { tabId: "tab_1", webContentsId: 43 }), {
      _tag: "PreviewWebContentsNotFoundError",
    });
    await invoke("desktop:preview-register-webview", { tabId: "tab_1", webContentsId: 42, reportCaptureDraw: true });
    assert.deepEqual(calls(guest.setZoomFactor)[0], [1.25]);
    await invoke("desktop:preview-zoom-in", { tabId: "tab_1" });
    assert.deepEqual(calls(guest.setZoomFactor).at(-1), [1.5]);
    await assert.rejects(invoke("desktop:preview-go-back", { tabId: "missing" }), { _tag: "PreviewTabNotFoundError" });
  });

  // v1 ipc/methods/preview.ts:266-291,507-515 and contracts ipc.ts:1078-1082.
  it("answers a failed recording start with v1's encoded failure and checks the save payload", async () => {
    const { invoke } = setup();
    assert.deepEqual(await invoke("desktop:preview-recording-start", { tabId: "missing" }), {
      _tag: "PreviewCaptureFailure",
      reason: "renderer-unavailable",
      stage: "recording-start",
    });
    await invoke("desktop:preview-recording-stop", { tabId: "missing" });
    const payloadError = { _tag: "PreviewIpcPayloadError" };
    await assert.rejects(invoke("desktop:preview-recording-start", { tabId: "" }), payloadError);
    await assert.rejects(invoke("desktop:preview-recording-save", { tabId: "t", mimeType: " video/webm", data: new Uint8Array(1) }), payloadError);
    await assert.rejects(invoke("desktop:preview-recording-save", { tabId: "t", mimeType: "video/webm", data: [1, 2] }), payloadError);
    // No artifact directory in this manager: the save itself fails, after the payload passed.
    await assert.rejects(invoke("desktop:preview-recording-save", { tabId: "t", mimeType: "video/webm", data: new Uint8Array(1) }), {
      _tag: "PreviewOperationError",
      operation: "saveRecording",
    });
  });

  it("forwards state changes and open-link requests", async () => {
    const { manager, uninstall, handlers } = setup();
    const sent: unknown[][] = [];
    const stop = installPreviewEventForwarding(manager, (...args) => sent.push(args));
    const state = await manager.createTab("tab_events");
    assert.deepEqual(sent, [["desktop:preview-state-change", "tab_events", state]]);
    stop();
    await manager.closeTab("tab_events");
    assert.equal(sent.length, 1);
    uninstall();
    assert.equal(handlers.size, 0);
  });

  it("validates find-in-page IPC payloads and forwards found-in-page results", async () => {
    const { manager, invoke, setFromId, appContents } = setup();
    const payloadError = { _tag: "PreviewIpcPayloadError" };
    await assert.rejects(
      invoke("desktop:preview-find-in-page", { tabId: "tab_1", text: "", forward: true, newSession: true }),
      payloadError,
    );
    await assert.rejects(
      invoke("desktop:preview-find-in-page", { tabId: "tab_1", text: "a".repeat(201), forward: true, newSession: true }),
      payloadError,
    );
    await assert.rejects(
      invoke("desktop:preview-find-in-page", { tabId: "tab_1", text: "ok", forward: "yes", newSession: true }),
      payloadError,
    );
    await assert.rejects(
      invoke("desktop:preview-find-in-page", { tabId: "tab_1", text: "ok", forward: true, newSession: "no" }),
      payloadError,
    );
    await assert.rejects(invoke("desktop:preview-stop-find-in-page", { tabId: " " }), payloadError);

    const listeners = new Map<string, (...args: never[]) => void>();
    const findInPageCalls: unknown[][] = [];
    const stopCalls: unknown[][] = [];
    const guest = Object.assign(makeTestPreviewWebContents(44, appContents), {
      on: (event: string, listener: (...args: never[]) => void) => {
        listeners.set(event, listener);
      },
      findInPage: (...args: unknown[]) => {
        findInPageCalls.push(args);
        return 1;
      },
      stopFindInPage: (...args: unknown[]) => {
        stopCalls.push(args);
      },
    });
    setFromId((id) => (id === 44 ? guest : null));
    await invoke("desktop:preview-create-tab", { tabId: "tab_find" });
    await invoke("desktop:preview-register-webview", { tabId: "tab_find", webContentsId: 44 });

    const sent: unknown[][] = [];
    const stop = installPreviewEventForwarding(manager, (...args) => sent.push(args));

    await invoke("desktop:preview-find-in-page", { tabId: "tab_find", text: "hello", forward: true, newSession: true });
    assert.deepEqual(findInPageCalls, [["hello", { forward: true, findNext: true }]]);

    listeners.get("found-in-page")!({} as never, { activeMatchOrdinal: 1, matches: 3 } as never);
    assert.deepEqual(sent.at(-1), [
      "desktop:preview-find-result",
      { tabId: "tab_find", activeMatchOrdinal: 1, matches: 3 },
    ]);

    await invoke("desktop:preview-stop-find-in-page", { tabId: "tab_find" });
    assert.deepEqual(stopCalls, [["clearSelection"]]);
    stop();
  });

  it("handles multi-profile/incognito config, clearCookies/clearCache, and downloads IPC", async () => {
    const getSessionCalls: Array<{
      readonly environmentId: string;
      readonly profileId?: string | undefined;
      readonly incognito?: boolean | undefined;
    }> = [];
    const clearCookiesCalls: Array<ReadonlyArray<string> | undefined> = [];
    const clearCacheCalls: Array<ReadonlyArray<string> | undefined> = [];
    const downloadListeners = new Set<(record: DesktopPreviewDownloadRecord) => void>();
    const sampleDownload: DesktopPreviewDownloadRecord = {
      id: "dl_1",
      url: "https://localhost:3000/file.zip",
      filename: "file.zip",
      mimeType: "application/zip",
      savePath: "/tmp/file.zip",
      totalBytes: 128,
      receivedBytes: 64,
      state: "progressing",
      startedAt: 1_000,
      completedAt: null,
      webContentsId: 42,
    };
    const cancelledIds: Array<string> = [];

    const downloadsPort: PreviewDownloadsIpcPort = {
      listDownloads: () => [sampleDownload],
      cancelDownload: (id) => {
        cancelledIds.push(id);
        return id === "dl_1";
      },
      onUpdate: (listener) => {
        downloadListeners.add(listener);
        return () => downloadListeners.delete(listener);
      },
    };
    const sessionsPort: PreviewSessionsIpcPort = {
      getSession: async (input) => {
        getSessionCalls.push(input);
        return {};
      },
      clearCookies: async (partitions) => {
        clearCookiesCalls.push(partitions);
      },
      clearCache: async (partitions) => {
        clearCacheCalls.push(partitions);
      },
    };

    const { manager, invoke } = setup({
      sessions: sessionsPort,
      downloads: downloadsPort,
    });
    const payloadError = { _tag: "PreviewIpcPayloadError" };

    // getPreviewConfig: default, named profile, incognito, and validation.
    await assert.rejects(
      invoke("desktop:preview-get-config", { environmentId: "local", incognito: "yes" }),
      payloadError,
    );
    const workScope = resolvePartitionScope("local", "work");
    assert.deepEqual(await invoke("desktop:preview-get-config", { environmentId: "local", profileId: "work" }), {
      partition: workScope.partition,
      webPreferences: "contextIsolation=true,sandbox=true,nodeIntegration=false",
    });
    const incognitoScope = resolvePartitionScope("local", undefined, true);
    assert.deepEqual(await invoke("desktop:preview-get-config", { environmentId: "local", incognito: true }), {
      partition: incognitoScope.partition,
      webPreferences: "contextIsolation=true,sandbox=true,nodeIntegration=false",
      incognito: true,
    });
    assert.equal(getSessionCalls.length, 2);

    // clearCookies & clearCache: payload validation, global clear, and profile-targeted clear.
    await assert.rejects(invoke("desktop:preview-clear-cookies", "bad"), payloadError);
    await assert.rejects(invoke("desktop:preview-clear-cookies", { profileId: "work" }), payloadError);
    await assert.rejects(invoke("desktop:preview-clear-cookies", { incognito: true }), payloadError);
    await assert.rejects(invoke("desktop:preview-clear-cache", { environmentId: "  " }), payloadError);
    await assert.rejects(invoke("desktop:preview-clear-cache", { environmentId: "local", incognito: 1 }), payloadError);

    await invoke("desktop:preview-clear-cookies", undefined);
    await invoke("desktop:preview-clear-cookies", { environmentId: "local" });
    await invoke("desktop:preview-clear-cookies", { environmentId: "local", profileId: "work" });
    assert.deepEqual(clearCookiesCalls, [undefined, undefined, [workScope.partition]]);

    await invoke("desktop:preview-clear-cache", { environmentId: "local", incognito: true });
    assert.deepEqual(clearCacheCalls, [[incognitoScope.partition]]);

    // downloads list, cancel, and event forwarding.
    await assert.rejects(invoke("desktop:preview-downloads-list", { extra: true }), payloadError);
    assert.deepEqual(await invoke("desktop:preview-downloads-list", undefined), [sampleDownload]);
    await assert.rejects(invoke("desktop:preview-download-cancel", { downloadId: " " }), payloadError);
    assert.equal(await invoke("desktop:preview-download-cancel", { downloadId: "dl_1" }), true);
    assert.equal(await invoke("desktop:preview-download-cancel", { downloadId: "dl_missing" }), false);
    assert.deepEqual(cancelledIds, ["dl_1", "dl_missing"]);

    const sent: unknown[][] = [];
    const stop = installPreviewEventForwarding(manager, (...args) => sent.push(args), {
      downloads: downloadsPort,
    });
    for (const listener of downloadListeners) listener(sampleDownload);
    assert.deepEqual(sent.at(-1), ["desktop:preview-download-update", sampleDownload]);
    stop();
    assert.equal(downloadListeners.size, 0);
  });

  it("wires setColorScheme IPC validation, state updates, and CDP Emulation.setEmulatedMedia (incl. system reset)", async () => {
    const { manager, invoke, setFromId, appContents } = setup();
    const payloadError = { _tag: "PreviewIpcPayloadError" };
    await assert.rejects(invoke("desktop:preview-set-color-scheme", { tabId: " ", colorScheme: "dark" }), payloadError);
    await assert.rejects(invoke("desktop:preview-set-color-scheme", { tabId: "tab_cs", colorScheme: "sepia" }), payloadError);
    await assert.rejects(invoke("desktop:preview-set-color-scheme", { tabId: "tab_cs" }), payloadError);

    const states: string[] = [];
    manager.subscribeStateChanges((tabId, state) => {
      if (tabId === "tab_cs") states.push(state.colorScheme);
    });
    const guest = makeTestPreviewWebContents(55, appContents);
    setFromId((id) => (id === 55 ? guest : null));

    await invoke("desktop:preview-create-tab", { tabId: "tab_cs" });
    // Pre-register update persists in store and applies on registerWebview.
    await invoke("desktop:preview-set-color-scheme", { tabId: "tab_cs", colorScheme: "dark" });
    await invoke("desktop:preview-register-webview", { tabId: "tab_cs", webContentsId: 55 });

    const mediaCalls = () =>
      calls(guest.debugger.sendCommand).filter((args) => args[0] === "Emulation.setEmulatedMedia");
    assert.deepEqual(mediaCalls(), [
      ["Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] }],
    ]);

    // No-op when unchanged.
    await invoke("desktop:preview-set-color-scheme", { tabId: "tab_cs", colorScheme: "dark" });
    assert.equal(mediaCalls().length, 1);

    // Live updates to light, then system reset ("" clears emulation override).
    await invoke("desktop:preview-set-color-scheme", { tabId: "tab_cs", colorScheme: "light" });
    await invoke("desktop:preview-set-color-scheme", { tabId: "tab_cs", colorScheme: "system" });
    assert.deepEqual(mediaCalls(), [
      ["Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] }],
      ["Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }] }],
      ["Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "" }] }],
    ]);
    assert.deepEqual(states.slice(-3), ["dark", "light", "system"]);
  });

  it("handles certTrust list, revoke, and revokeAll IPC channels with payload validation", async () => {
    const approvals = [
      {
        partition: "persist:goat2-browser",
        origin: "https://localhost:5173",
        fingerprint: "sha256/TESTCERT",
        error: "net::ERR_CERT_AUTHORITY_INVALID",
      },
    ];
    const revoked: Array<{ partition: string; origin: string; fingerprint: string }> = [];
    let revokeAllCalls = 0;
    const { invoke } = setup({
      sessions: {
        getSession: async () => ({}),
        clearCookies: async () => undefined,
        clearCache: async () => undefined,
        listCertificateApprovals: async () => approvals,
        revokeCertificateApproval: async (input) => {
          revoked.push(input);
          return true;
        },
        revokeAllCertificateApprovals: async () => {
          revokeAllCalls += 1;
        },
      },
    });
    const payloadError = { _tag: "PreviewIpcPayloadError" };

    await assert.rejects(invoke("desktop:preview-cert-trust-list", { extra: 1 }), payloadError);
    assert.deepEqual(await invoke("desktop:preview-cert-trust-list", undefined), approvals);

    await assert.rejects(invoke("desktop:preview-cert-trust-revoke", { partition: "" }), payloadError);
    assert.equal(
      await invoke("desktop:preview-cert-trust-revoke", {
        partition: "persist:goat2-browser",
        origin: "https://localhost:5173",
        fingerprint: "sha256/TESTCERT",
      }),
      true,
    );
    assert.equal(revoked.length, 1);

    await assert.rejects(invoke("desktop:preview-cert-trust-revoke-all", { extra: 1 }), payloadError);
    await invoke("desktop:preview-cert-trust-revoke-all", undefined);
    assert.equal(revokeAllCalls, 1);
  });
});
