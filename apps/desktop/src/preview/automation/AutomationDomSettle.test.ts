import assert from "node:assert/strict";
import { describe, it, test } from "node:test";
import { createNetworkIdleTracker, NETWORK_QUIET_MS } from "./AutomationNetworkIdle.ts";
import type { ActionContext } from "./AutomationActions.ts";
import type { AgentTabRef } from "./AutomationPort.ts";
import { createWitnessActions } from "./AutomationWitnessActions.ts";
import { heldBack } from "../../screen/ScreenTabChallenge.ts";

const REF: AgentTabRef = { threadId: "env:thread", tabId: "tab-1", generation: 1 };
const never = () => new Promise<never>(() => undefined);
function settle(tabs: Record<string, unknown>, timeoutMs = 1_500, deadline?: { deadlineAt: number }) {
  const live = () => ({ tab: { surfaceGeneration: 1 }, state: {} });
  const port = createWitnessActions({ tabs, live } as unknown as ActionContext);
  return port.domSettle(REF, { quietMs: 80, noisyCeilingMs: 600, timeoutMs }, deadline);
}

test("an open dialog is refused before anything runs, and one that opens mid-wait ends the wait", async (t) => {
  const runInPage = t.mock.fn(async () => ({ value: null }));
  assert.partialDeepStrictEqual(await settle({ hasOpenDialog: () => true, runInPage }), { reason: "unavailable" });
  assert.equal(runInPage.mock.callCount(), 0);
  const dialog = Promise.withResolvers<unknown>();
  const cancel = t.mock.fn();
  const started = performance.now();
  const result = await settle({
    hasOpenDialog: () => false,
    waitForDialogOpen: () => ({ promise: dialog.promise, cancel }),
    runInPage: () => {
      queueMicrotask(() => dialog.resolve({ type: "confirm", message: "?" }));
      return never();
    },
  });
  assert.partialDeepStrictEqual(result, { reason: "unavailable" });
  assert.ok(performance.now() - started < 1_000);
  assert.equal(cancel.mock.callCount(), 1);
});

test("a page that cannot be looked at for a CAPTCHA says why, and is never taken for one without", async () => {
  for (const [tabs, found] of [
    [{ hasOpenDialog: () => true, runInPage: never }, "dialog_open"], [{ runInPage: async () => "devtools_open" }, "devtools_open"],
    [{ runInPage: async () => null }, "unavailable"], [{ runInPage: async () => ({ value: {} }) }, "unavailable"], [{ runInPage: async () => ({ value: null }) }, "unavailable"], [{ runInPage: async () => ({ value: false }) }, null],
  ] as const) {
    const port = createWitnessActions({ tabs, live: () => ({ tab: {}, state: {} }) } as unknown as ActionContext);
    for (const extra of [{}, { emulation: { reset: true } }]) assert.equal(await heldBack(port, { op: "click", ...extra }, REF, Infinity, () => 0), found);
    assert.equal(await heldBack(port, { op: "emulate", emulation: { reset: true } }, REF, Infinity, () => 0), null);
  }
});

test("a page that answers nothing ends as timeout, and a replaced document is watched again", async () => {
  const started = performance.now();
  assert.partialDeepStrictEqual(await settle({ runInPage: never }, 100), { status: "timeout", settled: false });
  assert.ok(performance.now() - started < 1_000);
  const answers = ["unavailable", { value: { status: "settled", mutations: 3 } }];
  const result = await settle({ runInPage: async () => answers.shift() ?? { value: null } });
  assert.partialDeepStrictEqual(result, { status: "settled", mutations: 3 });
});

test("a passed deadline sends nothing, and an answer the page made up is not passed on", async (t) => {
  const runInPage = t.mock.fn(async () => ({ value: { status: "settled <b>", mutations: -1, text: "page text" } }));
  assert.partialDeepStrictEqual(await settle({ runInPage }, 1_500, { deadlineAt: performance.now() }), { reason: "expired" });
  assert.equal(runInPage.mock.callCount(), 0);
  assert.partialDeepStrictEqual(await settle({ runInPage }), { reason: "unavailable" });
});

const main = "main-frame";
const navigated = (loaderId = "l1", url = "https://app.test/") => ["Page.frameNavigated", { frame: { id: main, loaderId, url } }] as const;
const sent = (requestId: string, over: Record<string, unknown> = {}) =>
  ["Network.requestWillBeSent", { requestId, frameId: main, loaderId: "l1", type: "Fetch", request: { url: "https://app.test/data" }, ...over }] as const;

describe("network idle tracker", () => {
  it("is quiet only half a second after the last request ended", () => {
    const idle = createNetworkIdleTracker(0, true);
    idle.feed(...navigated(), 0);
    idle.feed(...sent("r1"), 100);
    assert.equal(idle.state(5_000), "busy");
    idle.feed("Network.loadingFinished", { requestId: "r1" }, 5_000);
    assert.equal(idle.state(5_000 + NETWORK_QUIET_MS - 1), "busy");
    assert.equal(idle.state(5_000 + NETWORK_QUIET_MS), "quiet");
    idle.feed(...sent("r2"), 6_000);
    idle.feed("Network.loadingFailed", { requestId: "r2" }, 6_100);
    assert.equal(idle.state(6_600), "quiet");
  });
  it("counts the main frame and the page's origin, not streams, workers or other sites' frames", () => {
    const idle = createNetworkIdleTracker(0, true);
    idle.feed(...navigated(), 0);
    idle.feed(...sent("stream", { type: "EventSource" }), 0);
    idle.feed(...sent("worker", { frameId: undefined }), 0);
    idle.feed(...sent("ad", { frameId: "ad-frame", request: { url: "https://ads.test/x" } }), 0);
    idle.feed(...sent("data", { request: { url: "data:text/plain,x" } }), 0);
    assert.equal(idle.state(1_000), "quiet");
    idle.feed(...sent("own", { frameId: "child", request: { url: "https://app.test/child" } }), 1_000);
    assert.equal(idle.state(9_000), "busy");
    idle.feed("Page.frameDetached", { frameId: "child", reason: "swap" }, 9_000);
    assert.equal(idle.state(9_000), "quiet");
  });
  it("drops the requests of the previous document", () => {
    const idle = createNetworkIdleTracker(0, true);
    idle.feed(...navigated(), 0);
    idle.feed(...sent("old"), 0);
    idle.feed(...sent("new", { loaderId: "l2" }), 900);
    idle.feed(...navigated("l2"), 1_000);
    assert.equal(idle.state(2_000), "busy", "the new document's own request is still open");
    idle.feed("Network.loadingFinished", { requestId: "new" }, 2_000);
    assert.equal(idle.state(2_500), "quiet");
  });
  it("never calls a page idle whose earlier requests it could not see", () => {
    const idle = createNetworkIdleTracker(0, false);
    idle.seed({ id: main, url: "https://app.test/" });
    assert.equal(idle.state(60_000), "incomplete");
    idle.feed(...navigated("l2"), 60_000);
    assert.equal(idle.state(60_500), "quiet");
  });
});
