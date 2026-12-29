import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { readFileSync } from "node:fs";
import * as Channels from "./channels.ts";
import {
  ANNOTATION_SEND_ENABLED_CHANNEL,
  ANNOTATION_THEME_CHANNEL,
  CANCEL_PICK_CHANNEL,
  START_PICK_CHANNEL,
} from "./GuestProtocol.ts";
import { installPreviewEventForwarding, installPreviewIpc, type PreviewIpcEvent } from "./ipc.ts";
import { calls, makeTestManager, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

it("exposes the preview bridge on the v1 channel names main handles", () => {
  const source = readFileSync(new URL("../preload.cts", import.meta.url), "utf8");
  const inlined = Object.fromEntries(
    [...source.matchAll(/^ {2}(PREVIEW_[A-Z_]+_CHANNEL): "([^"]+)",$/gmu)].map((match) => [match[1], match[2]]),
  );
  const expected = Object.fromEntries(Object.entries(Channels).filter(([name]) => name.startsWith("PREVIEW_")));
  assert.deepEqual(inlined, expected);
});

describe("annotation preview IPC", () => {
  const { PREVIEW_START_PICK_CHANNEL: start, PREVIEW_CANCEL_PICK_CHANNEL: cancel,
    PREVIEW_SET_ANNOTATION_THEME_CHANNEL: theme, PREVIEW_SET_ANNOTATION_SEND_ENABLED_CHANNEL: enable } = Channels;

  function setup() {
    const { manager, setFromId } = makeTestManager();
    const mainFrame = { parent: null, url: "goat2-dev://app/" };
    const sender = { isDestroyed: () => false, mainFrame };
    manager.setMainWindow({ isDestroyed: () => false, webContents: sender, once: () => {} } as never);
    const handlers = new Map<string, (event: PreviewIpcEvent, payload: unknown) => unknown>();
    const uninstall = installPreviewIpc({
      ipcMain: { handle: (key, fn) => handlers.set(key, fn), removeHandler: key => handlers.delete(key) },
      manager, isTrustedAppFrame: event => event.senderFrame?.url.startsWith("goat2-dev://app") === true,
    });
    const invoke = async (key: string, payload: unknown, event = { sender, senderFrame: mainFrame } as PreviewIpcEvent) =>
      handlers.get(key)!(event, payload);
    return { sender, manager, setFromId, invoke, uninstall };
  }
  it("validates payloads on start/cancel/theme/sendEnabled channels and forwards pick state events", async t => {
    const { manager, invoke, setFromId, sender, uninstall } = setup();
    t.after(uninstall);
    for (const [channel, payload] of [
      [start, { tabId: " " }], [start, { tabId: "t1", theme: "sepia" }], [start, { tabId: "t1", sendEnabled: "yes" }],
      [cancel, { tabId: "" }], [theme, { tabId: "t1", theme: "auto" }], [enable, { tabId: "t1", enabled: 1 }],
    ] as const) await assert.rejects(invoke(channel, payload), { _tag: "PreviewIpcPayloadError" });

    const guest = makeTestPreviewWebContents(77, sender);
    setFromId(id => id === 77 ? guest : null);
    const tabId = "tab_pick";
    await invoke(Channels.PREVIEW_CREATE_TAB_CHANNEL, { tabId });
    await invoke(Channels.PREVIEW_REGISTER_WEBVIEW_CHANNEL, { tabId, webContentsId: 77 });
    const sent: unknown[][] = [];
    t.after(installPreviewEventForwarding(manager, (...args) => sent.push(args)));
    const options = { theme: "dark", sendEnabled: false };
    await invoke(start, { tabId, ...options });
    assert.deepEqual(sent.at(-1), [Channels.PREVIEW_PICK_STATE_CHANNEL, { tabId, active: true }]);
    assert.deepEqual(calls(guest.send), [
      [ANNOTATION_THEME_CHANNEL, "dark"], [ANNOTATION_SEND_ENABLED_CHANNEL, false], [START_PICK_CHANNEL, options],
    ]);
    await invoke(theme, { tabId, theme: "light" });
    assert.deepEqual(calls(guest.send).at(-1), [ANNOTATION_THEME_CHANNEL, "light"]);
    await invoke(enable, { tabId, enabled: true });
    assert.deepEqual(calls(guest.send).at(-1), [ANNOTATION_SEND_ENABLED_CHANNEL, true]);
    await invoke(cancel, { tabId });
    assert.deepEqual(calls(guest.send).at(-1), [CANCEL_PICK_CHANNEL]);
    assert.deepEqual(sent.at(-1), [Channels.PREVIEW_PICK_STATE_CHANNEL, { tabId, active: false }]);
  });
  it("refuses untrusted senders on annotation IPC channels", async t => {
    const { invoke, uninstall } = setup();
    t.after(uninstall);
    const sender = { isDestroyed: () => false, mainFrame: {} };
    await assert.rejects(invoke(start, { tabId: "tab_1" }, { sender, senderFrame: sender.mainFrame } as never),
      { _tag: "DesktopIpcSenderRefusedError", reason: "untrusted-window" });
  });
});
