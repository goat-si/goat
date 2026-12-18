// Focus emulation for CDP leases: a paused confirm()/prompt() blocks the renderer, so enabling focus emulation must
// never wedge the lease that an automation action (dialog answer, click, key) is waiting for.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { REDACTION_REPLACEMENT, redactText } from "@goat2/secret-redaction";
import { createDeliverySessions } from "./DeliverySession.ts";
import {
  enableLeaseFocusEmulation,
  focusEmulationClaim,
  focusEmulationClaimCount,
  maskPendingDialogForThread,
  observeOpenDialogFastPath,
  releaseLeaseFocusEmulation,
} from "./AutomationLeaseHelpers.ts";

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

/** A debugger that applies the commands it answers in the order they were sent, answering each when the test says. */
function orderedDebuggee() {
  const sent: Array<{ readonly enabled: boolean; outcome: "pending" | "applied" | "rejected"; resolve: () => void; reject: () => void }> = [];
  return {
    sent,
    session: {
      send: (_method: string, params?: Record<string, unknown>): Promise<unknown> =>
        new Promise<unknown>((resolve, reject) => {
          const command = {
            enabled: params?.["enabled"] === true,
            outcome: "pending" as "pending" | "applied" | "rejected",
            resolve: () => {
              command.outcome = "applied";
              resolve({});
            },
            reject: () => {
              command.outcome = "rejected";
              reject(new Error("refused"));
            },
          };
          sent.push(command);
        }),
    },
    answerPending: () => {
      for (const command of sent) if (command.outcome === "pending") command.resolve();
    },
    /** Focus emulation as the page ends up once every answered command applied in send order. */
    emulated: () => sent.filter((command) => command.outcome === "applied").at(-1)?.enabled ?? false,
  };
}

test("a late enable from a replaced lease never turns off the focus emulation the replacement turned on", async () => {
  const debuggee = orderedDebuggee();
  const replaced = focusEmulationClaim("tab_1");
  const replacement = focusEmulationClaim("tab_1");
  assert.equal(await settlesWithin(enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 20, replaced)), false);
  const enabling = enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 5_000, replacement);
  await flush();
  debuggee.answerPending();
  assert.equal(await settlesWithin(enabling), true);
  await flush();
  assert.equal(debuggee.emulated(), true, "the replacement keeps focus emulation");
  assert.equal(focusEmulationClaimCount("tab_1"), 1);
  releaseLeaseFocusEmulation(debuggee.session, replacement);
  debuggee.answerPending();
  assert.equal(debuggee.emulated(), false);
  assert.equal(focusEmulationClaimCount("tab_1"), 0);
});

for (const order of ["the old enable lands first", "the replacement is refused first"] as const) {
  test(`focus emulation ends off when a replacement's enable is refused and ${order}`, async () => {
    const tabId = `tab_refused_${order.length}`;
    const debuggee = orderedDebuggee();
    assert.equal(await settlesWithin(enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 20, focusEmulationClaim(tabId))), false);
    const oldEnable = debuggee.sent[0]!;
    const enabling = enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 5_000, focusEmulationClaim(tabId));
    await flush();
    const replacementEnable = debuggee.sent.findLast((command) => command.enabled)!;
    if (order === "the old enable lands first") {
      oldEnable.resolve();
      replacementEnable.reject();
    } else {
      replacementEnable.reject();
      oldEnable.resolve();
    }
    assert.equal(await settlesWithin(enabling), false);
    debuggee.answerPending();
    await flush();
    assert.equal(debuggee.emulated(), false, "no lease holds focus emulation, so it must end off");
    assert.equal(focusEmulationClaimCount(tabId), 0);
  });
}

test("focus emulation stays on while a lease from another automation port on the tab still holds it", async () => {
  const debuggee = orderedDebuggee();
  const first = focusEmulationClaim("tab_ports");
  const second = focusEmulationClaim("tab_ports");
  const enabling = Promise.all([
    enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 5_000, first),
    enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 5_000, second),
  ]);
  await flush();
  debuggee.answerPending();
  assert.deepEqual(await settlesWithin(enabling), [true, true]);
  releaseLeaseFocusEmulation(debuggee.session, second);
  debuggee.answerPending();
  assert.equal(debuggee.emulated(), true, "the first lease is still live");
  releaseLeaseFocusEmulation(debuggee.session, first);
  debuggee.answerPending();
  assert.equal(debuggee.emulated(), false);
  assert.equal(focusEmulationClaimCount("tab_ports"), 0);
});

test("an enable that never answers leaves no claim behind", async () => {
  const debuggee = orderedDebuggee();
  assert.equal(await settlesWithin(enableLeaseFocusEmulation(debuggee.session, () => true, undefined, 20, focusEmulationClaim("tab_silent"))), false);
  assert.equal(focusEmulationClaimCount("tab_silent"), 0);
  // A lease that skipped emulation because a dialog was open claims nothing either.
  assert.equal(await enableLeaseFocusEmulation(debuggee.session, () => true, { hasOpen: () => true }, 5_000, focusEmulationClaim("tab_silent")), false);
  assert.equal(focusEmulationClaimCount("tab_silent"), 0);
  debuggee.answerPending();
  assert.equal(debuggee.emulated(), false);
});

