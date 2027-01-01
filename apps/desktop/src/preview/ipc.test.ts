// Security & wire guards for preview/ipc.ts: sender trust, session init gate, foreign webContents refusal, payload validation.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as Channels from "./channels.ts";
import * as Guest from "./GuestProtocol.ts";
import { installPreviewEventForwarding, installPreviewIpc, type PreviewIpcEvent, type PreviewSessionsIpcPort } from "./ipc.ts";
import { calls, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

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
  return { manager, setFromId, invoke, appContents, mainFrame };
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
    const { manager, invoke, setFromId } = setup();
    const payloadError = { _tag: "PreviewIpcPayloadError" };
    await assert.rejects(invoke("desktop:preview-create-tab", { tabId: " padded " }), payloadError);
    await assert.rejects(invoke("desktop:preview-register-webview", { tabId: "t", webContentsId: 1.5 }), payloadError);
    await assert.rejects(invoke("desktop:preview-get-config", {}), payloadError);
    await assert.rejects(invoke("desktop:preview-recording-save", { tabId: "t", mimeType: " video/webm", data: new Uint8Array(1) }), payloadError);
    assert.deepEqual(await invoke("desktop:preview-get-config", { environmentId: "local" }), {
      partition: "persist:goat2-browser",
      webPreferences: "contextIsolation=true,sandbox=true,nodeIntegration=false",
    });
    const takeovers: unknown[][] = [];
    Object.assign(manager, { setExplicitHumanTakeover: async (...args: unknown[]) => void takeovers.push(args) });
    for (const handedBack of [undefined, "yes", true]) {
      await invoke("desktop:preview-set-explicit-human-takeover", { tabId: "t", active: false, handedBack });
    }
    assert.deepEqual(takeovers, [["t", false, false], ["t", false, false], ["t", false, true]]);
    const foreign = makeTestPreviewWebContents(43);
    setFromId((id) => (id === 43 ? foreign : null));
    await invoke("desktop:preview-create-tab", { tabId: "tab_1" });
    await assert.rejects(invoke("desktop:preview-register-webview", { tabId: "tab_1", webContentsId: 43 }), { _tag: "PreviewWebContentsNotFoundError" });
  });

  it("validates payloads on the annotation channels and forwards pick state events", async t => {
    const { manager, invoke, setFromId, appContents: sender } = setup();
    for (const [channel, payload] of [
      [Channels.PREVIEW_START_PICK_CHANNEL, { tabId: " " }], [Channels.PREVIEW_START_PICK_CHANNEL, { tabId: "t1", theme: "sepia" }], [Channels.PREVIEW_START_PICK_CHANNEL, { tabId: "t1", sendEnabled: "yes" }],
      [Channels.PREVIEW_CANCEL_PICK_CHANNEL, { tabId: "" }], [Channels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL, { tabId: "t1", theme: "auto" }], [Channels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL, { tabId: "t1", enabled: 1 }],
    ] as const) await assert.rejects(invoke(channel, payload), { _tag: "PreviewIpcPayloadError" });

    const guest = makeTestPreviewWebContents(77, sender);
    setFromId(id => id === 77 ? guest : null);
    const tabId = "tab_pick";
    await invoke(Channels.PREVIEW_CREATE_TAB_CHANNEL, { tabId });
    await invoke(Channels.PREVIEW_REGISTER_WEBVIEW_CHANNEL, { tabId, webContentsId: 77 });
    const sent: unknown[][] = [];
    t.after(installPreviewEventForwarding(manager, (...args) => sent.push(args)));
    const options = { theme: "dark", sendEnabled: false };
    await invoke(Channels.PREVIEW_START_PICK_CHANNEL, { tabId, ...options });
    assert.deepEqual(sent.at(-1), [Channels.PREVIEW_PICK_STATE_CHANNEL, { tabId, active: true }]);
    assert.deepEqual(calls(guest.send), [
      [Guest.ANNOTATION_THEME_CHANNEL, "dark"], [Guest.ANNOTATION_SEND_ENABLED_CHANNEL, false], [Guest.START_PICK_CHANNEL, options],
    ]);
    await invoke(Channels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL, { tabId, theme: "light" });
    assert.deepEqual(calls(guest.send).at(-1), [Guest.ANNOTATION_THEME_CHANNEL, "light"]);
    await invoke(Channels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL, { tabId, enabled: true });
    assert.deepEqual(calls(guest.send).at(-1), [Guest.ANNOTATION_SEND_ENABLED_CHANNEL, true]);
    await invoke(Channels.PREVIEW_CANCEL_PICK_CHANNEL, { tabId });
    assert.deepEqual(calls(guest.send).at(-1), [Guest.CANCEL_PICK_CHANNEL]);
    assert.deepEqual(sent.at(-1), [Channels.PREVIEW_PICK_STATE_CHANNEL, { tabId, active: false }]);
  });
});
