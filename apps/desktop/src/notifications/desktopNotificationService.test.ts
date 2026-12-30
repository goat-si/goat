import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createDesktopNotificationService,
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
  const service = createDesktopNotificationService({
    platform,
    create: (request) => {
      const n = new FakeNotification(request);
      made.push(n);
      return n;
    },
    onClick: () => undefined,
  });
  return { service, made };
}

const ask = (id: string, threadId = "t1", title = "Needs you"): DesktopNotificationRequest => ({ id, title, threadId, ask: true });

describe("desktopNotificationService", () => {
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

  it("caps retained notifications, closing the oldest", () => {
    const { service, made } = setup();
    for (let i = 0; i <= MAX_RETAINED_NOTIFICATIONS; i++) service.show(ask(`n${i}`, `t${i}`), 1);
    assert.equal(service.size(), MAX_RETAINED_NOTIFICATIONS);
    assert.equal(made[0]?.closed, 1);
  });
});
