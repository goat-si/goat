import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { DesktopNotificationLike } from "./desktopNotificationService.ts";
import { installDesktopNotificationIpc, parseNotificationRequest, type NotificationContents } from "./desktopNotificationIpc.ts";

class Contents implements NotificationContents {
  readonly id: number;
  destroyed = false;
  readonly sent: Array<[string, unknown]> = [];
  readonly listeners = new Map<string, (details?: { isMainFrame?: boolean; isSameDocument?: boolean }) => void>();
  constructor(id: number) {
    this.id = id;
  }
  isDestroyed() {
    return this.destroyed;
  }
  getURL() {
    return "goat2://app/";
  }
  send(channel: string, payload: unknown) {
    this.sent.push([channel, payload]);
  }
  on(event: string, listener: (details?: { isMainFrame?: boolean; isSameDocument?: boolean }) => void) {
    this.listeners.set(event, listener);
    return this;
  }
  once(event: string, listener: () => void) {
    this.listeners.set(event, listener);
    return this;
  }
}

function setup() {
  const handlers = new Map<string, (event: never, payload?: unknown) => unknown>();
  const clicks: Array<() => void> = [];
  const revealed: number[] = [];
  const windows: Array<{ webContents: Contents; isDestroyed(): boolean }> = [];
  installDesktopNotificationIpc(
    {
      handle: (channel, listener) => handlers.set(channel, listener),
      on: (channel, listener) => handlers.set(channel, listener),
    },
    {
      platform: "darwin",
      trusted: () => true,
      create: () => {
        const n: DesktopNotificationLike = {
          show() {},
          close() {},
          on(event: string, listener: () => void) {
            if (event === "click") clicks.push(listener);
            return n;
          },
        } as DesktopNotificationLike;
        return n;
      },
      liveAppWindows: () => windows,
      isAppUrl: () => true,
      reveal: (w) => revealed.push(w.webContents.id),
      log: () => {},
    },
  );
  const call = (channel: string, sender: Contents, payload?: unknown) => handlers.get(channel)?.({ sender } as never, payload);
  const window = (id: number) => {
    const w = { webContents: new Contents(id), isDestroyed: () => false };
    windows.push(w);
    return w;
  };
  return { call, clicks, revealed, window, windows };
}

const show = { id: "n1", title: "Needs you", threadId: "t1", ask: true };

describe("desktopNotificationIpc", () => {
  it("refuses malformed show payloads", () => {
    assert.equal(parseNotificationRequest({ ...show, id: "bad id" }), null);
    assert.equal(parseNotificationRequest({ ...show, silent: "yes" }), null);
    assert.equal(parseNotificationRequest({ title: "x", threadId: "t" }), null);
    assert.deepEqual(parseNotificationRequest(show), show);
  });

  it("delivers a click to its ready renderer", () => {
    const s = setup();
    const w = s.window(1);
    s.call(IPC_CHANNELS.NOTIFICATION_CLICK_READY, w.webContents);
    assert.equal(s.call(IPC_CHANNELS.NOTIFICATION_SHOW, w.webContents, show), true);
    s.clicks[0]?.();
    assert.deepEqual(w.webContents.sent, [[IPC_CHANNELS.NOTIFICATION_CLICK, { id: "n1", threadId: "t1" }]]);
    assert.deepEqual(s.revealed, [1]);
  });

  it("queues a click during a reload and replays it once the new page is ready", () => {
    const s = setup();
    const w = s.window(1);
    s.call(IPC_CHANNELS.NOTIFICATION_CLICK_READY, w.webContents);
    s.call(IPC_CHANNELS.NOTIFICATION_SHOW, w.webContents, show);
    // An in-page navigation keeps the listener; a reload that only started already does not.
    w.webContents.listeners.get("did-start-navigation")?.({ isMainFrame: true, isSameDocument: true });
    w.webContents.listeners.get("did-start-navigation")?.({ isMainFrame: true, isSameDocument: false });
    s.clicks[0]?.();
    assert.deepEqual(w.webContents.sent, [], "not ready once the reload started");
    assert.deepEqual(s.revealed, [1], "the window still comes forward");
    s.call(IPC_CHANNELS.NOTIFICATION_CLICK_READY, w.webContents);
    assert.deepEqual(w.webContents.sent, [[IPC_CHANNELS.NOTIFICATION_CLICK, { id: "n1", threadId: "t1" }]]);
  });

  it("sends a click whose renderer is gone to another live window", () => {
    const s = setup();
    const gone = s.window(1);
    const other = s.window(2);
    s.call(IPC_CHANNELS.NOTIFICATION_CLICK_READY, other.webContents);
    s.call(IPC_CHANNELS.NOTIFICATION_SHOW, gone.webContents, show);
    gone.webContents.destroyed = true;
    s.windows.splice(0, 1);
    s.clicks[0]?.();
    assert.deepEqual(other.webContents.sent, [[IPC_CHANNELS.NOTIFICATION_CLICK, { id: "n1", threadId: "t1" }]]);
  });

  it("dismisses by thread and kind", () => {
    const s = setup();
    const w = s.window(1);
    s.call(IPC_CHANNELS.NOTIFICATION_SHOW, w.webContents, show);
    assert.equal(s.call(IPC_CHANNELS.NOTIFICATION_DISMISS, w.webContents, { threadId: "t1", kind: "other" }), 0);
    assert.equal(s.call(IPC_CHANNELS.NOTIFICATION_DISMISS, w.webContents, { threadId: "t1", kind: "ask" }), 1);
    assert.equal(s.call(IPC_CHANNELS.NOTIFICATION_DISMISS, w.webContents, { threadId: "t1", kind: "nope" }), 0);
  });
});
