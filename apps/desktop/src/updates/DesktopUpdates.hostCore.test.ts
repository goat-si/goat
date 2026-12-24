// A person's update never leaves goat2-host behind silently: idle replaces app and host, running work always asks,
// and keeping the host is an explicit choice (docs/design/devlog/2026-12-24-desktop-updater-host-core.md).
import { test, type TestContext } from "node:test";
import { strict as assert } from "node:assert";
import { DesktopUpdates, type DesktopUpdatesOptions, type InstallChoice, type RunningWorkPort } from "./DesktopUpdates.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import type { QuitAndInstallRequest, UpdateHostIdentity } from "./UpdaterPort.ts";

const HOST: UpdateHostIdentity = { pid: 1717, instance: "original" };

class Work implements RunningWorkPort {
  value: number;
  listeners = new Set<() => void>();
  constructor(value: number) { this.value = value; }
  count() { return this.value; }
  refresh = async () => this.value;
  subscribe(listener: () => void) { this.listeners.add(listener); return () => this.listeners.delete(listener); }
  set(value: number) { this.value = value; for (const listener of [...this.listeners]) listener(); }
}

async function ready(t: TestContext, running: number, over: Partial<DesktopUpdatesOptions> = {}) {
  const feed = new FakeUpdateFeed();
  const work = new Work(running);
  const requests = feed.installRequests;
  const probes: string[] = [];
  let asked = 0;
  feed.check = async () => { feed.emit("update-available", { version: "1.1.0" }); };
  feed.download = async () => { feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" }); };
  const { askInstall, liveHostForUpdate, ...rest } = over;
  const updates = new DesktopUpdates({
    currentVersion: "1.0.0", channel: "latest", updater: feed, runningWork: work, storage: new FakeUpdateStorage(),
    hasLiveWindow: () => true, idleInstallDelayMs: 60_000, sleep: async () => {},
    ...rest,
    askInstall: async (request) => { asked += 1; return (await askInstall?.(request)) ?? "later"; },
    liveHostForUpdate: async (version, file) => {
      probes.push(version);
      return liveHostForUpdate ? liveHostForUpdate(version, file) : HOST;
    },
  });
  updates.configure();
  t.after(() => updates.dispose());
  await updates.check();
  await updates.download();
  assert.equal(updates.getState().status, "downloaded");
  return { feed, work, updates, requests, probes, asked: () => asked };
}
const flush = async () => { for (let i = 0; i < 20; i += 1) await new Promise<void>((resolve) => setImmediate(resolve)); };

test("an idle interactive update replaces app and host, also when the running host is compatible", async (t) => {
  const { updates, requests, probes, asked } = await ready(t, 0);
  const result = await updates.install();
  assert.equal(result.completed, true);
  assert.deepEqual(requests, [undefined], "one full update that keeps no host");
  assert.deepEqual(probes, [], "an idle update never asks to keep the host");
  assert.equal(asked(), 0);
});

for (const [name, liveHostForUpdate, uiOnlyAvailable] of [
  ["compatible host", async () => HOST, true],
  ["incompatible host", async () => null, false],
  ["failed compatibility check", async () => { throw new Error("staging failed"); }, false],
] as const) {
  test(`running work always opens the confirmation: ${name}`, async (t) => {
    const { updates, requests } = await ready(t, 2, { liveHostForUpdate });
    const result = await updates.install();
    assert.equal(result.completed, false);
    assert.equal(result.state.status, "restarting_confirm_active");
    assert.equal(result.state.restart?.activeWorkCount, 2);
    assert.equal(result.state.restart?.uiOnlyAvailable, uiOnlyAvailable);
    assert.deepEqual(requests, [], "nothing restarts before the person answers");
    assert.equal((await updates.install({ mode: "cancel" })).state.status, "downloaded");
    assert.deepEqual(requests, []);
  });
}

test("unknown running work asks as well", async (t) => {
  const { updates, work, requests } = await ready(t, 1);
  work.refresh = async () => { throw new Error("no answer"); };
  const { state } = await updates.install();
  assert.equal(state.status, "restarting_confirm_active");
  assert.equal(state.restart?.activeWorkCount, null);
  assert.deepEqual(requests, []);
});

test("stop work and update both stops the host", async (t) => {
  const { updates, requests } = await ready(t, 2);
  await updates.install();
  assert.equal((await updates.install({ mode: "force" })).completed, true);
  assert.deepEqual(requests, [{ force: true }]);
});

test("the opt-in app-only update keeps the proven host", async (t) => {
  const { updates, requests } = await ready(t, 2);
  await updates.install();
  assert.equal((await updates.install({ mode: "ui-only" })).completed, true);
  assert.deepEqual(requests, [{ preserveHost: HOST }]);
});

test("an app-only update that lost its proof returns to the confirmation and stops nothing", async (t) => {
  let compatible = true;
  const { updates, requests } = await ready(t, 2, { liveHostForUpdate: async () => (compatible ? HOST : null) });
  await updates.install();
  compatible = false;
  const { state } = await updates.install({ mode: "ui-only" });
  assert.equal(state.status, "restarting_confirm_active");
  assert.equal(state.restart?.uiOnlyAvailable, false);
  assert.deepEqual(requests, []);
});

test("an app-only update becomes a full update when the work ended before the answer", async (t) => {
  const { updates, work, requests } = await ready(t, 1);
  await updates.install();
  work.set(0);
  assert.equal((await updates.install({ mode: "ui-only" })).completed, true);
  assert.deepEqual(requests, [undefined]);
});

test("app only is refused outside the confirmation", async (t) => {
  const { updates, requests } = await ready(t, 2);
  assert.equal((await updates.install({ mode: "ui-only" })).accepted, false);
  assert.deepEqual(requests, []);
});

test("waiting for the work defers and then updates app and host", async (t) => {
  const { updates, work, requests, asked } = await ready(t, 2);
  await updates.install();
  const deferred = await updates.install({ mode: "when-work-finishes" });
  assert.equal(deferred.completed, false);
  assert.equal(deferred.state.pendingRestartReason, "running-work");
  assert.equal(deferred.state.pendingRestartWorkCount, 2);
  assert.deepEqual(requests, []);
  work.set(0);
  await flush();
  assert.deepEqual(requests, [{ waited: true }], "a full update that waits again if the host refuses");
  assert.equal(asked(), 0);
});

test("work that starts while an idle update prepares asks before anything stops", async (t) => {
  const { updates, work, requests } = await ready(t, 0);
  let reads = 0;
  work.refresh = async () => { reads += 1; if (reads > 1) work.value = 1; return work.value; };
  const { state } = await updates.install();
  assert.equal(state.status, "restarting_confirm_active");
  assert.equal(state.restart?.uiOnlyAvailable, true);
  assert.deepEqual(requests, []);
});

for (const [answer, expected] of [
  ["now", [{ force: true }]],
  ["ui-only", [{ preserveHost: HOST }]],
  ["later", []],
  ["when-work-finishes", []],
] as const satisfies ReadonlyArray<readonly [InstallChoice, ReadonlyArray<QuitAndInstallRequest>]>) {
  test(`without a window the native dialog asks: ${answer}`, async (t) => {
    const offered: boolean[] = [];
    const { updates, requests, asked } = await ready(t, 2, {
      hasLiveWindow: () => false,
      askInstall: async ({ uiOnlyAvailable }) => { offered.push(uiOnlyAvailable); return answer; },
    });
    await updates.install();
    assert.equal(asked(), 1);
    assert.deepEqual(offered, [true]);
    assert.deepEqual(requests, expected);
    assert.equal(updates.getState().pendingRestartReason, answer === "when-work-finishes" ? "running-work" : null);
  });
}

test("an automatic install never asks, waits for the work and then updates app and host", async (t) => {
  const { updates, work, requests, probes, asked } = await ready(t, 2, { installPolicy: "restart-when-idle", idleInstallDelayMs: 1 });
  await flush();
  assert.equal(updates.getState().pendingRestartReason, "running-work");
  assert.deepEqual(requests, []);
  work.set(0);
  await flush();
  assert.deepEqual(requests, [{ automatic: true }]);
  assert.equal(asked(), 0);
  assert.deepEqual(probes, []);
});

test("work the host reports at the last moment asks with its count, and nothing quits", async (t) => {
  const { feed, updates, requests } = await ready(t, 0);
  feed.install = () => ({ busy: 3 });
  const { state } = await updates.install();
  assert.equal(state.status, "restarting_confirm_active");
  assert.equal(state.restart?.activeWorkCount, 3);
  feed.install = () => undefined;
  assert.equal((await updates.install({ mode: "force" })).completed, true);
  assert.deepEqual(requests, [undefined, { force: true }]);
});

test("a chosen wait survives a host that refuses while no thread is counted", async (t) => {
  for (const outcome of [{ busy: 1 }, "deferred"] as const) {
    const { feed, work, updates, requests } = await ready(t, 1, { installPolicy: "install-on-quit", awayRecheckMs: 5 });
    await updates.install();
    await updates.install({ mode: "when-work-finishes" });
    let refusals = 0;
    feed.install = () => (++refusals < 3 ? outcome : undefined);
    work.set(0);
    const deadline = Date.now() + 5_000;
    while (requests.length < 3 && Date.now() < deadline) await flush();
    assert.equal(requests.length, 3, "it looks again until the host agrees");
    await flush();
    assert.equal(updates.getState().status, "relaunching");
  }
});

test("a chosen wait looks again when a check was running at its second look", async (t) => {
  const { feed, work, updates, requests } = await ready(t, 1, { installPolicy: "install-on-quit", awayRecheckMs: 5 });
  let refusals = 0;
  feed.install = () => (++refusals < 2 ? "deferred" : undefined);
  await updates.install();
  await updates.install({ mode: "when-work-finishes" });
  const read = feed.check;
  const held = Promise.withResolvers<void>();
  work.set(0);
  for (let turn = 0; turn < 200 && (requests.length === 0 || updates.getState().pendingRestartReason === null); turn += 1) await flush();
  feed.check = async () => { await held.promise; await read(); };
  const check = updates.check("poll");
  // discipline-allow: test-fixed-sleep the 5 ms second look has to come and go while the check still runs.
  await new Promise((resolve) => setTimeout(resolve, 40));
  assert.equal(requests.length, 1);
  held.resolve();
  await check;
  const deadline = Date.now() + 5_000;
  while (requests.length < 2 && Date.now() < deadline) await flush();
  assert.equal(requests.length, 2);
});

test("a wait chosen in the native dialog stays a wait when the work ends at once", async (t) => {
  const h = await ready(t, 1, { hasLiveWindow: () => false, askInstall: async () => { h.work.value = 0; return "when-work-finishes"; } });
  await h.updates.install();
  assert.deepEqual(h.requests, [{ waited: true }]);
});

test("a scheduled check never closes the open question", async (t) => {
  const { feed, updates } = await ready(t, 1);
  await updates.install();
  const checks = feed.calls.filter((call) => call === "check").length;
  assert.equal((await updates.check("poll")).checked, false);
  assert.equal(updates.getState().status, "restarting_confirm_active");
  assert.equal(feed.calls.filter((call) => call === "check").length, checks);
});

test("cancelling while the app-only proof runs restarts nothing", async (t) => {
  let prove!: (host: UpdateHostIdentity) => void;
  let hold = false;
  const { updates, requests } = await ready(t, 1, {
    liveHostForUpdate: () => (hold ? new Promise((resolve) => { prove = resolve; }) : Promise.resolve(HOST)),
  });
  await updates.install();
  hold = true;
  const answer = updates.install({ mode: "ui-only" });
  await flush();
  await updates.install({ mode: "cancel" });
  prove(HOST);
  await answer;
  assert.equal(updates.getState().status, "downloaded");
  assert.deepEqual(requests, []);
});

test("stop work counts only as an answer to the open question", async (t) => {
  const { updates, requests } = await ready(t, 1);
  assert.equal((await updates.install({ mode: "force" })).accepted, false);
  await updates.install();
  await updates.install({ mode: "cancel" });
  assert.equal((await updates.install({ mode: "force" })).accepted, false, "a cancelled question is closed");
  assert.deepEqual(requests, []);
});

test("choosing to wait takes back an answer that has not stopped anything yet", async (t) => {
  let prove!: (host: UpdateHostIdentity) => void;
  let hold = false;
  const { updates, work, requests } = await ready(t, 1, {
    liveHostForUpdate: () => (hold ? new Promise((resolve) => { prove = resolve; }) : Promise.resolve(HOST)),
  });
  await updates.install();
  hold = true;
  const appOnly = updates.install({ mode: "ui-only" });
  await flush();
  assert.equal((await updates.install({ mode: "when-work-finishes" })).accepted, true);
  prove(HOST);
  await appOnly;
  assert.deepEqual(requests, []);
  assert.equal(updates.getState().pendingRestartReason, "running-work");
  work.set(0);
  await flush();
  assert.deepEqual(requests, [{ waited: true }]);
});

test("cancelling while late work is checked does not reopen the question", async (t) => {
  let prove!: (host: UpdateHostIdentity) => void;
  const { updates, work, requests } = await ready(t, 0, { liveHostForUpdate: () => new Promise((resolve) => { prove = resolve; }) });
  let reads = 0;
  work.refresh = async () => { reads += 1; if (reads > 1) work.value = 1; return work.value; };
  const install = updates.install();
  await flush();
  assert.equal(updates.getState().status, "restarting_stopping_work");
  await updates.install({ mode: "cancel" });
  prove(HOST);
  await install;
  assert.equal(updates.getState().status, "downloaded");
  assert.deepEqual(requests, []);
});

test("cancelling while the feed is read keeps the restart cancelled", async (t) => {
  for (const fails of [false, true]) {
    const { feed, updates, requests } = await ready(t, 0);
    let answer!: () => void;
    feed.check = () => new Promise((resolve, reject) => { answer = () => (fails ? reject(new Error("offline")) : resolve(undefined)); });
    const install = updates.install();
    await flush();
    await updates.install({ mode: "cancel" });
    answer();
    await install;
    assert.equal(updates.getState().status, "downloaded");
    assert.equal(updates.getState().restart, null);
    assert.deepEqual(requests, []);
  }
});

test("a cancelled question leaves the automatic install armed", async (t) => {
  const { updates, work, requests } = await ready(t, 1, { installPolicy: "restart-when-idle", idleInstallDelayMs: 1 });
  await updates.install();
  await updates.install({ mode: "cancel" });
  assert.equal(updates.getState().pendingRestartReason, "running-work");
  work.set(0);
  await flush();
  assert.deepEqual(requests, [{ automatic: true }]);
});

test("work at the last moment asks in the native dialog when there is no window, and does what it answers", async (t) => {
  for (const [answer, expected] of [["now", [undefined, { force: true }]], ["later", [undefined]]] as const) {
    const { feed, updates, requests, asked } = await ready(t, 0, { hasLiveWindow: () => false, askInstall: async () => answer });
    feed.install = () => (requests.length === 1 ? { busy: 2 } : undefined);
    await updates.install();
    await flush();
    assert.equal(asked(), 1);
    assert.deepEqual(requests, expected);
  }
});

test("a quit names the version it would install only under install-on-quit", async (t) => {
  const { updates } = await ready(t, 0, { installPolicy: "install-on-quit" });
  assert.equal(updates.installOnQuitVersion(), "1.1.0");
  updates.setInstallPolicy("paused");
  assert.equal(updates.installOnQuitVersion(), null);
});

test("the stale host core stays on every published state until it is cleared", async (t) => {
  const { updates } = await ready(t, 0);
  const hostCore = { runningVersion: "v1.0.0", shippedVersion: "v1.1.0", replaceQueued: true, busyThreads: 3 };
  updates.setHostCore(hostCore);
  assert.deepEqual(updates.getState().hostCore, hostCore);
  await updates.setChannel("nightly");
  assert.deepEqual(updates.getState().hostCore, hostCore);
  const { seq } = updates.getState();
  updates.setHostCore({ ...hostCore });
  assert.equal(updates.getState().seq, seq, "an unchanged report is not published again");
  updates.setHostCore(null);
  assert.equal(updates.getState().hostCore, null);
});
