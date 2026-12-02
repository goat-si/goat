// Unit tests for annotationIpc: payload validation, sender trust gating, and event forwarding.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import * as Channels from "./channels.ts";
import {
  ANNOTATION_SEND_ENABLED_CHANNEL,
  ANNOTATION_THEME_CHANNEL,
  CANCEL_PICK_CHANNEL,
  START_PICK_CHANNEL,
} from "./GuestProtocol.ts";
import { installPreviewEventForwarding, installPreviewIpc, type PreviewIpcEvent } from "./ipc.ts";
import { calls, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const setup = () => {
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
  });
  const invoke = (
    channel: string,
    payload: unknown,
    event: PreviewIpcEvent = { sender: appContents, senderFrame: mainFrame } as never,
  ) => Promise.resolve().then(() => handlers.get(channel)!(event, payload));
  return { manager, setFromId, handlers, invoke, appContents, mainFrame, uninstall };
};

describe("annotation preview IPC", () => {
  it("validates payloads on start/cancel/theme/sendEnabled channels and forwards pick state events", async () => {
    const { manager, invoke, setFromId, appContents, uninstall } = setup();
    const payloadError = { _tag: "PreviewIpcPayloadError" };

    await assert.rejects(invoke(Channels.PREVIEW_START_PICK_CHANNEL, { tabId: " " }), payloadError);
    await assert.rejects(invoke(Channels.PREVIEW_START_PICK_CHANNEL, { tabId: "t1", theme: "sepia" }), payloadError);
    await assert.rejects(
      invoke(Channels.PREVIEW_START_PICK_CHANNEL, { tabId: "t1", sendEnabled: "yes" }),
      payloadError,
    );
    await assert.rejects(invoke(Channels.PREVIEW_CANCEL_PICK_CHANNEL, { tabId: "" }), payloadError);
    await assert.rejects(
      invoke(Channels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL, { tabId: "t1", theme: "auto" }),
      payloadError,
    );
    await assert.rejects(
      invoke(Channels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL, { tabId: "t1", enabled: 1 }),
      payloadError,
    );

    const guest = makeTestPreviewWebContents(77, appContents);
    setFromId((id) => (id === 77 ? guest : null));
    await invoke(Channels.PREVIEW_CREATE_TAB_CHANNEL, { tabId: "tab_pick" });
    await invoke(Channels.PREVIEW_REGISTER_WEBVIEW_CHANNEL, { tabId: "tab_pick", webContentsId: 77 });

    const sent: unknown[][] = [];
    const stop = installPreviewEventForwarding(manager, (...args) => sent.push(args));

    await invoke(Channels.PREVIEW_START_PICK_CHANNEL, { tabId: "tab_pick", theme: "dark", sendEnabled: false });
    assert.deepEqual(sent.at(-1), [Channels.PREVIEW_PICK_STATE_CHANNEL, { tabId: "tab_pick", active: true }]);
    assert.deepEqual(calls(guest.send), [
      [ANNOTATION_THEME_CHANNEL, "dark"],
      [ANNOTATION_SEND_ENABLED_CHANNEL, false],
      [START_PICK_CHANNEL, { theme: "dark", sendEnabled: false }],
    ]);

    await invoke(Channels.PREVIEW_SET_ANNOTATION_THEME_CHANNEL, { tabId: "tab_pick", theme: "light" });
    assert.deepEqual(calls(guest.send).at(-1), [ANNOTATION_THEME_CHANNEL, "light"]);

    await invoke(Channels.PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL, { tabId: "tab_pick", enabled: true });
    assert.deepEqual(calls(guest.send).at(-1), [ANNOTATION_SEND_ENABLED_CHANNEL, true]);

    await invoke(Channels.PREVIEW_CANCEL_PICK_CHANNEL, { tabId: "tab_pick" });
    assert.deepEqual(calls(guest.send).at(-1), [CANCEL_PICK_CHANNEL]);
    assert.deepEqual(sent.at(-1), [Channels.PREVIEW_PICK_STATE_CHANNEL, { tabId: "tab_pick", active: false }]);

    stop();
    uninstall();
  });

  it("refuses untrusted senders on annotation IPC channels", async () => {
    const { invoke } = setup();
    const foreign = { isDestroyed: () => false, mainFrame: {} };
    await assert.rejects(
      invoke(
        Channels.PREVIEW_START_PICK_CHANNEL,
        { tabId: "tab_1" },
        { sender: foreign, senderFrame: foreign.mainFrame } as never,
      ),
      { _tag: "DesktopIpcSenderRefusedError", reason: "untrusted-window" },
    );
  });
});
