// One server per machine (PRD /lifecycle): the app attaches to this data dir's running host and
// starts one only when none answers. Regression tests for GOAT v1's "two servers" problems
// (thread store split, port takeover 401, Windows lookup skipped), against real fake-host processes.
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseHostRecord, probeHost, readHostRecord } from "./hostAttach.ts";
import { HostSupervisor, killGroup, type HostState } from "./hostSupervisor.ts";

const FAKE_HOST = fileURLToPath(new URL("./test-fixtures/fake-host.mjs", import.meta.url));
const cleanups: Array<() => Promise<void> | void> = [];
after(async () => {
  for (const cleanup of cleanups.reverse()) await cleanup();
});

async function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      server.close(() => resolve(typeof address === "object" && address !== null ? address.port : 0));
    });
  });
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

async function until(check: () => boolean, timeoutMs = 10_000): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!check()) {
    if (Date.now() > deadline) throw new Error("timed out");
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

const tempDir = () => mkdtempSync(join(tmpdir(), "goat2-attach-test-"));

/** A host started outside the app (service or SSH), as goat2-host serve would run. */
async function outsideHost(dataDir: string, env: Record<string, string> = {}): Promise<ChildProcess> {
  const port = await freePort();
  const child = spawn(process.execPath, [FAKE_HOST], {
    env: { ...process.env, GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: String(port), GOAT2_HOST_OWNER: "service", ...env },
    stdio: "ignore",
    detached: true,
  });
  cleanups.push(() => {
    if (child.pid !== undefined && alive(child.pid)) process.kill(child.pid, "SIGKILL");
  });
  await until(() => readHostRecord(dataDir)?.pid === child.pid);
  return child;
}

async function supervised(dataDir: string, extra: Partial<ConstructorParameters<typeof HostSupervisor>[0]> = {}, fakeEnv: Record<string, string> = {}) {
  const port = await freePort();
  const pidsFile = join(dataDir, "app-pids");
  const states: HostState[] = [];
  const supervisor = new HostSupervisor({
    command: process.execPath,
    args: [FAKE_HOST],
    env: { ...process.env, GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: String(port), FAKE_HOST_PIDS: pidsFile, ...fakeEnv },
    dataDir,
    healthUrl: (announce) => `http://127.0.0.1:${announce.port ?? port}/health`,
    healthIntervalMs: 20,
    stopGraceMs: 300,
    restartDelayMs: () => 50,
    attachWatchMs: 50,
    blockedRetryMs: 50,
    onState: (state) => states.push(state),
    ...extra,
  });
  cleanups.push(() => supervisor.stop());
  const spawned = () =>
    existsSync(pidsFile) ? readFileSync(pidsFile, "utf8").trim().split("\n").filter((l) => l.startsWith("host ")).length : 0;
  return { supervisor, states, spawned };
}

test("host.json without an instance is a legacy record; pgid 0 (Windows) is no group", () => {
  const legacy = parseHostRecord(JSON.stringify({ pid: 10, pgid: 10, port: 3873, generation: 1, identity: "x" }))!;
  assert.equal(legacy.legacy, true);
  assert.equal(legacy.owner, null, "no explicit owner: never taken for app");
  assert.equal(parseHostRecord(JSON.stringify({ pid: 10, pgid: 0, port: 1, generation: 1, instance: "i" }))!.pgid, null);
  assert.equal(parseHostRecord("not json"), null);
  assert.deepEqual(parseHostRecord(JSON.stringify({ pid: 10, pgid: 10, port: 3873, generation: 2, token: "t", instance: "i", owner: "service", version: "0.0.0" })), {
    pid: 10,
    pgid: 10,
    port: 3873,
    generation: 2,
    token: "t",
    instance: "i",
    owner: "service",
    version: "0.0.0",
    identity: null,
    legacy: false,
  });
});

test("probe: no record, a dead pid, and a live host answering as itself", async () => {
  const dir = tempDir();
  assert.deepEqual(await probeHost(dir), { kind: "none" });
  writeFileSync(join(dir, "host.json"), JSON.stringify({ pid: 2 ** 22 + 12_345, port: 1, generation: 1, instance: "gone" }));
  assert.equal((await probeHost(dir, { isAlive: () => false })).kind, "dead");
  const host = await outsideHost(dir);
  const probe = await probeHost(dir);
  assert.equal(probe.kind, "live");
  assert.equal(probe.kind === "live" && probe.record.pid, host.pid);
});

// GOAT v1 2026-11-18: a stray server answered on the app's port and clients got 401. A server on the
// recorded port that is not the recorded instance is never attached.
test("port takeover: another server answering on the recorded port is not attached", async () => {
  const dir = tempDir();
  const stray = createHttpServer((_req, res) => {
    res.writeHead(200, { "content-type": "application/json" });
    res.end(JSON.stringify({ ok: true, pid: process.pid, instance: "someone-else", generation: 1 }));
  });
  await new Promise<void>((resolve) => stray.listen(0, "127.0.0.1", resolve));
  cleanups.push(() => new Promise<void>((resolve) => stray.close(() => resolve())));
  const port = (stray.address() as { port: number }).port;
  // host.json names a live pid (this test process) and the stray's port.
  writeFileSync(join(dir, "host.json"), JSON.stringify({ pid: process.pid, port, generation: 1, token: "ours", instance: "ours" }));
  assert.equal((await probeHost(dir)).kind, "silent");
});

// GOAT v1 skipped the app-server lookup on Windows (packages/ssh/src/appServer.ts:71), so a second
// server started there. The lookup has no platform branch.
test("the attach lookup does not depend on the platform (v1 skipped it on Windows)", async () => {
  const dir = tempDir();
  await outsideHost(dir);
  const original = Object.getOwnPropertyDescriptor(process, "platform")!;
  Object.defineProperty(process, "platform", { value: "win32" });
  try {
    assert.equal((await probeHost(dir)).kind, "live");
  } finally {
    Object.defineProperty(process, "platform", original);
  }
});

// GOAT v1's thread store split (ADR-0024 "Before"): the app ran its own server beside a headless one.
test("the app attaches to a running service host: no second host, its token, and quit leaves it running", async () => {
  const dir = tempDir();
  const service = await outsideHost(dir);
  const { supervisor, spawned } = await supervised(dir);
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.equal(supervisor.state.mode, "attached");
  assert.equal(supervisor.state.owner, "service");
  assert.equal(supervisor.state.token, `fake-token-${service.pid}`);
  assert.equal(supervisor.state.pid, service.pid);
  assert.equal(spawned(), 0, "the app started no host of its own");
  await supervisor.restart();
  assert.equal(alive(service.pid!), true, "restart does not end a host the app did not start");
  await supervisor.stop();
  assert.equal(supervisor.state.phase, "stopped");
  assert.equal(alive(service.pid!), true, "quitting only disconnects");
});

test("an attached host that goes away is replaced by one the app owns, with that server's token", async () => {
  const dir = tempDir();
  const service = await outsideHost(dir);
  const { supervisor, spawned } = await supervised(dir);
  supervisor.start();
  await until(() => supervisor.state.mode === "attached" && supervisor.state.phase === "ready");
  process.kill(service.pid!, "SIGTERM");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(spawned(), 1);
  const record = readHostRecord(dir)!;
  assert.equal(record.pid, supervisor.state.pid);
  assert.equal(supervisor.state.token, record.token, "token of this server start, from its host.json");
  await supervisor.stop();
  assert.equal(alive(record.pid), false, "an owned host ends on quit");
});

test("a spawned host that finds the data dir served waits and attaches instead of counting a crash", async () => {
  const dir = tempDir();
  const { supervisor, states, spawned } = await supervised(dir, {}, { FAKE_HOST_MODE: "already-running" });
  supervisor.start();
  await until(() => supervisor.state.phase === "blocked");
  const service = await outsideHost(dir, { FAKE_HOST_MODE: "" });
  await until(() => supervisor.state.mode === "attached" && supervisor.state.phase === "ready");
  assert.equal(supervisor.state.pid, service.pid);
  assert.ok(spawned() >= 1);
  assert.ok(!states.some((s) => s.phase === "restarting" || s.phase === "crash-loop"), "exit 75 is not a crash");
  assert.equal(supervisor.state.restarts, 0);
});

test("version: a service host of another version is attached and marked; an app-owned one is replaced", async () => {
  const serviceDir = tempDir();
  await outsideHost(serviceDir, { FAKE_HOST_VERSION: "0.0.0+old" });
  const marked = await supervised(serviceDir, { expectedVersion: "0.0.0+new" });
  marked.supervisor.start();
  await until(() => marked.supervisor.state.phase === "ready");
  assert.equal(marked.supervisor.state.mode, "attached");
  assert.equal(marked.supervisor.state.updateNeeded, true);

  const appDir = tempDir();
  const old = await outsideHost(appDir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app" });
  const replaced = await supervised(appDir, { expectedVersion: "0.0.0+new" }, { FAKE_HOST_VERSION: "0.0.0+new" });
  replaced.supervisor.start();
  await until(() => replaced.supervisor.state.mode === "owned" && replaced.supervisor.state.phase === "ready");
  await until(() => !alive(old.pid!));
  assert.equal(readHostRecord(appDir)!.version, "0.0.0+new");
  assert.equal(replaced.spawned(), 1);
});

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

// Review r1 finding 3: a replacement never starts while the old host is still alive.
test("replacing a host that does not exit holds the new host until it is gone", async () => {
  const dir = tempDir();
  const old = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app" });
  let calls = 0;
  const { supervisor, spawned } = await supervised(
    dir,
    {
      expectedVersion: "0.0.0+new",
      stuckRetryMs: 50,
      killGroup: (pgid, grace, wait) => (++calls === 1 ? Promise.resolve(false) : killGroup(pgid, grace, wait)),
    },
    { FAKE_HOST_VERSION: "0.0.0+new" },
  );
  supervisor.start();
  await until(() => supervisor.state.phase === "stuck");
  assert.equal(spawned(), 0, "nothing starts beside a host that did not exit");
  assert.equal(alive(old.pid!), true);
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(alive(old.pid!), false);
  assert.equal(spawned(), 1);
});

// Review r1 finding 4 / r2 finding 1: an older host (record without instance) may have been
// started by hand: it is never signalled, and the app says what blocks it.
test("an older host is never signalled; the blocked state names it", async () => {
  const dir = tempDir();
  const old = await outsideHost(dir, { FAKE_HOST_LEGACY: "1" });
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_MODE: "already-running", FAKE_HOST_HOLDER_PID: String(old.pid) });
  supervisor.start();
  await until(() => supervisor.state.phase === "blocked");
  assert.match(supervisor.state.blockedBy ?? "", /older goat2-host \(pid \d+\)/);
  await pause(300);
  assert.equal(alive(old.pid!), true, "never signalled");
});

