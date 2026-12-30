import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it, type TestContext } from "node:test";
import { flush } from "../test-fixtures/previewTestkit.ts";
import { loadUrlAllowingRedirects, navigateHistoryAndWait, reloadAndWait } from "./loadUrlAllowingRedirects.ts";
import { makeNavigationProbe } from "./previewNavigation.ts";

const now = () => 1_000;
const url = "https://slow-spa.example/app";
const guest = (methods: object) => Object.assign(new EventEmitter(), methods) as unknown as Electron.WebContents;
const pending = async (promise: Promise<void>, turns = 10) => {
  await flush(turns);
  return Promise.race([promise, "pending"]);
};

function slowLoad(t: TestContext) {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const { promise, resolve, reject } = Promise.withResolvers<void>();
  const calls: string[] = [];
  const wc = guest({
    loadURL(request: string) {
      calls.push(`loadURL ${request}`);
      return promise;
    },
    stop() {
      calls.push("stop");
      reject(Object.assign(new Error("ERR_ABORTED (-3)"), { errno: -3, code: "ERR_ABORTED" }));
    },
  });
  const loading = loadUrlAllowingRedirects(wc, url, 31_000, now);
  const commit = () => {
    wc.emit("did-start-navigation", { isMainFrame: true, isSameDocument: false, url });
    wc.emit("did-navigate", {}, url, 200);
  };
  return { wc, calls, loading, commit, finish: resolve };
}

it("a committed slow page settles as landed by the deadline instead of hanging on its load event", async t => {
  const { wc, calls, loading, commit } = slowLoad(t);
  commit();
  assert.equal(await pending(loading), "pending");
  t.mock.timers.tick(30_000);
  assert.equal(await pending(loading), undefined);
  assert.deepEqual(calls, [`loadURL ${url}`]);
  assert.deepEqual(wc.eventNames(), []);
});

it("a load that never commits is stopped at the deadline and rejects, so the tab is not left mid-navigation", async t => {
  const { calls, loading } = slowLoad(t);
  t.mock.timers.tick(30_000);
  await assert.rejects(pending(loading), /did not commit/);
  assert.deepEqual(calls, [`loadURL ${url}`, "stop"]);
});

it("a load that finishes in time answers at once and leaves no timer behind", async t => {
  const { calls, loading, commit, finish } = slowLoad(t);
  commit();
  finish();
  assert.equal(await pending(loading), undefined);
  t.mock.timers.tick(60_000);
  assert.deepEqual(calls, [`loadURL ${url}`]);
});

function reload(hard = false, deadline = 6_000) {
  const calls: string[] = [];
  const wc = guest({ reload: () => calls.push("reload"), reloadIgnoringCache: () => calls.push("reloadIgnoringCache") });
  return { wc, calls, done: reloadAndWait(wc, hard, deadline, now) };
}

it("reloadAndWait reloads the guest itself and answers on the reload's commit", async () => {
  const { wc, calls, done } = reload();
  assert.deepEqual(calls, ["reload"]);
  assert.equal(await pending(done, 5), "pending");
  wc.emit("did-navigate", {}, "https://app.example/", 200);
  await done;
  assert.equal(wc.listenerCount("did-navigate"), 0);

  const hard = reload(true);
  assert.deepEqual(hard.calls, ["reloadIgnoringCache"]);
  hard.wc.emit("did-fail-load", {}, -105, "name not resolved", "https://app.example/", true);
  await hard.done;
});

it("reloadAndWait rejects when the guest is destroyed or the reload never commits", async () => {
  const { wc, done } = reload();
  wc.emit("did-fail-load", {}, -3, "aborted", "https://app.example/", true);
  wc.emit("destroyed");
  await assert.rejects(done, /destroyed/);
  await assert.rejects(reload(false, 1_060).done, /did not commit/);
});

describe("navigateHistoryAndWait", () => {
  const unload = () => new Event("will-prevent-unload", { cancelable: true });
  const history = (go: () => void) => guest({
    navigationHistory: { canGoBack: () => true, canGoForward: () => true, goBack: go, goForward: go },
  });
  it("does not miss a commit in the same turn as goBack()", async () => {
    for (const event of ["did-navigate", "did-navigate-in-page"]) {
      const wc = history(() => wc.emit(event, {}, "https://a.example/", true));
      await navigateHistoryAndWait(wc, "back");
      assert.deepEqual(wc.eventNames(), []);
    }
  });
  it("answers long before the deadline when the page keeps its document", async () => {
    const wc = history(() => wc.emit("will-prevent-unload", unload()));
    await assert.rejects(navigateHistoryAndWait(wc, "forward"), /history forward blocked: the page's beforeunload/);
    assert.deepEqual(wc.eventNames(), []);
  });
  it("keeps waiting when a listener leaves the page anyway, whichever listener runs first", async t => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const leave = (event: { preventDefault(): void }) => event.preventDefault();
    for (const leaveFirst of [true, false]) {
      const wc = history(() => {});
      if (leaveFirst) wc.on("will-prevent-unload", leave);
      const waiting = navigateHistoryAndWait(wc, "back");
      if (!leaveFirst) wc.on("will-prevent-unload", leave);
      wc.emit("will-prevent-unload", unload());
      t.mock.timers.tick(1_000);
      assert.equal(await pending(waiting, 30), "pending");
      wc.emit("did-navigate", {}, "https://a.example/");
      await waiting;
    }
  });
});

it("a hung page's script is ended only while the caller may still act", async () => {
  for (const inTime of [false, true]) {
    const sent: string[] = [];
    const probe = makeNavigationProbe({
      async sendCommand(method) {
        sent.push(method);
        return method === "Runtime.evaluate" ? new Promise<never>(() => {}) : {};
      },
    });
    await probe.beforeNavigation(() => true, () => inTime);
    if (inTime) await new Promise(resolve => setImmediate(resolve));
    assert.deepEqual(sent, inTime ? ["Runtime.evaluate", "Runtime.terminateExecution"] : ["Runtime.evaluate"]);
  }
});
