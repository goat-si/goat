// Stopping a stale attached goat2-host for real: "Restart host now" and a full update, against fake-host processes that
// answer like goat2-host (docs/design/devlog/2026-12-24-desktop-updater-host-core.md).
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { readHostRecord } from "./hostAttach.ts";
import { updateReplacement } from "./hostReplacement.ts";
import { HostSupervisor } from "./hostSupervisor.ts";
import { cleanHostTestEnv } from "./test-fixtures/cleanTestEnv.ts";

const FAKE_HOST = fileURLToPath(new URL("./test-fixtures/fake-host.mjs", import.meta.url));
const OLD = "goat2-v1.0.0";
const NEW = "goat2-v1.3.0";
const cleanups: Array<() => Promise<void> | void> = [];
after(async () => { for (const cleanup of cleanups.reverse()) await cleanup(); });

const alive = (pid: number): boolean => { try { process.kill(pid, 0); return true; } catch { return false; } };
async function until(check: () => boolean, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!check()) {
    if (Date.now() > deadline) throw new Error("timed out");
    // discipline-allow: test-fixed-sleep one step of a poll bounded by the deadline above; it waits for the condition.
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

/** An older host with work running, and a newer app attached to it with the replacement queued. */
async function staleHost(hostEnv: Record<string, string> = {}, busy = "2", options: Partial<ConstructorParameters<typeof HostSupervisor>[0]> = {}) {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-replace-test-"));
  cleanups.push(() => rmSync(dataDir, { recursive: true, force: true }));
  const busyFile = join(dataDir, "busy");
  const stopLog = join(dataDir, "stops");
  const pids = join(dataDir, "app-pids");
  writeFileSync(busyFile, busy);
  const old: ChildProcess = spawn(process.execPath, [FAKE_HOST], {
    env: cleanHostTestEnv({
      GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "0", GOAT2_HOST_OWNER: "app", GOAT2_APP_OWNER_ID: "install-a",
      FAKE_HOST_VERSION: OLD, FAKE_HOST_BUSY_FILE: busyFile, FAKE_HOST_STOP_LOG: stopLog, FAKE_HOST_STOP_IDLE_LOG: stopLog, ...hostEnv,
    }),
    stdio: "ignore", detached: true,
  });
  const pid = old.pid!;
  cleanups.push(() => { if (alive(pid)) process.kill(pid, "SIGKILL"); });
  await until(() => readHostRecord(dataDir)?.pid === pid);
  const app = () => new HostSupervisor({
    command: process.execPath, args: [FAKE_HOST], dataDir, expectedVersion: NEW, autoReplaceOwnerId: "install-a",
    env: cleanHostTestEnv({ GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "0", GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_VERSION: NEW, FAKE_HOST_PIDS: pids }),
    healthUrl: (announce) => `http://127.0.0.1:${announce.port}/health`,
    healthIntervalMs: 20, stopGraceMs: 300, attachWatchMs: 50, blockedRetryMs: 50, idleRetryMs: 50, ...options,
  });
  const supervisor = app();
  cleanups.push(() => supervisor.stop());
  supervisor.start();
  await until(() => supervisor.state.mode === "attached" && supervisor.state.phase === "ready");
  const release = async () => {
    const record = readHostRecord(dataDir)!;
    const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/release-for-update`, {
      method: "POST", headers: { authorization: `Bearer ${record.token}`, "x-goat-host-instance": record.instance },
    });
    assert.equal(response.status, 200);
  };
  return {
    supervisor, app, pid, busyFile, release,
    stopped: () => existsSync(stopLog),
    spawned: () => (existsSync(pids) ? readFileSync(pids, "utf8").split("\n").filter((line) => line.startsWith("host ")).length : 0),
  };
}

test("a stale attached host says which versions differ; its queued replacement waits for the work", async () => {
  const h = await staleHost();
  assert.deepEqual(h.supervisor.state.stale, { running: OLD, shipped: NEW });
  await until(() => h.supervisor.state.replaceQueued);
  assert.equal(alive(h.pid), true);
});

test("a newer running host is never called stale", async () => {
  const h = await staleHost({ FAKE_HOST_VERSION: "goat2-v1.8.0" });
  assert.equal(h.supervisor.state.updateNeeded, true);
  assert.equal(h.supervisor.state.stale, null);
});

test("Restart host now asks first while work runs and keeps the replacement queued", async () => {
  const h = await staleHost();
  const outcome = await h.supervisor.restartStaleHost(false);
  assert.equal(outcome.kind, "busy");
  assert.equal(outcome.kind === "busy" && outcome.busyThreads, 2);
  assert.equal(alive(h.pid), true);
  assert.equal(h.stopped(), false, "no stop was sent");
  await until(() => h.supervisor.state.replaceQueued);
});

test("a confirmed Restart host now replaces a busy host that an app-only update had released", async () => {
  const h = await staleHost();
  await h.release();
  const outcome = await h.supervisor.restartStaleHost(true);
  assert.deepEqual(outcome, { kind: "replaced", previousPid: h.pid });
  assert.equal(alive(h.pid), false);
  await until(() => h.supervisor.state.mode === "owned" && h.supervisor.state.phase === "ready");
  assert.equal(h.spawned(), 1);
  assert.equal(h.supervisor.state.stale, null);
  assert.equal(h.supervisor.state.replaceQueued, false);
});

for (const [name, env] of [
  ["a background service", { GOAT2_HOST_OWNER: "service" }],
  ["another install's host", { GOAT2_APP_OWNER_ID: "install-b" }],
  ["a host without an owner log", { FAKE_HOST_OWNER_LOG: "skip" }],
] as const) {
  test(`neither Restart host now nor a busy update stops ${name}`, async () => {
    let signals = 0;
    const h = await staleHost(env, "2", { killGroup: async () => { signals += 1; return true; } });
    assert.equal((await h.supervisor.restartStaleHost(true)).kind, "refused");
    assert.equal((await h.supervisor.stopForUpdate("1.3.0", true)).kind, "refused", "a full update cannot promise to stop it");
    assert.deepEqual(await h.supervisor.stopForUpdate("1.3.0", false), { kind: "busy", busyThreads: 2 });
    assert.equal(alive(h.pid), true);
    assert.equal(h.stopped(), false);
    assert.equal(signals, 0);
    assert.equal(h.spawned(), 0);
    writeFileSync(h.busyFile, "0");
    assert.equal((await h.supervisor.stopForUpdate("1.3.0", false)).kind, "none", "an idle one never blocks the app update");
    assert.equal(alive(h.pid), true);
    assert.equal(h.stopped(), false);
  });
}

test("an unattended update never cuts off an install the host runs; a person's own still stops it", async () => {
  const h = await staleHost({ FAKE_HOST_INSTALLING: "1" });
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", true, true)).kind, "refused");
  assert.equal(alive(h.pid), true);
  assert.equal(h.stopped(), false);
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", true)).kind, "stopped");
});

test("a full update stops a busy attached host only when the person agreed", async () => {
  const h = await staleHost();
  await h.release();
  assert.deepEqual(await h.supervisor.stopForUpdate("1.3.0", false), { kind: "busy", busyThreads: 2 });
  assert.equal(alive(h.pid), true);
  await until(() => h.supervisor.state.replaceQueued);
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", true)).kind, "stopped");
  assert.equal(alive(h.pid), false);
  await h.supervisor.stop();
  assert.equal(h.supervisor.state.phase, "stopped");
  assert.equal(h.spawned(), 0, "nothing starts again while the app quits into the update");
});

test("a full update stops an idle attached host", async () => {
  const h = await staleHost({}, "1");
  writeFileSync(h.busyFile, "0");
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", false)).kind, "stopped");
  assert.equal(alive(h.pid), false);
  await h.supervisor.stop();
  assert.equal(h.supervisor.state.phase, "stopped");
});

test("a host that is still being looked up is asked, never taken for no host", async () => {
  const h = await staleHost();
  const other = h.app();
  cleanups.push(() => other.stop());
  other.start();
  assert.equal(other.state.mode, null, "nothing is attached yet");
  assert.deepEqual(await other.stopForUpdate("1.3.0", false), { kind: "busy", busyThreads: 2 });
  assert.equal(alive(h.pid), true);
});

test("an idle host newer than the update does not hold the app back", async () => {
  const h = await staleHost({ FAKE_HOST_VERSION: "goat2-v1.8.0" });
  assert.deepEqual(await h.supervisor.stopForUpdate("1.3.0", false), { kind: "busy", busyThreads: 2 });
  writeFileSync(h.busyFile, "0");
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", false)).kind, "none");
  assert.equal(alive(h.pid), true);
  assert.equal(h.stopped(), false);
});

test("a stop whose reply is lost counts once the host is ending", async () => {
  const h = await staleHost({ FAKE_HOST_STOP_REPLY_LOST: "1" });
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", true)).kind, "stopped");
  assert.equal(alive(h.pid), false);
});

test("the fence reports work the thread count does not show", async () => {
  const h = await staleHost({ FAKE_HOST_STOP_IDLE_BUSY: "1" }, "0");
  assert.deepEqual(await h.supervisor.stopForUpdate("1.3.0", false), { kind: "busy", busyThreads: 1 });
  assert.equal(alive(h.pid), true);
});

test("an update that fails after its host stop starts a host again", async () => {
  const h = await staleHost();
  await h.supervisor.resumeAfterUpdateStop();
  assert.equal(h.supervisor.state.pid, h.pid, "nothing to take back before a stop");
  assert.equal((await h.supervisor.stopForUpdate("1.3.0", true)).kind, "stopped");
  await h.supervisor.resumeAfterUpdateStop();
  await until(() => h.supervisor.state.mode === "owned" && h.supervisor.state.phase === "ready");
  assert.equal(h.spawned(), 1);
});

/** A host this app started itself. */
async function ownedHost(hostEnv: Record<string, string> = {}, busy = "2") {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-replace-test-"));
  cleanups.push(() => rmSync(dataDir, { recursive: true, force: true }));
  const busyFile = join(dataDir, "busy");
  writeFileSync(busyFile, busy);
  const supervisor = new HostSupervisor({
    command: process.execPath, args: [FAKE_HOST], dataDir, expectedVersion: OLD, autoReplaceOwnerId: "install-a",
    env: cleanHostTestEnv({ GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "0", GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_VERSION: OLD, FAKE_HOST_BUSY_FILE: busyFile, FAKE_HOST_PIDS: join(dataDir, "pids"), ...hostEnv }),
    healthUrl: (announce) => `http://127.0.0.1:${announce.port}/health`,
    healthIntervalMs: 20, stopGraceMs: 300, attachWatchMs: 50, blockedRetryMs: 50, restartDelayMs: () => 50,
  });
  cleanups.push(() => supervisor.stop());
  return { supervisor, dataDir, busyFile };
}

