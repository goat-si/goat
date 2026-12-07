import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createBrowserJavaScriptDialogs } from "./BrowserJavaScriptDialogs.ts";
import * as GuestProtocol from "./GuestProtocol.ts";

interface FakeGuestIpc {
  readonly listeners: Map<string, Array<(event: FakeSyncEvent, payload: unknown) => void>>;
  on(channel: string, listener: (event: FakeSyncEvent, payload: unknown) => void): void;
  off(channel: string, listener: (event: FakeSyncEvent, payload: unknown) => void): void;
  emitSync(channel: string, event: FakeSyncEvent, payload: unknown): void;
}

interface FakeSyncEvent {
  senderFrame?: { origin?: string } | null;
  returnValue: unknown;
}

function makeFakeGuest(id: number, url = "https://app.example/page") {
  const listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  const ipcListeners = new Map<string, Array<(event: FakeSyncEvent, payload: unknown) => void>>();
  let destroyed = false;
  const ipc: FakeGuestIpc = {
    listeners: ipcListeners,
    on(channel, listener) {
      const list = ipcListeners.get(channel) ?? [];
      list.push(listener);
      ipcListeners.set(channel, list);
    },
    off(channel, listener) {
      const list = ipcListeners.get(channel);
      if (!list) return;
      const idx = list.indexOf(listener);
      if (idx >= 0) list.splice(idx, 1);
      if (list.length === 0) ipcListeners.delete(channel);
    },
    emitSync(channel, event, payload) {
      for (const fn of [...(ipcListeners.get(channel) ?? [])]) {
        fn(event, payload);
      }
    },
  };
  const guest = {
    id,
    ipc,
    isDestroyed: () => destroyed,
    getURL: () => url,
    on(event: string, listener: (...args: unknown[]) => void) {
      const list = listeners.get(event) ?? [];
      list.push(listener);
      listeners.set(event, list);
    },
    once(event: string, listener: (...args: unknown[]) => void) {
      const wrapper = (...args: unknown[]) => {
        guest.off(event, wrapper);
        listener(...args);
      };
      guest.on(event, wrapper);
    },
    off(event: string, listener: (...args: unknown[]) => void) {
      const list = listeners.get(event);
      if (!list) return;
      const idx = list.indexOf(listener);
      if (idx >= 0) list.splice(idx, 1);
    },
    removeAllListeners(event: string) {
      listeners.delete(event);
    },
  };
  return {
    guest: guest as unknown as Electron.WebContents,
    ipc,
    emit(event: string, ...args: unknown[]) {
      for (const fn of [...(listeners.get(event) ?? [])]) fn(...args);
    },
    destroy() {
      destroyed = true;
      for (const fn of [...(listeners.get("destroyed") ?? [])]) fn();
    },
  };
}

describe("B1a: BrowserJavaScriptDialogs sync prompt IPC", () => {
  it("answers sync prompt via per-guest ipc, caps message/default lengths, and derives origin from senderFrame", () => {
    const channel = (GuestProtocol as Record<string, string>)["PREVIEW_SYNC_PROMPT_CHANNEL"];
    assert.equal(channel, "preview:sync-prompt");

    const { guest, ipc } = makeFakeGuest(101, "https://top.example/app");
    const dialogs = createBrowserJavaScriptDialogs({ now: () => 1_700_000_000_000 });
    const dispose = dialogs.install(guest, { tabId: "tab-1", isAgentOrBackground: () => true });

    const longMsg = "M".repeat(70_000);
    const longDefault = "D".repeat(70_000);
    const event: FakeSyncEvent = {
      senderFrame: { origin: "https://frame.example" },
      returnValue: Symbol("unset"),
    };
    ipc.emitSync(channel, event, {
      message: longMsg,
      defaultPromptText: longDefault,
      origin: "https://spoofed.evil",
    });

    assert.equal(dialogs.hasOpen(101), true);
    const open = dialogs.getState(101).open;
    assert.ok(open);
    assert.equal(open.type, "prompt");
    assert.equal(open.origin, "https://frame.example");
    assert.equal(open.message.length, 65_536);
    assert.equal(open.defaultPromptText.length, 65_536);

    assert.equal(dialogs.answer(101, { accept: true, promptText: "typed-answer" }), true);
    assert.equal(event.returnValue, "typed-answer");
    assert.equal(dialogs.hasOpen(101), false);

    // Cancel settles returnValue to null and falls back to guest.getURL() origin when senderFrame is missing.
    const cancelEvent: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, cancelEvent, { message: "Confirm?", defaultPromptText: "abc" });
    assert.equal(dialogs.getState(101).open?.origin, "https://top.example");
    assert.equal(dialogs.answer(101, { accept: false }), true);
    assert.equal(cancelEvent.returnValue, null);

    dispose();
    assert.equal(ipc.listeners.get(channel)?.length ?? 0, 0);
  });

  it("fail-closed settles sync prompt returnValue=null on -cancel-dialogs, cross-document navigation, and dispose", () => {
    const channel = (GuestProtocol as Record<string, string>)["PREVIEW_SYNC_PROMPT_CHANNEL"];
    assert.equal(channel, "preview:sync-prompt");

    const { guest, ipc, emit } = makeFakeGuest(102, "https://site.example/start");
    const cancelledIds: number[] = [];
    const dialogs = createBrowserJavaScriptDialogs({
      onDialogsCancelled: (id) => cancelledIds.push(id),
    });
    const dispose = dialogs.install(guest, { tabId: "tab-2", isAgentOrBackground: () => true });

    // 1. -cancel-dialogs settles returnValue to null.
    const ev1: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev1, { message: "Step 1", defaultPromptText: "" });
    emit("-cancel-dialogs");
    assert.equal(ev1.returnValue, null);
    assert.equal(dialogs.hasOpen(102), false);
    assert.deepEqual(cancelledIds, [102]);

    // 2. Same-document navigation does NOT dismiss open dialog; cross-document navigation DOES.
    const ev2: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev2, { message: "Step 2", defaultPromptText: "" });
    emit("did-start-navigation", { isMainFrame: true, isSameDocument: true });
    assert.equal(dialogs.hasOpen(102), true);
    emit("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    assert.equal(ev2.returnValue, null);
    assert.equal(dialogs.hasOpen(102), false);

    // 3. dispose() settles returnValue to null and unregisters guest.ipc listener.
    const ev3: FakeSyncEvent = { returnValue: Symbol("unset") };
    ipc.emitSync(channel, ev3, { message: "Step 3", defaultPromptText: "" });
    dispose({ closing: true });
    assert.equal(ev3.returnValue, null);
    assert.equal(dialogs.hasOpen(102), false);
    assert.equal(ipc.listeners.get(channel)?.length ?? 0, 0);
  });
});
