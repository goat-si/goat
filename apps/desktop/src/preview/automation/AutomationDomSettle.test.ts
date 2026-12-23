// domSettle on the port: a JavaScript dialog ends it at once, a replaced document is watched again, and a page that
// answers nothing (its isolated world cannot even be made) still ends with timeoutMs.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { ActionContext } from "./AutomationActions.ts";
import type { AgentTabRef } from "./AutomationPort.ts";
import { createWitnessActions } from "./AutomationWitnessActions.ts";

const REF: AgentTabRef = { threadId: "env:thread", tabId: "tab-1", generation: 1 };
const ARGS = { quietMs: 80, noisyCeilingMs: 600, timeoutMs: 1_500 };
const never = <T>() => new Promise<T>(() => undefined);

const portWith = (tabs: Record<string, unknown>) =>
  createWitnessActions({ tabs, live: () => ({ tab: { surfaceGeneration: 1 }, state: {} }) } as unknown as ActionContext);

test("an open dialog is refused before anything runs, and one that opens mid-wait ends the wait", async () => {
  let runs = 0;
  const open = portWith({ hasOpenDialog: () => true, runInPage: async () => ((runs += 1), { value: null }) });
  assert.equal(((await open.domSettle(REF, ARGS)) as { reason: string }).reason, "unavailable");
  assert.equal(runs, 0);

  let cancelled = 0;
  let show: (dialog: unknown) => void = () => undefined;
  const opens = portWith({
    hasOpenDialog: () => false,
    waitForDialogOpen: () => ({ promise: new Promise((resolve) => { show = resolve; }), cancel: () => { cancelled += 1; } }),
    runInPage: () => (queueMicrotask(() => show({ type: "confirm", message: "?" })), never()),
  });
  const started = performance.now();
  assert.equal(((await opens.domSettle(REF, ARGS)) as { reason: string }).reason, "unavailable");
  assert.ok(performance.now() - started < 1_000, "the dialog ends the wait");
  assert.equal(cancelled, 1);
});

test("a page that answers nothing ends as timeout, and a replaced document is watched again", async () => {
  const stuck = portWith({ runInPage: () => never() });
  const started = performance.now();
  const late = (await stuck.domSettle(REF, { ...ARGS, timeoutMs: 100 })) as { status: string; settled: boolean };
  assert.deepEqual([late.status, late.settled], ["timeout", false]);
  assert.ok(performance.now() - started < 1_000);

  const answers: unknown[] = ["unavailable", { value: { status: "settled", mutations: 3 } }];
  const replaced = portWith({ runInPage: async () => answers.shift() ?? { value: null } });
  const settled = (await replaced.domSettle(REF, ARGS)) as { status: string; mutations: number };
  assert.deepEqual([settled.status, settled.mutations], ["settled", 3]);
});

test("a passed deadline sends nothing, and an answer the page made up is not passed on", async () => {
  let runs = 0;
  const port = portWith({ runInPage: async () => ((runs += 1), { value: { status: "settled <b>", mutations: -1, text: "page text" } }) });
  assert.equal(((await port.domSettle(REF, ARGS, { deadlineAt: performance.now() })) as { reason: string }).reason, "expired");
  assert.equal(runs, 0);
  assert.equal(((await port.domSettle(REF, ARGS)) as { reason: string }).reason, "unavailable");
});
