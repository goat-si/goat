// Focus emulation for CDP leases: a paused confirm()/prompt() blocks the renderer, so enabling focus emulation must
// never wedge the lease that an automation action (dialog answer, click, key) is waiting for.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { enableLeaseFocusEmulation, focusEmulationOwnership } from "./AutomationLeaseHelpers.ts";

type Call = readonly [string, Record<string, unknown> | undefined];

/** A debuggee whose commands stay pending until the test answers them (a renderer paused on a JS dialog). */
function pausedDebuggee() {
  const sent: Call[] = [];
  const pending: Array<(value: unknown) => void> = [];
  return {
    sent,
    answerAll: () => {
      for (const resolve of pending.splice(0)) resolve({});
    },
    session: {
      send: (method: string, params?: Record<string, unknown>): Promise<unknown> => {
        sent.push([method, params]);
        return new Promise<unknown>((resolve) => pending.push(resolve));
      },
    },
  };
}

/** Turns a hang into a test failure; the code under test settles long before it would fire. */
function settlesWithin<T>(promise: Promise<T>, ms = 5_000): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const watchdog = new Promise<never>((_, reject) => {
    // discipline-allow: test-fixed-sleep watchdog only turns a hang into a failure; no result is read after it
    timer = setTimeout(() => reject(new Error(`still pending after ${ms} ms`)), ms);
  });
  return Promise.race([promise, watchdog]).finally(() => clearTimeout(timer));
}

const flush = () => new Promise((resolve) => setImmediate(resolve));

test("focus emulation is skipped while a JS dialog is open, so the lease never waits on the paused renderer", async () => {
  const debuggee = pausedDebuggee();
  const enabled = await settlesWithin(
    enableLeaseFocusEmulation(debuggee.session, () => true, { hasOpen: () => true }),
  );
  assert.equal(enabled, false);
  assert.deepEqual(debuggee.sent, [], "no Emulation command may be sent into a renderer paused on a dialog");
});

test("a dialog opening while focus emulation is in flight settles the lease and rolls emulation back when it lands", async () => {
  const debuggee = pausedDebuggee();
  let openDialog: (() => void) | undefined;
  let cancelled = false;
  const enabling = enableLeaseFocusEmulation(debuggee.session, () => true, {
    hasOpen: () => false,
    waitForOpen: () => ({
      promise: new Promise<unknown>((resolve) => {
        openDialog = () => resolve({});
      }),
      cancel: () => {
        cancelled = true;
      },
    }),
  });
  await flush();
  assert.deepEqual(debuggee.sent, [["Emulation.setFocusEmulationEnabled", { enabled: true }]]);
  openDialog?.();
  assert.equal(await settlesWithin(enabling), false);
  assert.equal(cancelled, true, "the dialog waiter is released once the race settles");
  // The dialog is answered and the renderer finally applies the enable: nobody owns it, so it is turned off again.
  debuggee.answerAll();
  await flush();
  assert.deepEqual(debuggee.sent.at(-1), ["Emulation.setFocusEmulationEnabled", { enabled: false }]);
});

test("a focus emulation command that never answers is bounded by its timeout", async () => {
  const debuggee = pausedDebuggee();
  const enabled = await settlesWithin(enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 20));
  assert.equal(enabled, false);
  debuggee.answerAll();
  await flush();
  assert.deepEqual(debuggee.sent, [
    ["Emulation.setFocusEmulationEnabled", { enabled: true }],
    ["Emulation.setFocusEmulationEnabled", { enabled: false }],
  ]);
});

test("focus emulation that answers in time stays on for a live lease", async () => {
  const sent: Call[] = [];
  const session = { send: async (method: string, params?: Record<string, unknown>) => void sent.push([method, params]) };
  assert.equal(await enableLeaseFocusEmulation(session, () => true, { hasOpen: () => false }), true);
  assert.deepEqual(sent, [["Emulation.setFocusEmulationEnabled", { enabled: true }]]);
});

test("a late enable from a replaced lease never turns off the focus emulation the replacement turned on", async () => {
  // Both leases drive the same tab's debugger, which runs commands in the order they were sent.
  const debuggee = pausedDebuggee();
  const replaced = focusEmulationOwnership("tab_1");
  const replacement = focusEmulationOwnership("tab_1");
  assert.equal(await settlesWithin(enableLeaseFocusEmulation(debuggee.session, () => false, undefined, 20, replaced)), false);
  const enabling = enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 5_000, replacement);
  await flush();
  // The renderer applies both enables in order; the replaced lease's rollback must not undo the live one.
  debuggee.answerAll();
  assert.equal(await settlesWithin(enabling), true);
  await flush();
  assert.deepEqual(debuggee.sent, [
    ["Emulation.setFocusEmulationEnabled", { enabled: true }],
    ["Emulation.setFocusEmulationEnabled", { enabled: true }],
  ]);
  assert.equal(replacement.owns(), true);
  assert.equal(replaced.owns(), false);
  replacement.release();
});

test("an abandoned enable is still turned off when no later lease enabled focus emulation", async () => {
  const debuggee = pausedDebuggee();
  const abandoned = focusEmulationOwnership("tab_2");
  assert.equal(await settlesWithin(enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 20, abandoned)), false);
  // A later lease that skipped emulation (a dialog was open) claims nothing.
  assert.equal(await enableLeaseFocusEmulation(debuggee.session, () => true, { hasOpen: () => true }, 5_000, focusEmulationOwnership("tab_2")), false);
  debuggee.answerAll();
  await flush();
  assert.deepEqual(debuggee.sent.at(-1), ["Emulation.setFocusEmulationEnabled", { enabled: false }]);
});
