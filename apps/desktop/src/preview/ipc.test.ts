// GOAT 2 tests for preview/ipc.ts: v1's sender rule (DesktopIpc.ts:98-126 @ 916b5ccc1b2) plus GOAT 2's app-origin
// check, v1's payload checks, and event forwarding.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { installPreviewEventForwarding, installPreviewIpc, type PreviewIpcEvent, type PreviewSessionsIpcPort, type PreviewDownloadsIpcPort } from "./ipc.ts";
import { resolvePartitionScope } from "./BrowserSession.ts";
import { calls, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const setup = (withSessions = true, ports?: { sessions?: PreviewSessionsIpcPort; downloads?: PreviewDownloadsIpcPort }) => {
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
    ...(withSessions ? { sessions: { getSession: async () => ({}), clearCookies: async () => {}, clearCache: async () => {} } } : {}),
    ...ports,
    isTrustedAppFrame: (event) => event.senderFrame?.url.startsWith("goat2-dev://app") === true,
  });
  const invoke = (channel: string, payload: unknown, event: PreviewIpcEvent = { sender: appContents, senderFrame: mainFrame } as never) =>
    Promise.resolve().then(() => handlers.get(channel)!(event, payload));
  return { manager, setFromId, handlers, invoke, appContents, mainFrame, uninstall };
};

describe("preview ipc", () => {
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

  it("checks payloads and prepares browser partitions", async () => {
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

  it("refuses operations when their optional backends are absent", async () => {
    const { invoke } = setup(false);
    await assert.rejects(invoke("desktop:preview-get-config", { environmentId: "local" }), /sessions are unavailable/);
    await assert.rejects(invoke("desktop:preview-clear-cookies", undefined), /sessions are unavailable/);
    await assert.rejects(invoke("desktop:preview-clear-cache", undefined), /sessions are unavailable/);
    await assert.rejects(invoke("desktop:preview-downloads-list", undefined), /downloads are unavailable/);
    await assert.rejects(invoke("desktop:preview-download-cancel", { downloadId: "d" }), /downloads are unavailable/);
  });

  it("prepares the requested session and routes profile clearing and downloads", async () => {
    const calls: unknown[] = [];
    const sessions: PreviewSessionsIpcPort = {
      getSession: async (input) => { calls.push(input); },
      clearCookies: async (partitions) => { calls.push(partitions); },
      clearCache: async (partitions) => { calls.push(partitions); },
    };
    const downloads: PreviewDownloadsIpcPort = {
      listDownloads: () => [], cancelDownload: (id) => { calls.push(id); return true; }, onUpdate: () => () => {},
    };
    const { invoke } = setup(true, { sessions, downloads });
    const input = { environmentId: "local", profileId: "work", incognito: true };
    const partition = resolvePartitionScope("local", "work", true).partition;
    assert.equal((await invoke("desktop:preview-get-config", input) as { partition: string }).partition, partition);
    await invoke("desktop:preview-clear-cookies", input);
    await invoke("desktop:preview-clear-cache", input);
    assert.deepEqual(await invoke("desktop:preview-downloads-list", undefined), []);
    assert.equal(await invoke("desktop:preview-download-cancel", { downloadId: "download-1" }), true);
    assert.deepEqual(calls, [input, input, [partition], input, [partition], "download-1"]);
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
});
