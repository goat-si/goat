// Security & wire guards for preview/ipc.ts: sender trust, session init gate, foreign webContents refusal, payload validation.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { installPreviewIpc, type PreviewIpcEvent, type PreviewSessionsIpcPort } from "./ipc.ts";
import { makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const setup = (sessions?: PreviewSessionsIpcPort) => {
  const { manager, setFromId } = makeTestManager();
  const mainFrame = { parent: null, url: "goat2-dev://app/" };
  const appContents = { isDestroyed: () => false, mainFrame };
  manager.setMainWindow({ isDestroyed: () => false, webContents: appContents, once: () => undefined } as never);
  const handlers = new Map<string, (event: PreviewIpcEvent, payload: unknown) => unknown>();
  installPreviewIpc({
    ipcMain: {
      handle: (channel, listener) => { handlers.set(channel, listener); },
      removeHandler: (channel) => { handlers.delete(channel); },
    },
    manager,
    isTrustedAppFrame: (event) => event.senderFrame?.url.startsWith("goat2-dev://app") === true,
    sessions,
  });
  const invoke = (channel: string, payload: unknown, event: PreviewIpcEvent = { sender: appContents, senderFrame: mainFrame } as never) =>
    Promise.resolve().then(() => handlers.get(channel)!(event, payload));
  return { setFromId, invoke, appContents, mainFrame };
};

describe("preview ipc security", () => {
  it("withholds guest config until the default session finishes installing its handlers", async () => {
    const started = Promise.withResolvers<void>();
    const ready = Promise.withResolvers<object>();
    const { invoke } = setup({
      getSession: () => { started.resolve(); return ready.promise; },
      clearCookies: async () => undefined,
      clearCache: async () => undefined,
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
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }, { sender: guest, senderFrame: guest.mainFrame } as never), { ...refused, reason: "untrusted-window" });
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }, { sender: appContents, senderFrame: { parent: mainFrame, url: "goat2-dev://app/" } } as never), { ...refused, reason: "not-top-frame" });
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }, { sender: appContents, senderFrame: null } as never), { ...refused, reason: "frame-detached" });
    Object.assign(mainFrame, { url: "https://evil.test/" });
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: "t" }), { ...refused, reason: "not-app-origin" });
  });

  it("validates payloads and refuses registering a foreign webContents", async () => {
    const { invoke, setFromId } = setup();
    const payloadError = { _tag: "PreviewIpcPayloadError" };
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: " padded " }), payloadError);
    await assert.rejects(invoke("desktop:preview-register-webview", { tabId: "t", webContentsId: 1.5 }), payloadError);
    await assert.rejects(invoke("desktop:preview-get-config", {}), payloadError);
    await assert.rejects(invoke("desktop:preview-recording-save", { tabId: "t", mimeType: " video/webm", data: new Uint8Array(1) }), payloadError);
    assert.deepEqual(await invoke("desktop:preview-get-config", { environmentId: "local" }), {
      partition: "persist:goat2-browser",
      webPreferences: "contextIsolation=true,sandbox=true,nodeIntegration=false",
    });
    const foreign = makeTestPreviewWebContents(43);
    setFromId((id) => (id === 43 ? foreign : null));
    await invoke("desktop:preview-create-tab", { tabId: "tab_1" });
    await assert.rejects(invoke("desktop:preview-register-webview", { tabId: "tab_1", webContentsId: 43 }), { _tag: "PreviewWebContentsNotFoundError" });
  });
});
