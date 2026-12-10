import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import { handleSecretCapture, SECRET_CAPTURE_CLEAR_GRACE_MS, SecretCaptureGuard, type SecretCaptureTimers } from "./SecretCaptureGuard.ts";

function windowFixture() {
  const win = new EventEmitter() as EventEmitter & { webContents: EventEmitter; isDestroyed(): boolean; setContentProtection(value: boolean): void };
  win.webContents = new EventEmitter();
  win.isDestroyed = () => false;
  const calls: boolean[] = [];
  win.setContentProtection = (value) => calls.push(value);
  return { win: win as unknown as Electron.BrowserWindow, events: win, calls };
}

/** Manual timers: run() fires every pending callback whose delay is the grace period. */
function manualTimers() {
  const pending = new Map<number, { callback: () => void; ms: number }>();
  let next = 0;
  const timers: SecretCaptureTimers = {
    set: (callback, ms) => {
      pending.set(++next, { callback, ms });
      return next;
    },
    clear: (handle) => pending.delete(handle as number),
  };
  const run = () => {
    for (const [id, entry] of [...pending]) {
      pending.delete(id);
      assert.equal(entry.ms, SECRET_CAPTURE_CLEAR_GRACE_MS);
      entry.callback();
    }
  };
  return { timers, run, pending };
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

for (const event of ["blur", "hide", "minimize"] as const) {
  it(`keeps protection on ${event} until the renderer, having masked, releases`, () => {
    const { timers, pending } = manualTimers();
    const guard = new SecretCaptureGuard(timers);
    const { win, events, calls } = windowFixture();
    guard.acquire(win, "a");
    events.emit(event);
    assert.deepEqual(calls, [true], "protection must outlast the masked frame");
    guard.release(win, "a");
    assert.deepEqual(calls, [true, false]);
    assert.equal(pending.size, 0, "the fallback is cancelled once cleared");
  });

  it(`clears after the grace period when the renderer never releases on ${event}`, () => {
    const { timers, run } = manualTimers();
    const guard = new SecretCaptureGuard(timers);
    const { win, events, calls } = windowFixture();
    guard.acquire(win, "a");
    events.emit(event);
    run();
    assert.deepEqual(calls, [true, false]);
    guard.release(win, "a");
    guard.acquire(win, "b");
    assert.deepEqual(calls, [true, false, true], "a later reveal protects again");
  });
}

for (const event of ["focus", "show", "restore"] as const) {
  it(`cancels the blur fallback on ${event}`, () => {
    const { timers, pending } = manualTimers();
    const guard = new SecretCaptureGuard(timers);
    const { win, events, calls } = windowFixture();
    guard.acquire(win, "a");
    events.emit("blur");
    events.emit(event);
    assert.equal(pending.size, 0);
    assert.deepEqual(calls, [true]);
  });
}

it("does not release a new reveal when a stale holder releases after a forced clear", () => {
  const { timers, run } = manualTimers();
  const guard = new SecretCaptureGuard(timers);
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "old");
  events.emit("blur");
  run();
  guard.acquire(win, "new");
  guard.release(win, "old");
  assert.deepEqual(calls, [true, false, true]);
  guard.release(win, "new");
  assert.deepEqual(calls, [true, false, true, false]);
});

for (const event of ["closed"] as const) {
  it(`clears at once when the window is ${event}`, () => {
    const guard = new SecretCaptureGuard(manualTimers().timers);
    const { win, events, calls } = windowFixture();
    guard.acquire(win);
    events.emit(event);
    assert.deepEqual(calls, [true, false]);
  });
}

it("clears at once when the web contents are destroyed", () => {
  const guard = new SecretCaptureGuard(manualTimers().timers);
  const { win, events, calls } = windowFixture();
  guard.acquire(win);
  events.webContents.emit("destroyed");
  assert.deepEqual(calls, [true, false]);
});

it("keeps a crashed renderer's last frame protected until the next document loads", () => {
  const { timers, pending } = manualTimers();
  const guard = new SecretCaptureGuard(timers);
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "a");
  events.webContents.emit("render-process-gone");
  assert.deepEqual(calls, [true]);
  assert.equal(pending.size, 0, "a crash arms no timer: the last frame stays on screen");
  events.webContents.emit("did-finish-load");
  assert.deepEqual(calls, [true, false]);
});

it("drops the old document's holds after navigation, on load or after the grace period", () => {
  const loaded = manualTimers();
  const guard = new SecretCaptureGuard(loaded.timers);
  const first = windowFixture();
  guard.acquire(first.win, "a");
  first.events.webContents.emit("did-navigate");
  assert.deepEqual(first.calls, [true]);
  first.events.webContents.emit("did-finish-load");
  assert.deepEqual(first.calls, [true, false]);
  assert.equal(loaded.pending.size, 0);

  const slow = manualTimers();
  const guard2 = new SecretCaptureGuard(slow.timers);
  const second = windowFixture();
  guard2.acquire(second.win, "a");
  second.events.webContents.emit("did-navigate");
  slow.run();
  assert.deepEqual(second.calls, [true, false]);
});

it("keeps protection for a reveal made in the new document", () => {
  const { timers, run } = manualTimers();
  const guard = new SecretCaptureGuard(timers);
  const { win, events, calls } = windowFixture();
  guard.acquire(win, "old");
  events.webContents.emit("did-navigate");
  guard.acquire(win, "new");
  events.webContents.emit("did-finish-load");
  run();
  assert.deepEqual(calls, [true], "the new document's reveal stays protected");
  guard.release(win, "old");
  assert.deepEqual(calls, [true]);
  guard.release(win, "new");
  assert.deepEqual(calls, [true, false]);
});