// Review r2 finding 2: a live pid in host.json is not proof the lock is held. Retries back off
// (no tight loop), and once the lock is free the next look-up starts a host.
test("a blocked start backs off and starts a host once the holder is gone", async () => {
  const dir = tempDir();
  const old = await outsideHost(dir, { FAKE_HOST_LEGACY: "1", FAKE_HOST_NO_IDENTITY: "1" });
  const { supervisor, spawned } = await supervised(dir, {}, { FAKE_HOST_MODE: "already-running", FAKE_HOST_HOLDER_PID: String(old.pid) });
  supervisor.start();
  await until(() => supervisor.state.phase === "blocked");
  await pause(600); // 50, 100, 200, 400 ms waits: at most 4 starts, never one per tick
  assert.ok(spawned() <= 4, `${spawned()} starts in 600 ms`);
  process.kill(old.pid!, "SIGKILL");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
});

// Review r2 finding 3: a replaced group whose leader exited but whose agent lives still blocks.
test("a replaced host's group that outlives its leader holds the next host", async () => {
  const dir = tempDir();
  const old = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app", FAKE_HOST_MODE: "grandchild", FAKE_HOST_PIDS: join(dir, "old-pids") });
  let calls = 0;
  const { supervisor, spawned } = await supervised(
    dir,
    {
      expectedVersion: "0.0.0+new",
      stuckRetryMs: 100,
      killGroup: (pgid, grace, wait) => {
        calls += 1;
        if (calls === 1) {
          process.kill(old.pid!, "SIGKILL"); // the leader goes, its agent stays
          return Promise.resolve(false);
        }
        return calls < 4 ? Promise.resolve(false) : killGroup(pgid, grace, wait);
      },
    },
    { FAKE_HOST_VERSION: "0.0.0+new" },
  );
  supervisor.start();
  await until(() => supervisor.state.phase === "stuck");
  await until(() => !alive(old.pid!));
  await pause(250);
  assert.equal(spawned(), 0, "nothing starts while the old group has a process");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const agent = Number(readFileSync(join(dir, "old-pids"), "utf8").split("\n").find((l) => l.startsWith("agent "))!.split(" ")[1]);
  assert.equal(alive(agent), false, "the old agent was ended before the new host started");
});

