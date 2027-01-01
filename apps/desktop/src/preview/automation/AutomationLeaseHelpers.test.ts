// discipline-allow: test-bloat-ratio it covers AutomationFocusEmulation.ts, which was split from that module
// Concurrency & sanitization guards for AutomationLeaseHelpers: focus-emulation races and pending dialog URL redaction.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { REDACTION_REPLACEMENT, redactText } from "@goat2/secret-redaction";
import { createDeliverySessions } from "./DeliverySession.ts";
import {
  enableLeaseFocusEmulation,
  endKeptFocusEmulation,
  focusEmulationClaim,
  focusEmulationClaimCount,
  releaseLeaseFocusEmulation,
} from "./AutomationFocusEmulation.ts";
import { maskPendingDialogForThread } from "./AutomationLeaseHelpers.ts";

function settlesWithin<T>(promise: Promise<T>, ms = 5_000): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const watchdog = new Promise<never>((_, reject) => {
    // discipline-allow: test-fixed-sleep watchdog only turns a hang into a failure
    timer = setTimeout(() => reject(new Error(`still pending after ${ms} ms`)), ms);
  });
  return Promise.race([promise, watchdog]).finally(() => clearTimeout(timer));
}
const flush = () => new Promise((resolve) => setImmediate(resolve));

function orderedDebuggee() {
  const sent: Array<{ readonly enabled: boolean; outcome: "pending" | "applied" | "rejected"; resolve: () => void; reject: () => void }> = [];
  return {
    sent,
    session: {
      send: (_method: string, params?: Record<string, unknown>): Promise<unknown> =>
        new Promise<unknown>((resolve, reject) => {
          const cmd = {
            enabled: params?.["enabled"] === true,
            outcome: "pending" as "pending" | "applied" | "rejected",
            resolve: () => { cmd.outcome = "applied"; resolve({}); },
            reject: () => { cmd.outcome = "rejected"; reject(new Error("refused")); },
          };
          sent.push(cmd);
        }),
    },
    answerPending: () => { for (const c of sent) if (c.outcome === "pending") c.resolve(); },
    emulated: () => sent.filter((c) => c.outcome === "applied").at(-1)?.enabled ?? false,
  };
}

test("focus emulation skips/rolls back on open dialog and bounds hung commands", async () => {
  const d1 = orderedDebuggee();
  assert.equal(await settlesWithin(enableLeaseFocusEmulation(d1.session, () => true, { hasOpen: () => true })), false);
  assert.equal(d1.sent.length, 0);

  let openDialog: (() => void) | undefined;
  const enabling = enableLeaseFocusEmulation(d1.session, () => true, {
    hasOpen: () => false,
    waitForOpen: () => ({ promise: new Promise<unknown>((r) => { openDialog = () => r({}); }), cancel: () => undefined }),
  });
  await flush();
  openDialog?.();
  assert.equal(await settlesWithin(enabling), false);
  d1.answerPending();
  await flush();
  assert.equal(d1.emulated(), false);
});

test("replaced/concurrent lease focus emulation never leaks claims or disables live replacement", async () => {
  const d = orderedDebuggee();
  const replaced = focusEmulationClaim("tab_1");
  const replacement = focusEmulationClaim("tab_1");
  assert.equal(await settlesWithin(enableLeaseFocusEmulation(d.session, () => true, undefined, 20, replaced)), false);
  const enabling = enableLeaseFocusEmulation(d.session, () => true, undefined, 5_000, replacement);
  await flush();
  d.answerPending();
  assert.equal(await settlesWithin(enabling), true);
  await flush();
  assert.equal(d.emulated(), true);
  assert.equal(focusEmulationClaimCount("tab_1"), 1);
  releaseLeaseFocusEmulation(d.session, replacement, true);
  d.answerPending();
  assert.equal(d.emulated(), true, "an editor the agent opened stays open for its next call");
  assert.equal(focusEmulationClaimCount("tab_1"), 0);
  endKeptFocusEmulation("tab_1");
  d.answerPending();
  assert.equal(d.emulated(), false, "the person takes the tab");

  const next = focusEmulationClaim("tab_1");
  next.acquire();
  releaseLeaseFocusEmulation(d.session, next);
  d.answerPending();
  assert.equal(d.emulated(), false);
});

test("G2-BRW-3: maskPendingDialogForThread strips credentials/query/fragment and redacts learned secrets", () => {
  const sessions = createDeliverySessions({ redactText, replacement: REDACTION_REPLACEMENT });
  sessions.remember("t-dlg", ["PathSecretToken42"], []);
  const sanitized = maskPendingDialogForThread(sessions, "t-dlg", {
    seq: 4, type: "confirm", message: "Proceed?", origin: "https://Sub.App.Example:443",
    url: "https://user:pw@Sub.App.Example:443/pay/PathSecretToken42?api_key=query-secret#frag-secret",
  });
  assert.equal(sanitized.origin, "https://sub.app.example");
  assert.ok(sanitized.url?.startsWith("https://sub.app.example/pay/"));
  for (const s of ["query-secret", "frag-secret", "user:pw", "PathSecretToken42"]) assert.ok(!sanitized.url?.includes(s));

  const omitted = maskPendingDialogForThread(sessions, "t-dlg", {
    seq: 5, type: "prompt", message: "Name?", origin: "not-a-valid-origin", url: "data:text/html,raw-secret-payload",
  });
  assert.deepEqual(omitted, { seq: 5, type: "prompt", message: "Name?" });
});
