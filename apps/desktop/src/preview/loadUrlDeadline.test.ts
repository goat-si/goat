import { strict as assert } from "node:assert";
import { EventEmitter } from "node:events";
import { mock, test } from "node:test";
import { loadUrlAllowingRedirects } from "./loadUrlAllowingRedirects.ts";

// A slow single-page app: loadURL() answers on the page's load event, which a page with a pending request never
// fires. The navigation is bounded by the caller's deadline: a committed document counts as landed, an uncommitted
// load is stopped, and either way the tab is left usable.
const URL_A = "https://slow-spa.example/app";

function slowGuest() {
  const events = new EventEmitter();
  const calls: string[] = [];
  let finishLoad: () => void = () => undefined;
  let failLoad: (error: unknown) => void = () => undefined;
  const wc = Object.assign(events, {
    loadURL: (url: string) => {
      calls.push(`loadURL ${url}`);
      return new Promise<void>((resolve, reject) => {
        finishLoad = resolve;
        failLoad = reject;
      });
    },
    stop: () => {
      calls.push("stop");
      failLoad(Object.assign(new Error("ERR_ABORTED (-3)"), { errno: -3, code: "ERR_ABORTED" }));
    },
  });
  const commit = () => {
    events.emit("did-start-navigation", { isMainFrame: true, isSameDocument: false, url: URL_A });
    events.emit("did-navigate", {}, URL_A, 200);
  };
  return { wc: wc as unknown as Electron.WebContents, events, calls, commit, finish: () => finishLoad() };
}

async function settleState(promise: Promise<void>): Promise<"pending" | "resolved" | Error> {
  let state: "pending" | "resolved" | Error = "pending";
  promise.then(
    () => (state = "resolved"),
    (error: unknown) => (state = error instanceof Error ? error : new Error(String(error))),
  );
  for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
  return state;
}

test("a committed slow page settles as landed by the deadline instead of hanging on its load event", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const guest = slowGuest();
    const loading = loadUrlAllowingRedirects(guest.wc, URL_A, 31_000, () => 1_000);
    guest.commit();
    assert.equal(await settleState(loading), "pending", "waits for the load event while there is time");
    mock.timers.tick(30_000);
    assert.equal(await settleState(loading), "resolved");
    assert.deepEqual(guest.calls, [`loadURL ${URL_A}`], "a landed document keeps loading; nothing is stopped");
    for (const name of ["did-navigate", "did-start-navigation", "will-navigate", "will-redirect"]) {
      assert.equal(guest.events.listenerCount(name), 0, `${name} listener comes off`);
    }
  } finally {
    mock.timers.reset();
  }
});

test("a load that never commits is stopped at the deadline and rejects, so the tab is not left mid-navigation", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const guest = slowGuest();
    const loading = loadUrlAllowingRedirects(guest.wc, URL_A, 31_000, () => 1_000);
    mock.timers.tick(30_000);
    const state = await settleState(loading);
    assert.ok(state instanceof Error && /did not commit/.test(state.message), String(state));
    assert.deepEqual(guest.calls, [`loadURL ${URL_A}`, "stop"]);
  } finally {
    mock.timers.reset();
  }
});

test("a load that finishes in time answers at once and leaves no timer behind", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const guest = slowGuest();
    const loading = loadUrlAllowingRedirects(guest.wc, URL_A, 31_000, () => 1_000);
    guest.commit();
    guest.finish();
    assert.equal(await settleState(loading), "resolved");
    mock.timers.tick(60_000);
    assert.deepEqual(guest.calls, [`loadURL ${URL_A}`], "the deadline timer never stops a finished load");
  } finally {
    mock.timers.reset();
  }
});