test("a forced update stops an owned host whose release reply was lost", async () => {
  const { supervisor, dataDir } = await ownedHost();
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  const record = readHostRecord(dataDir)!;
  const released = await fetch(`http://127.0.0.1:${record.port}/lifecycle/release-for-update`, {
    method: "POST", headers: { authorization: `Bearer ${record.token}`, "x-goat-host-instance": record.instance },
  });
  assert.equal(released.status, 200);
  assert.equal(supervisor.state.mode, "owned", "the app never learned of it");
  assert.equal((await supervisor.stopForUpdate("1.3.0", true)).kind, "stopped");
  await supervisor.stop();
  assert.equal(alive(record.pid), false);
});

test("a forced update leaves a host alone that became a background service", async () => {
  const { supervisor, dataDir } = await ownedHost();
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  const file = join(dataDir, "host.json");
  const { pid } = readHostRecord(dataDir)!;
  // Quitting leaves a background service running as well, so the test ends it.
  cleanups.push(() => { if (alive(pid)) process.kill(pid, "SIGKILL"); });
  writeFileSync(file, JSON.stringify({ ...JSON.parse(readFileSync(file, "utf8")), owner: "service" }));
  assert.equal((await supervisor.stopForUpdate("1.3.0", true)).kind, "refused");
  assert.equal(alive(pid), true);
});