// Review r2 finding 9: an attached host must give a token too.
test("a live host without a token is not attached and no second host starts", async () => {
  const dir = tempDir();
  await outsideHost(dir, { FAKE_HOST_NO_TOKEN: "1" });
  const { supervisor, spawned } = await supervised(dir);
  supervisor.start();
  await until(() => supervisor.state.phase === "blocked");
  assert.equal(supervisor.state.mode, null);
  assert.equal(spawned(), 0);
});

// Review r1 finding 6: readiness of an owned host needs its token and the same /health identity.
test("an owned host is not ready when /health names another instance or host.json has no token", async () => {
  for (const env of [{ FAKE_HOST_MODE: "health-other-instance" }, { FAKE_HOST_NO_TOKEN: "1" }]) {
    const dir = tempDir();
    const { supervisor } = await supervised(dir, {}, env);
    supervisor.start();
    await until(() => supervisor.state.announce !== null);
    await pause(300);
    assert.equal(supervisor.state.phase, "starting", JSON.stringify(env));
    assert.equal(supervisor.state.token, null);
    await supervisor.stop();
  }
});
// Quit asks when this machine still runs work (PRD /lifecycle): the owned host reports its busy
// threads, and "keep running in the background" leaves it running as a service-owned host that
// the next app start attaches to.
test("quit: an owned host reports busy threads; detaching leaves it running for the next app", async () => {
  const dir = tempDir();
  const { supervisor, spawned } = await supervised(dir, {}, { FAKE_HOST_BUSY: "2" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.deepEqual(await supervisor.workStatus(), { busyThreads: 2 });
  const pid = supervisor.state.pid!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  assert.equal(await supervisor.detachAndRelease(), true);
  assert.equal(await supervisor.workStatus(), null, "no longer this app's work");
  await supervisor.stop();
  assert.equal(alive(pid), true, "quitting after detach leaves the host running");
  assert.equal(readHostRecord(dir)!.owner, "service");
  const next = await supervised(dir);
  next.supervisor.start();
  await until(() => next.supervisor.state.phase === "ready");
  assert.equal(next.supervisor.state.mode, "attached");
  assert.equal(next.supervisor.state.pid, pid);
  assert.equal(spawned(), 1, "one host in total (both supervisors share the pids file)");
});

test("quit: an attached host reports no work of this app's and cannot be detached", async () => {
  const dir = tempDir();
  await outsideHost(dir, { FAKE_HOST_BUSY: "3" });
  const { supervisor } = await supervised(dir);
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.equal(await supervisor.workStatus(), null);
  assert.equal(await supervisor.detachAndRelease(), false);
});
// Final review finding 1: a restart while a replacement is ending the old group must not start a
// host beside that group, even if the kill reports success while an agent of the group lives.
test("restart during a replacement waits for the old group to be empty", async () => {
  const dir = tempDir();
  const old = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app", FAKE_HOST_MODE: "grandchild", FAKE_HOST_PIDS: join(dir, "old-pids") });
  const agent = () => Number(readFileSync(join(dir, "old-pids"), "utf8").split("\n").find((l) => l.startsWith("agent "))!.split(" ")[1]);
  await until(() => existsSync(join(dir, "old-pids")) && readFileSync(join(dir, "old-pids"), "utf8").includes("agent "));
  let release!: () => void;
  const gate = new Promise<void>((resolve) => (release = resolve));
  let first = true;
  const { supervisor, spawned } = await supervised(
    dir,
    {
      expectedVersion: "0.0.0+new",
      stuckRetryMs: 100,
      // For the old group: ends only the leader and reports success while its agent lives on.
      // Any other group (the new host, at stop) is ended for real.
      killGroup: async (pgid, grace, wait) => {
        if (pgid !== old.pid) return killGroup(pgid, grace, wait);
        try {
          process.kill(old.pid!, "SIGKILL");
        } catch {}
        if (first) {
          first = false;
          await gate;
        }
        return true;
      },
    },
    { FAKE_HOST_VERSION: "0.0.0+new" },
  );
  supervisor.start();
  await until(() => !alive(old.pid!));
  void supervisor.restart();
  await pause(300);
  assert.equal(spawned(), 0, "restart does not start beside the old group");
  release();
  await pause(400);
  assert.equal(spawned(), 0, "a kill that reported success with the group alive still holds");
  assert.equal(supervisor.state.phase, "stuck");
  process.kill(agent(), "SIGKILL");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(spawned(), 1);
});

// Final review finding 2: only an explicit app owner, in host.json and in /health, makes a host
// replaceable; a record without owner whose server says "service" is never signalled.
test("a host without an explicit app owner is never signalled, even on a version mismatch", async () => {
  const dir = tempDir();
  const host = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", FAKE_HOST_NO_OWNER: "1", FAKE_HOST_HEALTH_OWNER: "service" });
  let signalled = 0;
  const { supervisor, spawned } = await supervised(dir, {
    expectedVersion: "0.0.0+new",
    killGroup: async () => {
      signalled += 1;
      return true;
    },
  });
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.equal(signalled, 0);
  assert.equal(supervisor.state.mode, "attached");
  assert.equal(supervisor.state.updateNeeded, true);
  assert.equal(spawned(), 0);
  assert.equal(alive(host.pid!), true);
  // An explicit app owner in host.json but "service" in /health (a detached host) is not enough either.
  const dir2 = tempDir();
  await outsideHost(dir2, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app", FAKE_HOST_HEALTH_OWNER: "service" });
  const second = await supervised(dir2, { expectedVersion: "0.0.0+new", killGroup: async () => ((signalled += 1), true) });
  second.supervisor.start();
  await until(() => second.supervisor.state.phase === "blocked" || second.supervisor.state.phase === "ready");
  await pause(200);
  assert.equal(signalled, 0);
});
// Final review 570fbc8bc4 finding 2: a host detached through its own route says "service";
// stop() must leave it running, and a stop during an in-flight detach waits for its answer.
test("stop leaves a host running that its own server reports detached", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir);
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  const response = await fetch(`http://127.0.0.1:${supervisor.state.announce!.port}/lifecycle/detach`, {
    method: "POST",
    headers: { authorization: `Bearer ${supervisor.state.token}` },
  });
  assert.equal(response.status, 200);
  await supervisor.stop();
  assert.equal(alive(pid), true, "a host now owned by no app is not killed");
});

test("stop during an in-flight detach waits for it and then leaves the host running", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_DETACH_DELAY_MS: "300" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  const detached = supervisor.detachAndRelease();
  await supervisor.stop();
  assert.equal(await detached, true);
  assert.equal(alive(pid), true);
});

