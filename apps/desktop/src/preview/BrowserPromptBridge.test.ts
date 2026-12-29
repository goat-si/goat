import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { createBrowserJavaScriptDialogs } from "./BrowserJavaScriptDialogs.ts";
import { createBrowserPromptBridge } from "./BrowserPromptBridge.ts";
import { installPreviewIpc } from "./ipc.ts";
import { PREVIEW_PROMPT_LIST_CHANNEL, PREVIEW_PROMPT_RESPOND_CHANNEL } from "./channels.ts";
import type { DesktopPreviewPromptRequest, DesktopPreviewPromptSettledEvent } from "./previewContracts.ts";

const prompt = {
  webContentsId: 42,
  tabId: "tab-1",
  origin: "https://example.com",
  message: "Rename item:",
  defaultPromptText: "old-name",
};

describe("B-P0-2: createBrowserPromptBridge", () => {
  it("fails closed ({ accepted: false }) immediately when no renderer prompt listener is active", async () => {
    const requested: DesktopPreviewPromptRequest[] = [];
    const bridge = createBrowserPromptBridge({
      hasPromptListener: () => false,
      onRequest: (req) => requested.push(req),
    });

    const reply = await bridge.requestPrompt(prompt);

    assert.deepEqual(reply, { accepted: false });
    assert.equal(requested.length, 0);
    assert.equal(bridge.listPending().length, 0);
  });

  it("settles a prompt once and distinguishes acceptance from cancellation", async () => {
    const requested: DesktopPreviewPromptRequest[] = [];
    const settled: DesktopPreviewPromptSettledEvent[] = [];
    let seq = 0;
    const bridge = createBrowserPromptBridge({
      hasPromptListener: () => true,
      onRequest: (req) => requested.push(req),
      onSettled: (ev) => settled.push(ev),
      createId: () => `prompt-${++seq}`,
      now: () => 1_700_000_000_000,
    });

    const acceptedPromise = bridge.requestPrompt(prompt);
    assert.equal(requested.length, 1);
    assert.equal(requested[0]?.requestId, "prompt-1");
    assert.equal(requested[0]?.defaultPromptText, "old-name");
    assert.equal(bridge.listPending().length, 1);

    assert.equal(bridge.respond("prompt-1", { accepted: true, value: "new-name" }), true);
    assert.equal(bridge.respond("prompt-1", { accepted: false }), false, "duplicate settle is ignored");
    assert.deepEqual(await acceptedPromise, { accepted: true, value: "new-name" });
    assert.deepEqual(settled[0], { requestId: "prompt-1", reason: "accepted" });

    const cancelledPromise = bridge.requestPrompt(prompt);
    assert.equal(bridge.respond("prompt-2", { accepted: false }), true);
    assert.deepEqual(await cancelledPromise, { accepted: false });
    assert.deepEqual(settled[1], { requestId: "prompt-2", reason: "cancelled" });
  });

  it("cancels pending prompts cleanly on renderer disconnect / cancelPending and validates IPC handlers", async () => {
    const settled: DesktopPreviewPromptSettledEvent[] = [];
    const bridge = createBrowserPromptBridge({
      hasPromptListener: () => true,
      onRequest: () => undefined,
      onSettled: (ev) => settled.push(ev),
      createId: () => "prompt-ipc-1",
    });

    const handlers = new Map<string, (event: unknown, payload: unknown) => unknown>();
    const mainWc = { isDestroyed: () => false, mainFrame: { id: 1 } };
    installPreviewIpc({
      ipcMain: {
        handle: (channel, listener) => handlers.set(channel, listener as never),
        removeHandler: (channel) => handlers.delete(channel),
      },
      manager: { mainWindowContents: () => mainWc } as never,
      prompts: bridge,
      isTrustedAppFrame: () => true,
    });

    const trustedEvent = { sender: mainWc, senderFrame: mainWc.mainFrame };
    const pendingPromise = bridge.requestPrompt({ ...prompt, webContentsId: 99, defaultPromptText: "" });

    const listHandler = handlers.get(PREVIEW_PROMPT_LIST_CHANNEL);
    const respondHandler = handlers.get(PREVIEW_PROMPT_RESPOND_CHANNEL);
    assert.ok(listHandler && respondHandler);

    const listed = (await listHandler(trustedEvent, undefined)) as ReadonlyArray<DesktopPreviewPromptRequest>;
    assert.equal(listed.length, 1);
    assert.equal(listed[0]?.requestId, "prompt-ipc-1");

    await assert.rejects(
      () => Promise.resolve(respondHandler(trustedEvent, { requestId: "", accepted: true })),
      /requestId must be a non-empty string/,
    );

    const ok = await respondHandler(trustedEvent, {
      requestId: "prompt-ipc-1",
      accepted: true,
      value: "prod-key",
    });
    assert.equal(ok, true);
    assert.deepEqual(await pendingPromise, { accepted: true, value: "prod-key" });

    const orphanPromise = bridge.requestPrompt({ ...prompt, webContentsId: 100 });
    bridge.cancelPending("no-listener");
    assert.deepEqual(await orphanPromise, { accepted: false });
    assert.equal(settled.at(-1)?.reason, "no-listener");
  });

  it("R4A-P2-2: fires onDialogsCancelled on -cancel-dialogs so subframe prompt cancellation settles BrowserPromptBridge", async () => {
    const settled: DesktopPreviewPromptSettledEvent[] = [];
    const bridge = createBrowserPromptBridge({
      hasPromptListener: () => true,
      onRequest: () => undefined,
      onSettled: (ev) => settled.push(ev),
      createId: () => "prompt-subframe-1",
    });

    const guest = Object.assign(new EventEmitter(), {
      id: 77,
      isDestroyed: () => false,
      getURL: () => "https://parent.example",
    });

    let promptPromise: Promise<{ readonly accepted: boolean; readonly value?: string }> | null = null;
    const jsDialogs = createBrowserJavaScriptDialogs({
      onPersonDialog: (presentation) => {
        promptPromise = bridge.requestPrompt({
          webContentsId: presentation.webContentsId,
          origin: presentation.dialog.origin,
          message: presentation.dialog.message,
          defaultPromptText: presentation.dialog.defaultPromptText,
        });
      },
      onDialogsCancelled: (webContentsId) => {
        bridge.cancelForWebContents(webContentsId, "requester-closed");
      },
    });

    jsDialogs.install(guest as unknown as Electron.WebContents, { isAgentOrBackground: () => false });
    guest.emit("-run-dialog",
      {
        dialogType: "prompt",
        messageText: "Enter subframe code",
        defaultPromptText: "",
        frame: { origin: "https://child.example" },
      },
      () => undefined,
    );
    assert.ok(promptPromise);
    assert.equal(bridge.listPending().length, 1);

    // Subframe navigates/unmounts -> Electron emits -cancel-dialogs without main-frame navigation
    assert.ok(guest.emit("-cancel-dialogs"));

    assert.deepEqual(await promptPromise, { accepted: false });
    assert.equal(bridge.listPending().length, 0);
    assert.deepEqual(settled, [{ requestId: "prompt-subframe-1", reason: "requester-closed" }]);
  });
});
