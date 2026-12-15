import assert from "node:assert/strict";
import { test } from "node:test";
import { quitDialogText, quitPrompt } from "./quitPrompt.ts";

// Final review 570fbc8bc4 finding 4: an unreadable count must not let quit stop work unasked.
test("quit asks for busy threads and when the count cannot be read; only a confirmed zero skips it", () => {
  // The English fallback names the machine as its platform does (i18n/desktopText.ts).
  const machine = process.platform === "darwin" ? "this Mac" : process.platform === "win32" ? "this PC" : "this computer";
  assert.deepEqual(quitPrompt({ ask: true, ownedLive: true, work: { busyThreads: 2 } }), { kind: "count", busyThreads: 2 });
  assert.deepEqual(quitPrompt({ ask: true, ownedLive: true, work: null }), { kind: "unknown" });
  assert.deepEqual(quitPrompt({ ask: true, ownedLive: true, work: { busyThreads: 0 } }), { kind: "none" });
  assert.deepEqual(quitPrompt({ ask: true, ownedLive: false, work: null }), { kind: "none" }, "an attached or dead host: nothing of ours stops");
  assert.deepEqual(quitPrompt({ ask: false, ownedLive: true, work: { busyThreads: 3 } }), { kind: "none" }, "a signal-driven quit cannot ask");
  assert.equal(quitDialogText({ kind: "count", busyThreads: 1 }).message, `1 thread running on ${machine} will stop`);
  assert.equal(quitDialogText({ kind: "count", busyThreads: 3 }).message, `3 threads running on ${machine} will stop`);
  assert.match(quitDialogText({ kind: "unknown" }).detail, /could not check/);
});
