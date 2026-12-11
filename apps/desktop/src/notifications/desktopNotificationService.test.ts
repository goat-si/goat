import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createDesktopNotificationService,
  electronNotificationOptions,
  MAX_RETAINED_NOTIFICATIONS,
  type DesktopNotificationLike,
  type DesktopNotificationRequest,
} from "./desktopNotificationService.ts";

class FakeNotification implements DesktopNotificationLike {
  shown = 0;
  closed = 0;
  readonly listeners = new Map<string, (details?: { reason?: string }) => void>();
  readonly request: DesktopNotificationRequest;
  constructor(request: DesktopNotificationRequest) {
    this.request = request;
  }
  show() {
    this.shown++;
  }
  close() {
    this.closed++;
  }
  on(event: string, listener: (details?: { reason?: string }) => void) {
    this.listeners.set(event, listener);
    return this;
  }
  emit(event: string, details?: { reason?: string }) {
    this.listeners.get(event)?.(details);
  }
}

function setup(platform: NodeJS.Platform = "darwin") {
  const made: FakeNotification[] = [];
  const clicks: Array<[string, number]> = [];
  const service = createDesktopNotificationService({
    platform,
    create: (request) => {
      const n = new FakeNotification(request);
      made.push(n);
      return n;
    },
    onClick: (request, owner) => clicks.push([request.id, owner]),
  });
  return { service, made, clicks };
}

const ask = (id: string, threadId = "t1", title = "Needs you"): DesktopNotificationRequest => ({ id, title, threadId, ask: true });

describe("desktopNotificationService", () => {
  it("retains a shown notification and routes its click to the owner", () => {
    const { service, made, clicks } = setup();
    assert.equal(service.show(ask("a"), 7), true);
    assert.equal(made[0]?.shown, 1);
    assert.equal(service.size(), 1);
    made[0]?.emit("click");
    assert.deepEqual(clicks, [["a", 7]]);
    assert.equal(service.size(), 0);
  });

  it("does not redraw the same content under the same id, but replaces changed content", () => {
    const { service, made } = setup();
    service.show(ask("a"), 1);
    service.show(ask("a"), 1);
    assert.equal(made.length, 1, "same id and content: no re-post");
    service.show(ask("a", "t1", "Needs you again"), 1);
    assert.equal(made.length, 2);
    assert.equal(made[0]?.closed, 1);
    assert.equal(service.size(), 1);
  });

  it("keeps a Windows toast that timed out into Action Center, drops it elsewhere", () => {
    const win = setup("win32");
    win.service.show(ask("a"), 1);
    win.made[0]?.emit("close", { reason: "timedOut" });
    assert.equal(win.service.size(), 1);
    win.made[0]?.emit("close", { reason: "userCanceled" });
    assert.equal(win.service.size(), 0);
    const mac = setup("darwin");
    mac.service.show(ask("a"), 1);
    mac.made[0]?.emit("close", { reason: "timedOut" });
    assert.equal(mac.service.size(), 0);
  });

  it("dismisses a thread's asks or its other banners only", () => {
    const { service, made } = setup();
    service.show(ask("ask-1"), 1);
    service.show({ id: "done-1", title: "Done", threadId: "t1" }, 1);
    service.show(ask("ask-2", "t2"), 1);
    assert.equal(service.dismiss("t1", "other"), 1);
    assert.equal(made[1]?.closed, 1);
    assert.equal(service.dismiss("t1", "ask"), 1);
    assert.equal(made[0]?.closed, 1);
    assert.equal(service.size(), 1);
    service.close("ask-2");
    assert.equal(service.size(), 0);
  });

  it("caps retained notifications, closing the oldest", () => {
    const { service, made } = setup();
    for (let i = 0; i <= MAX_RETAINED_NOTIFICATIONS; i++) service.show(ask(`n${i}`, `t${i}`), 1);
    assert.equal(service.size(), MAX_RETAINED_NOTIFICATIONS);
    assert.equal(made[0]?.closed, 1);
  });
});

describe("electronNotificationOptions", () => {
  const request: DesktopNotificationRequest = { id: "n1", title: "Done", threadId: "t1", requireInteraction: true };
  it("gives Linux notifications the app icon file and leaves Windows and macOS to their own registration", () => {
    assert.deepEqual(electronNotificationOptions(request, "linux", "/opt/goat/icon.png"), {
      id: "n1",
      title: "Done",
      body: "",
      silent: false,
      timeoutType: "never",
      icon: "/opt/goat/icon.png",
    });
    assert.equal("icon" in electronNotificationOptions(request, "win32", "/x/icon.png"), false);
    assert.equal("icon" in electronNotificationOptions(request, "darwin", "/x/icon.png"), false);
    assert.equal("icon" in electronNotificationOptions(request, "linux", undefined), false);
  });
});
