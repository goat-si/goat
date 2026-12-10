import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import { handleSecretCapture, SecretCaptureGuard } from "./SecretCaptureGuard.ts";

it("acknowledges only after applying protection and refuses untrusted requests", () => {
  const guard = new SecretCaptureGuard();
  const { win, calls } = windowFixture();
  assert.throws(() => handleSecretCapture(guard, false, win, { active: true, token: "a" }, "darwin"), /Untrusted/);
  assert.deepEqual(calls, []);
  assert.deepEqual(handleSecretCapture(guard, true, win, { active: true, token: "a" }, "darwin"), { applied: true });
  assert.deepEqual(calls, [true]);
  assert.throws(() => handleSecretCapture(guard, true, null, { active: true, token: "a" }, "darwin"), /unavailable/);
});

function windowFixture() {
  const win = new EventEmitter() as EventEmitter & { webContents: EventEmitter; isDestroyed(): boolean; setContentProtection(value: boolean): void };
  win.webContents = new EventEmitter();
  win.isDestroyed = () => false;
  const calls: boolean[] = [];
  win.setContentProtection = (value) => calls.push(value);
  return { win: win as unknown as Electron.BrowserWindow, events: win, calls };
}

it("counts reveals and ignores excess releases", () => {
  const guard = new SecretCaptureGuard();
  const { win, calls } = windowFixture();
  guard.release(win);
  guard.acquire(win);
  guard.acquire(win);
  guard.release(win);
  assert.deepEqual(calls, [true]);
  guard.release(win);
  guard.release(win);
  assert.deepEqual(calls, [true, false]);
});

for (const event of ["blur", "hide", "minimize", "close", "closed"] as const) {
  it(`clears on ${event} and needs a new acquire`, () => {
    const guard = new SecretCaptureGuard();
    const { win, events, calls } = windowFixture();
    guard.acquire(win);
    events.emit(event);
    guard.release(win);
    guard.acquire(win);
    assert.deepEqual(calls, [true, false, true]);
  });
}

for (const event of ["render-process-gone", "destroyed", "did-navigate"] as const) {
  it(`clears on renderer ${event}`, () => {
    const guard = new SecretCaptureGuard();
    const { win, events, calls } = windowFixture();
    guard.acquire(win);
    events.webContents.emit(event);
    guard.release(win);
    assert.deepEqual(calls, [true, false]);
  });
}

it("does not release a new reveal when a stale holder releases after blur", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "old");
  events.emit("blur");
  guard.acquire(win, "new");
  guard.release(win, "old");
  assert.deepEqual(calls, [true, false, true]);
  guard.release(win, "new");
  assert.deepEqual(calls, [true, false, true, false]);
});

it("clears for main frame navigation, but not for a subframe or in-page navigation", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win);
  events.webContents.emit("did-start-navigation", {}, "", false, false);
  events.webContents.emit("did-start-navigation", {}, "", true, true);
  assert.deepEqual(calls, [true]);
  events.webContents.emit("did-start-navigation", {}, "", false, true);
  assert.deepEqual(calls, [true, false]);
});