test("G2-BRW-3: maskPendingDialogForThread sanitizes query/fragment secrets, normalizes origin, and omits unparseable URLs", () => {
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  sessions.remember("t-dlg", ["PathSecretToken42"], []);

  const sanitized = maskPendingDialogForThread(sessions, "t-dlg", {
    seq: 4,
    type: "confirm",
    message: "Proceed?",
    origin: "https://Sub.App.Example:443",
    url: "https://user:pw@Sub.App.Example:443/pay/PathSecretToken42?api_key=query-secret#frag-secret",
  });
  assert.equal(sanitized.seq, 4);
  assert.equal(sanitized.type, "confirm");
  assert.equal(sanitized.origin, "https://sub.app.example");
  assert.ok(sanitized.url?.startsWith("https://sub.app.example/pay/"));
  assert.ok(!sanitized.url?.includes("query-secret"));
  assert.ok(!sanitized.url?.includes("frag-secret"));
  assert.ok(!sanitized.url?.includes("user:pw"));
  assert.ok(!sanitized.url?.includes("PathSecretToken42"));

  // Unparseable / non-HTTP(S) strings must be omitted cleanly without exposing raw input.
  const omitted = maskPendingDialogForThread(sessions, "t-dlg", {
    seq: 5,
    type: "prompt",
    message: "Name?",
    origin: "not-a-valid-origin",
    url: "data:text/html,raw-secret-payload",
  });
  assert.deepEqual(omitted, { seq: 5, type: "prompt", message: "Name?" });
});

test("G2-BRW-3: observeOpenDialogFastPath preserves sanitized dialog origin/url additively and keeps backward compatibility when absent", async () => {
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  sessions.remember("t-obs", ["CookiePathSecret99"], []);

  const baseState = {
    tabId: "tab-obs",
    webContentsId: 404,
    navStatus: { kind: "Success" as const, url: "https://top.example/checkout?top=1", title: "Checkout" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system" as const,
    audioMuted: false,
    audible: false,
    controller: "agent" as const,
    capturing: false,
    updatedAt: "2026-12-19T00:00:00.000Z",
  };

  const withFrame = await observeOpenDialogFastPath({
    ref: { threadId: "t-obs", tabId: "tab-obs", generation: 1 },
    threadKey: "t-obs",
    surfaceGeneration: 2,
    isPopup: false,
    fallbackUrl: "https://top.example/checkout",
    state: baseState,
    dialog: {
      seq: 11,
      type: "confirm",
      message: "Confirm payment?",
      url: "https://Widget.Example.COM:443/embed/CookiePathSecret99?token=leak-me#hash-leak",
    },
    sessions,
  });
  assert.equal("kind" in withFrame, false);
  if (!("kind" in withFrame)) {
    const dlg = withFrame.dialog as { seq?: number; type: string; message: string; origin?: string; url?: string } | undefined;
    assert.equal(dlg?.seq, 11);
    assert.equal(dlg?.type, "confirm");
    assert.equal(dlg?.origin, "https://widget.example.com");
    assert.ok(dlg?.url?.startsWith("https://widget.example.com/embed/"));
    assert.ok(!dlg?.url?.includes("leak-me"));
    assert.ok(!dlg?.url?.includes("hash-leak"));
    assert.ok(!dlg?.url?.includes("CookiePathSecret99"));
  }

  // Backward compatibility: unparseable dialog url/origin omitted cleanly.
  const withoutOrigin = await observeOpenDialogFastPath({
    ref: { threadId: "t-obs", tabId: "tab-obs", generation: 1 },
    threadKey: "t-obs",
    surfaceGeneration: 2,
    isPopup: false,
    fallbackUrl: "https://top.example/checkout",
    state: baseState,
    dialog: {
      seq: 12,
      type: "alert",
      message: "Notice",
      url: "javascript:alert('secret')",
      origin: "bad-origin",
    },
    sessions,
  });
  assert.equal("kind" in withoutOrigin, false);
  if (!("kind" in withoutOrigin)) {
    const dlg = withoutOrigin.dialog as Record<string, unknown> | undefined;
    assert.equal(dlg?.["seq"], 12);
    assert.equal(dlg?.["type"], "alert");
    assert.equal("origin" in (dlg ?? {}), false);
    assert.equal("url" in (dlg ?? {}), false);
  }

  // maxUrlChars: 0 must omit origin/url cleanly instead of emitting empty strings.
  const zeroUrlCap = await observeOpenDialogFastPath({
    ref: { threadId: "t-obs", tabId: "tab-obs", generation: 1 },
    threadKey: "t-obs",
    surfaceGeneration: 2,
    isPopup: false,
    fallbackUrl: "https://top.example/checkout",
    state: baseState,
    dialog: { seq: 13, type: "confirm", message: "Zero cap?", url: "https://widget.example.com/step" },
    requestedLimits: { maxUrlChars: 0 },
    sessions,
  });
  assert.equal("kind" in zeroUrlCap, false);
  if (!("kind" in zeroUrlCap)) {
    const dlg = zeroUrlCap.dialog as Record<string, unknown> | undefined;
    assert.equal("origin" in (dlg ?? {}), false);
    assert.equal("url" in (dlg ?? {}), false);
  }
});
