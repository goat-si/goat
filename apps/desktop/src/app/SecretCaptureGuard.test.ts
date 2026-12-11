import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import { handleSecretCapture, SecretCaptureGuard } from "./SecretCaptureGuard.ts";

function windowFixture() {
  const win = new EventEmitter() as EventEmitter & { webContents: EventEmitter; isDestroyed(): boolean; setContentProtection(value: boolean): void };
  win.webContents = new EventEmitter();
  win.isDestroyed = () => false;
  const calls: boolean[] = [];
  win.setContentProtection = (value) => calls.push(value);
  return { win: win as unknown as Electron.BrowserWindow, events: win, calls };
}

it("acknowledges only after applying protection and refuses untrusted requests", () => {
  const guard = new SecretCaptureGuard();
  const { win, calls } = windowFixture();
  assert.throws(() => handleSecretCapture(guard, false, win, { active: true, token: "a" }, "darwin"), /Untrusted/);
  assert.deepEqual(calls, []);
  assert.deepEqual(handleSecretCapture(guard, true, win, { active: true, token: "a" }, "darwin"), { applied: true });
  assert.deepEqual(calls, [true]);
  assert.deepEqual(handleSecretCapture(guard, true, win, { active: false, token: "a" }, "linux"), { applied: false });
  assert.deepEqual(calls, [true, false]);
  assert.throws(() => handleSecretCapture(guard, true, null, { active: true, token: "a" }, "darwin"), /unavailable/);
  assert.throws(() => handleSecretCapture(guard, true, win, { active: "yes", token: "a" }, "darwin"), /Invalid/);
  assert.throws(() => handleSecretCapture(guard, true, win, { active: true, token: "x".repeat(129) }, "darwin"), /Invalid/);
});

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

for (const event of ["blur", "hide", "minimize", "focus", "show", "restore"] as const) {
  it(`keeps protection through ${event} until the renderer, having masked, releases`, () => {
    const guard = new SecretCaptureGuard();
    const { win, events, calls } = windowFixture();
    guard.acquire(win, "a");
    events.emit(event);
    assert.deepEqual(calls, [true], "only the renderer knows when the masked frame is on screen");
    guard.release(win, "a");
    assert.deepEqual(calls, [true, false]);
  });
}

it("clears at once when the window is closed", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win);
  events.emit("closed");
  assert.deepEqual(calls, [true, false]);
});

it("clears at once when the web contents are destroyed", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win);
  events.webContents.emit("destroyed");
  assert.deepEqual(calls, [true, false]);
});

it("keeps a crashed renderer's last frame protected, even after blur, until the next document loads", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "a");
  events.emit("blur");
  events.webContents.emit("render-process-gone");
  assert.deepEqual(calls, [true]);
  events.webContents.emit("did-finish-load");
  assert.deepEqual(calls, [true, false]);
});

it("keeps the old document protected through a slow navigation until it loads or fails", () => {
  const loaded = new SecretCaptureGuard();
  const first = windowFixture();
  loaded.acquire(first.win, "a");
  first.events.webContents.emit("did-navigate");
  assert.deepEqual(first.calls, [true]);
  first.events.webContents.emit("did-finish-load");
  assert.deepEqual(first.calls, [true, false]);

  const failed = new SecretCaptureGuard();
  const second = windowFixture();
  failed.acquire(second.win, "a");
  second.events.webContents.emit("did-navigate");
  second.events.webContents.emit("did-fail-load", {}, -3, "aborted", "about:blank", false);
  assert.deepEqual(second.calls, [true], "a subframe failure is not the next document");
  second.events.webContents.emit("did-fail-load", {}, -3, "aborted", "about:blank", true);
  assert.deepEqual(second.calls, [true, false]);
});

it("keeps protection for a reveal made in the new document", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "old");
  events.webContents.emit("did-navigate");
  guard.acquire(win, "new");
  events.webContents.emit("did-finish-load");
  assert.deepEqual(calls, [true], "the new document's reveal stays protected");
  guard.release(win, "old");
  assert.deepEqual(calls, [true]);
  guard.release(win, "new");
  assert.deepEqual(calls, [true, false]);
});

it("a load without a navigation keeps the current document's holds", () => {
  const guard = new SecretCaptureGuard();
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "a");
  events.webContents.emit("did-finish-load");
  assert.deepEqual(calls, [true]);
});