// Final review 570fbc8bc4 finding 3: an earlier replacement's late cleanup must not clear a newer
// replacement's pending group.
test("a late cleanup of an earlier replacement does not release a newer replacement's group", async () => {
  const dir = tempDir();
  const a = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app", FAKE_HOST_PIDS: join(dir, "a-pids") });
  let releaseA!: () => void;
  const gateA = new Promise<void>((resolve) => (releaseA = resolve));
  let releaseB!: () => void;
  const gateB = new Promise<void>((resolve) => (releaseB = resolve));
  let b: ChildProcess | null = null;
  const { supervisor, spawned } = await supervised(
    dir,
    {
      expectedVersion: "0.0.0+new",
      stuckRetryMs: 100,
      killGroup: async (pgid, grace, wait) => {
        if (pgid === a.pid) {
          try {
            process.kill(a.pid!, "SIGKILL");
          } catch {}
          await gateA;
          return true;
        }
        if (b !== null && pgid === b.pid) {
          try {
            process.kill(b.pid!, "SIGKILL"); // the leader only: B's agent lives on
          } catch {}
          await gateB;
          return true;
        }
        return killGroup(pgid, grace, wait);
      },
    },
    { FAKE_HOST_VERSION: "0.0.0+new" },
  );
  supervisor.start();
  await until(() => !alive(a.pid!)); // replacement A is ending A, held at its gate
  b = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app", FAKE_HOST_MODE: "grandchild", FAKE_HOST_PIDS: join(dir, "b-pids") });
  await until(() => readFileSync(join(dir, "b-pids"), "utf8").includes("agent "));
  const bAgent = Number(readFileSync(join(dir, "b-pids"), "utf8").split("\n").find((l) => l.startsWith("agent "))!.split(" ")[1]);
  void supervisor.restart(); // A's group is empty: the next look-up finds B and starts replacing it
  await until(() => !alive(b!.pid!));
  releaseA(); // A's late cleanup
  await pause(200);
  releaseB();
  await pause(200);
  void supervisor.restart();
  await pause(400);
  assert.equal(spawned(), 0, "nothing starts while B's agent lives");
  assert.equal(supervisor.state.phase, "stuck");
  process.kill(bAgent, "SIGKILL");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
});

// Final review 570fbc8bc4 finding 6: a verified host of another version that cannot be proven
// replaceable (Windows records pgid 0) is used and marked, not left blocked.
test("a host of another version without its own group recorded is attached with update needed", async () => {
  const dir = tempDir();
  const host = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: "app", FAKE_HOST_PGID: "0" });
  let signalled = 0;
  const { supervisor, spawned } = await supervised(dir, {
    expectedVersion: "0.0.0+new",
    killGroup: async () => ((signalled += 1), true),
  });
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.equal(supervisor.state.mode, "attached");
  assert.equal(supervisor.state.updateNeeded, true);
  assert.equal(supervisor.state.pid, host.pid);
  assert.equal(signalled, 0);
  assert.equal(spawned(), 0);
});