test("an owned host stopped for an update that failed comes back without counting as a crash", async () => {
  const { supervisor, dataDir } = await ownedHost({}, "0");
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  const { pid } = readHostRecord(dataDir)!;
  assert.equal((await supervisor.stopForUpdate("1.3.0", false)).kind, "stopped");
  await supervisor.resumeAfterUpdateStop();
  await until(() => supervisor.state.phase === "ready" && supervisor.state.pid !== pid);
  assert.equal(supervisor.state.restarts, 0);
});

test("a slow health answer does not refuse an owned host's idle stop", async () => {
  const { supervisor } = await ownedHost({ FAKE_HOST_HEALTH_FAIL_AFTER_READY: "1" }, "0");
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.equal((await supervisor.stopForUpdate("1.3.0", false)).kind, "stopped");
});

test("Start host during the way back starts one host", async () => {
  const { supervisor, dataDir } = await ownedHost({}, "0");
  const pids = join(dataDir, "pids");
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.equal((await supervisor.stopForUpdate("1.3.0", false)).kind, "stopped");
  const resumed = supervisor.resumeAfterUpdateStop();
  supervisor.start();
  await resumed;
  await until(() => supervisor.state.phase === "ready");
  assert.equal(readFileSync(pids, "utf8").split("\n").filter((line) => line.startsWith("host ")).length, 2);
});

test("no running host never holds an update back", async () => {
  const { supervisor } = await ownedHost({ FAKE_HOST_MODE: "exit-clean" });
  assert.equal((await supervisor.stopForUpdate("1.3.0", false)).kind, "none");
  supervisor.start();
  await until(() => supervisor.state.phase === "exited");
  assert.equal((await supervisor.stopForUpdate("1.3.0", false)).kind, "none");
  assert.equal((await supervisor.stopForUpdate("1.3.0", true)).kind, "none");
});

test("an update names a forward version on one channel and allows a channel switch", () => {
  assert.equal(updateReplacement("goat2-v1.0.0", "goat2-v1.1.0"), "goat2-v1.1.0");
  assert.equal(updateReplacement("goat2-v1.2.0", "goat2-v1.1.0"), null);
  assert.equal(updateReplacement("goat2-v1.0.0", "goat2-v1.1.0-nightly.20261224.1"), "goat2-v1.0.0");
});
