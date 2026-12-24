// One server per machine (PRD /lifecycle): the app attaches to this data dir's running host and
// starts one only when none answers. Regression tests for GOAT v1's "two servers" problems
// (thread store split, port takeover 401, Windows lookup skipped), against real fake-host processes.
import { compatibleHostForStagedApp } from "./updates/stagedHostCompatibility.ts";
import { canReplaceHost } from "./hostReleaseOrder.ts";
import assert from "node:assert/strict";
import { spawn, type ChildProcess } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseHostRecord, probeHost, readHostRecord, readHostRecordState } from "./hostAttach.ts";
import { HostSupervisor, killGroup, type HostState } from "./hostSupervisor.ts";
import { cleanHostTestEnv } from "./test-fixtures/cleanTestEnv.ts";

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
    env: cleanHostTestEnv({ GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: String(port), GOAT2_HOST_OWNER: "service", ...env }),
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
    env: cleanHostTestEnv({ GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: String(port), FAKE_HOST_PIDS: pidsFile, ...fakeEnv }),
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
    ownerId: null,
    startedAtMs: null,
    dataDir: null,
    screenRelayCredential: null,
  });
  const credential = "A".repeat(42) + "_";
  assert.equal(parseHostRecord(JSON.stringify({ pid: 10, port: 1, generation: 1, instance: "i", screenRelayCredential: credential }))!.screenRelayCredential, credential);
  assert.equal(parseHostRecord(JSON.stringify({ pid: 10, port: 1, generation: 1, instance: "i", screenRelayCredential: "short" }))!.screenRelayCredential, null);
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

test("version: a host of another version is attached and marked, never ended, whoever owns it", async () => {
  for (const owner of ["service", "app"]) {
    const dir = tempDir();
    const host = await outsideHost(dir, { FAKE_HOST_VERSION: "0.0.0+old", GOAT2_HOST_OWNER: owner });
    const marked = await supervised(dir, { expectedVersion: "0.0.0+new" }, { FAKE_HOST_VERSION: "0.0.0+new" });
    marked.supervisor.start();
    await until(() => marked.supervisor.state.phase === "ready");
    assert.equal(marked.supervisor.state.mode, "attached", owner);
    assert.equal(marked.supervisor.state.updateNeeded, true, owner);
    assert.equal(marked.supervisor.state.announce?.serviceVersion, owner === "service" ? "0.0.0+old" : undefined, owner);
    assert.equal(marked.spawned(), 0, owner);
    await marked.supervisor.stop();
    assert.equal(alive(host.pid!), true, owner);
  }
});

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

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

// Final review 30e7866181 finding 1: restart and quit never end a host that detached itself, even
// before the app saw it ready.
test("restart leaves a host running that detached itself, and attaches to it", async () => {
  const dir = tempDir();
  const { supervisor, spawned } = await supervised(dir);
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
  await supervisor.restart();
  await until(() => supervisor.state.mode === "attached" && supervisor.state.phase === "ready");
  assert.equal(alive(pid), true);
  assert.equal(supervisor.state.pid, pid);
  assert.equal(spawned(), 1, "no second host");
});

test("quit leaves a host running that detached itself before the app saw it ready", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_ANNOUNCE_DELAY_MS: "5000" });
  supervisor.start();
  await until(() => readHostRecord(dir) !== null && supervisor.state.pid !== null);
  const record = readHostRecord(dir)!;
  const pid = record.pid;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  assert.notEqual(supervisor.state.phase, "ready");
  const response = await fetch(`http://127.0.0.1:${record.port}/lifecycle/detach`, {
    method: "POST",
    headers: { authorization: `Bearer ${record.token}` },
  });
  assert.equal(response.status, 200);
  await supervisor.stop();
  assert.equal(alive(pid), true);
});

// Final review 30e7866181 finding 3: a count answered by a host that is no longer current is
// unknown, so quit asks.
test("a work count answered after the app stopped owning that host is unknown", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, { attachWatchMs: 60_000 }, { FAKE_HOST_BUSY: "0", FAKE_HOST_LIFECYCLE_DELAY_MS: "500" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  const pending = supervisor.workStatus(3_000);
  // The host detaches itself meanwhile; restart then attaches to it (it stays alive and its late
  // "zero" does arrive), so the answer is about a host this app no longer owns.
  await fetch(`http://127.0.0.1:${supervisor.state.announce!.port}/lifecycle/detach`, {
    method: "POST",
    headers: { authorization: `Bearer ${supervisor.state.token}` },
  });
  await supervisor.restart();
  await until(() => supervisor.state.mode === "attached");
  assert.equal(alive(pid), true);
  assert.equal(await pending, null);
});
// Final review a20d497715 finding 1: the host decides; whichever of stop and detach comes first wins,
// and the state the app ends in matches it.
test("stop first: a late detach is refused and the host ends", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir);
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  const stopped = supervisor.stop();
  assert.equal(await supervisor.detachAndRelease(), false);
  await stopped;
  assert.equal(alive(pid), false);
});

test("restart during an in-flight detach ends attached, watched, and replaced when that host dies", async () => {
  const dir = tempDir();
  const { supervisor, spawned } = await supervised(dir, {}, { FAKE_HOST_DETACH_DELAY_MS: "300" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  const detached = supervisor.detachAndRelease();
  await supervisor.restart();
  assert.equal(await detached, true);
  assert.equal(supervisor.state.mode, "attached");
  assert.equal(supervisor.state.pid, pid);
  assert.equal(alive(pid), true, "restart did not end the detached host");
  // The attached watch notices its end and the app starts its own host.
  process.kill(pid, "SIGKILL");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(spawned(), 2);
});
// Final review a65106bb77 finding 1: a detach that wins while the stop request is in flight, with
// the reply lost, must not lead to a fallback signal.
test("a lost stop reply after the host detached itself leaves the host running", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_STOP_DETACHES_SILENTLY: "1" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  await supervisor.stop();
  assert.equal(alive(pid), true);
});

// Final review a65106bb77 finding 4: a released host whose record is gone is looked up again,
// never shown ready on a dead pid.
// Final review a3d3d2f7ab finding 1: a host.json the app cannot read is no proof that its host never
// published a token. A host that detached itself stays running, whether its stop answer arrives or
// is lost (then its stdin decides).
for (const [how, env] of [
  ["the stop request is answered", {}],
  ["the stop reply is lost", { FAKE_HOST_STOP_DROPS: "1" }],
] as const) {
  test(`an unreadable host.json after the host detached itself never leads to a signal (${how})`, async () => {
    const dir = tempDir();
    let signals = 0;
    const { supervisor } = await supervised(
      dir,
      {
        killGroup: async () => {
          signals += 1;
          return true;
        },
      },
      env,
    );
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
    // A real read error (EACCES) on the record the host keeps.
    chmodSync(join(dir, "host.json"), 0o000);
    assert.equal(readHostRecordState(dir).kind, "unreadable");
    // Bounded: a regression (a signal on a host that never exits) fails here instead of hanging.
    await Promise.race([
      supervisor.stop(),
      pause(5_000).then(() => {
        throw new Error("stop() did not settle");
      }),
    ]);
    assert.equal(signals, 0, "no group signal for a host that detached itself");
    assert.equal(alive(pid), true);
  });
}

test("host.json read: a missing file, an unreadable one, and one that does not parse are told apart", () => {
  const dir = tempDir();
  assert.deepEqual(readHostRecordState(dir), { kind: "missing" });
  writeFileSync(join(dir, "host.json"), "{");
  assert.equal(readHostRecordState(dir).kind, "unreadable");
  assert.equal(readHostRecord(dir), null);
});

test("a detached host that exits right away is not left shown as ready", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_DETACH_THEN_EXIT: "1" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const first = supervisor.state.pid!;
  assert.equal(await supervisor.detachAndRelease(), true);
  await until(() => !alive(first));
  await until(() => supervisor.state.phase === "ready" && supervisor.state.pid !== first && supervisor.state.pid !== null && alive(supervisor.state.pid));
});

// Final review a65106bb77 finding 2: restart acts on the child it started with; crash recovery
// cannot start a host that restart then ends.
test("restart while the host accepts the stop and exits gives exactly one new, living host", async () => {
  const dir = tempDir();
  const { supervisor, spawned } = await supervised(dir, { restartDelayMs: () => 0 });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const first = supervisor.state.pid!;
  await supervisor.restart();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  await pause(300);
  assert.equal(spawned(), 2, "one replacement, no recovery spawn beside it");
  assert.notEqual(supervisor.state.pid, first);
  assert.equal(alive(supervisor.state.pid!), true);
  assert.equal(supervisor.state.restarts, 0, "not counted as a crash");
});
// Final review 317a85e9ec finding 1: with the stop request lost, a detach that commits a moment
// later must win; the app never signals on a snapshot taken before it.
test("a detach committed after a lost stop request keeps the host running", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_STOP_DROPS: "1" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  const port = supervisor.state.announce!.port!;
  const token = supervisor.state.token!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  const stopped = supervisor.stop();
  await pause(100);
  const response = await fetch(`http://127.0.0.1:${port}/lifecycle/detach`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}` },
  });
  assert.equal(response.status, 200);
  await stopped;
  assert.equal(alive(pid), true);
});

// Final review f8e1ffddc3 finding 2: the app signals its host's group only after the host agreed or
// exited; a host that did neither when its stdin closed is left running, never signalled on a file
// read outside the host's lock.
test("a host that neither answers nor stops when its stdin closes is left running", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_STOP_DROPS: "1" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  cleanups.push(() => {
    if (alive(pid)) process.kill(pid, "SIGKILL");
  });
  await supervisor.stop();
  assert.equal(alive(pid), true);
});

test("a host that does not answer but stops on stdin EOF ends, and its group is cleaned", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_STOP_DROPS: "1", FAKE_HOST_EOF_STOPS: "1", FAKE_HOST_MODE: "grandchild" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  const pid = supervisor.state.pid!;
  // The agent writes its line once its SIGTERM handler is installed (fake-host.mjs): wait for it.
  const agentLine = () => readFileSync(join(dir, "app-pids"), "utf8").split("\n").find((l) => l.startsWith("agent "));
  await until(() => agentLine() !== undefined);
  const agent = Number(agentLine()!.split(" ")[1]);
  await supervisor.stop();
  assert.equal(alive(pid), false);
  assert.equal(alive(agent), false, "what the host left in its group is cleaned up");
});
test("a spawned host that never wrote its record (stuck before it serves) is ended on quit", async () => {
  const dir = tempDir();
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_NO_RECORD: "1" });
  supervisor.start();
  await until(() => supervisor.state.pid !== null);
  const pid = supervisor.state.pid!;
  await supervisor.stop();
  assert.equal(alive(pid), false);
});

// Owner rule 2026-11-29 (R-L slice 1b): "Restart GOAT host" replaces an attached host only when it is
// proven started by this app install (v1 owner log + runtime record, matched by the host's own
// /health) and idle; otherwise it says why and changes nothing.
const OLD = { FAKE_HOST_VERSION: "goat2-v1.0.0", GOAT2_HOST_OWNER: "app" };

test("app start replaces an idle older host proven to belong to this install", async () => {
  const dir = tempDir();
  const old = await outsideHost(dir, { ...OLD, GOAT2_APP_OWNER_ID: "install-a" });
  const { supervisor, spawned } = await supervised(dir, { expectedVersion: "goat2-v1.3.0", autoReplaceOwnerId: "install-a" }, { FAKE_HOST_VERSION: "goat2-v1.3.0", GOAT2_APP_OWNER_ID: "install-a" });
  supervisor.start();
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready", 3_000);
  assert.equal(alive(old.pid!), false);
  assert.equal(spawned(), 1);
});

test("app start queues a busy older host and replaces it after the runs finish", async () => {
  const dir = tempDir();
  const busyFile = join(dir, "busy");
  const lifecycleLog = join(dir, "lifecycle-requests");
  writeFileSync(busyFile, "1");
  const { old, supervisor, spawned } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_BUSY_FILE: busyFile, FAKE_HOST_LIFECYCLE_LOG: lifecycleLog }, { autoReplaceOwnerId: "install-a", idleRetryMs: 50 });
  await until(() => supervisor.state.replaceQueued);
  await until(() => existsSync(lifecycleLog));
  assert.equal(alive(old.pid!), true);
  assert.equal(spawned(), 0);
  writeFileSync(busyFile, "0");
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(alive(old.pid!), false);
  assert.equal(spawned(), 1);
  assert.equal(supervisor.state.replaceQueued, false);
});

test("app start never asks an unproven older host to stop", async () => {
  for (const env of [
    { GOAT2_HOST_OWNER: "service" },
    { GOAT2_APP_OWNER_ID: "install-b" },
    { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_OWNER_LOG: "skip" },
    { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_PGID: "0" },
  ]) {
    const dir = tempDir();
    const stopLog = join(dir, "stop-requests");
    let signals = 0;
    const { old, supervisor, spawned } = await attachedToOld(dir, { ...env, FAKE_HOST_STOP_IDLE_LOG: stopLog }, {
      autoReplaceOwnerId: "install-a", idleRetryMs: 50,
      killGroup: async () => { signals += 1; return true; },
    });
    await until(() => !supervisor.state.replaceQueued);
    assert.equal(supervisor.state.updateNeeded, true);
    assert.equal(alive(old.pid!), true);
    assert.equal(existsSync(stopLog), false);
    assert.equal(signals, 0);
    assert.equal(spawned(), 0);
    await supervisor.stop();
  }
});

test("app start leaves a same-version host attached", async () => {
  const dir = tempDir();
  const stopLog = join(dir, "stop-requests");
  const old = await outsideHost(dir, { ...OLD, GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_STOP_IDLE_LOG: stopLog });
  const { supervisor, spawned } = await supervised(dir, { expectedVersion: OLD.FAKE_HOST_VERSION, autoReplaceOwnerId: "install-a" });
  supervisor.start();
  await until(() => supervisor.state.mode === "attached" && supervisor.state.phase === "ready");
  await pause(200);
  assert.equal(supervisor.state.updateNeeded, false);
  assert.equal(supervisor.state.replaceQueued, false);
  assert.equal(existsSync(stopLog), false);
  assert.equal(alive(old.pid!), true);
  assert.equal(spawned(), 0);
});

test("the menu can cancel an automatically queued replacement", async () => {
  const dir = tempDir();
  const busyFile = join(dir, "busy");
  writeFileSync(busyFile, "1");
  const { old, supervisor, spawned } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_BUSY_FILE: busyFile }, { autoReplaceOwnerId: "install-a", idleRetryMs: 50 });
  await until(() => supervisor.state.replaceQueued);
  supervisor.cancelReplaceWhenIdle();
  writeFileSync(busyFile, "0");
  await pause(200);
  assert.equal(alive(old.pid!), true);
  assert.equal(spawned(), 0);
  assert.equal(supervisor.state.replaceQueued, false);
});

test("stop cancels an automatically queued replacement", async () => {
  const dir = tempDir();
  const busyFile = join(dir, "busy");
  const lifecycleLog = join(dir, "lifecycle-requests");
  writeFileSync(busyFile, "1");
  const { old, supervisor, spawned } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_BUSY_FILE: busyFile, FAKE_HOST_LIFECYCLE_LOG: lifecycleLog }, { autoReplaceOwnerId: "install-a", idleRetryMs: 50 });
  await until(() => supervisor.state.replaceQueued);
  await until(() => existsSync(lifecycleLog));
  await supervisor.stop();
  writeFileSync(busyFile, "0");
  await pause(200);
  assert.equal(alive(old.pid!), true);
  assert.equal(spawned(), 0);
  assert.equal(supervisor.state.replaceQueued, false);
});

async function attachedToOld(dir: string, hostEnv: Record<string, string>, extra: Partial<ConstructorParameters<typeof HostSupervisor>[0]> = {}) {
  const old = await outsideHost(dir, { ...OLD, ...hostEnv });
  const s = await supervised(dir, { expectedVersion: "goat2-v1.3.0", ...extra }, { FAKE_HOST_VERSION: "goat2-v1.3.0", GOAT2_APP_OWNER_ID: "install-a" });
  s.supervisor.start();
  await until(() => s.supervisor.state.phase === "ready" && s.supervisor.state.mode === "attached");
  assert.equal(s.supervisor.state.updateNeeded, true);
  return { old, ...s };
}

test("Restart GOAT host replaces an idle older host this app install started, and starts its own", async () => {
  const dir = tempDir();
  const { old, supervisor, spawned } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a" });
  const outcome = await supervisor.replaceAttached("install-a");
  assert.equal(outcome.kind, "replaced");
  await until(() => !alive(old.pid!));
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(spawned(), 1, "exactly one host of its own");
  assert.equal(supervisor.state.updateNeeded, false);
});

test("Restart GOAT host refuses a host it cannot prove its own, says why, and signals nothing", async () => {
  const cases: Array<[string, Record<string, string>, RegExp]> = [
    ["another install", { GOAT2_APP_OWNER_ID: "install-b" }, /another GOAT 2 app started it/],
    ["a service", { GOAT2_HOST_OWNER: "service", GOAT2_APP_OWNER_ID: "install-a" }, /background host/],
    ["no owner record", {}, /without an app owner record/],
    ["no owner log line", { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_OWNER_LOG: "skip" }, /owner log names another server start/],
    ["another data dir on /health", { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_HEALTH_DATA_DIR: "/nonexistent/elsewhere" }, /does not report the start/],
    ["no process group (Windows shape)", { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_PGID: "0" }, /process group cannot be proven/],
    ["another process identity (reused pid)", { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_IDENTITY: "Mon Jan  1 00:00:00 2001 bogus" }, /not running as recorded/],
  ];
  for (const [name, env, reason] of cases) {
    const dir = tempDir();
    let signals = 0;
    const { old, supervisor, spawned } = await attachedToOld(dir, env, {
      killGroup: async () => {
        signals += 1;
        return true;
      },
    });
    const outcome = await supervisor.replaceAttached("install-a");
    assert.equal(outcome.kind, "refused", name);
    assert.match(outcome.kind === "refused" ? outcome.reason : "", reason, name);
    await pause(100);
    assert.equal(alive(old.pid!), true, name);
    assert.equal(signals, 0, name);
    assert.equal(spawned(), 0, name);
    assert.equal(supervisor.state.mode, "attached", name);
    await supervisor.stop();
  }
});

test("Restart GOAT host waits while runs are in flight and replaces the host once they finish", async () => {
  const dir = tempDir();
  const busyFile = join(dir, "busy");
  writeFileSync(busyFile, "2");
  const { old, supervisor, spawned } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_BUSY_FILE: busyFile }, { idleRetryMs: 50 });
  const now = await supervisor.replaceAttached("install-a");
  assert.equal(now.kind, "busy");
  assert.equal(now.kind === "busy" ? now.busyThreads : 0, 2);
  assert.equal(alive(old.pid!), true, "busy work is never cut");
  const later = supervisor.replaceAttachedWhenIdle("install-a");
  await until(() => supervisor.state.replaceQueued);
  await pause(200);
  assert.equal(alive(old.pid!), true, "still waiting while busy");
  writeFileSync(busyFile, "0");
  assert.equal((await later).kind, "replaced");
  await until(() => !alive(old.pid!));
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(supervisor.state.replaceQueued, false);
  assert.equal(spawned(), 1);
});

test("a queued Restart GOAT host can be cancelled and leaves the host running", async () => {
  const dir = tempDir();
  const busyFile = join(dir, "busy");
  writeFileSync(busyFile, "1");
  const { old, supervisor, spawned } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_BUSY_FILE: busyFile }, { idleRetryMs: 50 });
  const later = supervisor.replaceAttachedWhenIdle("install-a");
  await until(() => supervisor.state.replaceQueued);
  supervisor.cancelReplaceWhenIdle();
  const outcome = await later;
  assert.equal(outcome.kind, "refused");
  writeFileSync(busyFile, "0");
  await pause(200);
  assert.equal(alive(old.pid!), true);
  assert.equal(spawned(), 0);
  assert.equal(supervisor.state.replaceQueued, false);
});

// Final review 72d03cd886 finding 4: the host decides idle itself; work that started after the
// app's proof saw none makes stop-if-idle refuse, and nothing is signalled or started.
test("Restart GOAT host leaves the host running when it refuses as busy after an idle proof", async () => {
  const dir = tempDir();
  let signals = 0;
  const { old, supervisor, spawned } = await attachedToOld(
    dir,
    { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_STOP_IDLE_BUSY: "1" },
    {
      killGroup: async () => {
        signals += 1;
        return true;
      },
    },
  );
  const outcome = await supervisor.replaceAttached("install-a");
  assert.equal(outcome.kind, "busy");
  await pause(100);
  assert.equal(alive(old.pid!), true);
  assert.equal(signals, 0);
  assert.equal(spawned(), 0);
  assert.equal(supervisor.state.mode, "attached");
});

// Final review 72d03cd886 finding 3: a queued restart whose host goes away (stopped by hand) ends
// quietly; the app's own host is not reported as "can't restart".
test("a queued Restart GOAT host ends quietly when its host is stopped meanwhile", async () => {
  const dir = tempDir();
  const busyFile = join(dir, "busy");
  writeFileSync(busyFile, "1");
  const { old, supervisor } = await attachedToOld(dir, { GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_BUSY_FILE: busyFile }, { idleRetryMs: 50 });
  const later = supervisor.replaceAttachedWhenIdle("install-a");
  await until(() => supervisor.state.replaceQueued);
  process.kill(old.pid!, "SIGTERM");
  const outcome = await later;
  assert.deepEqual(outcome, { kind: "refused", reason: "cancelled." });
  await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
  assert.equal(supervisor.state.replaceQueued, false);
});

// Final review 206415dfe1 finding 1: the host and the app read ps identity in different locales and
// time zones (the host gets the login shell's LANG/TZ, an app opened from Finder none); the identity
// is compared in one fixed form, so a host that is ours is still proven and replaced.
test("Restart GOAT host proves its host across different locales and time zones", async () => {
  const dir = tempDir();
  const saved = { LANG: process.env.LANG, LC_ALL: process.env.LC_ALL, TZ: process.env.TZ };
  process.env.LANG = "ko_KR.UTF-8";
  delete process.env.LC_ALL;
  process.env.TZ = "Asia/Seoul";
  try {
    const { old, supervisor, spawned } = await attachedToOld(dir, {
      GOAT2_APP_OWNER_ID: "install-a",
      LANG: "ja_JP.UTF-8",
      TZ: "America/New_York",
    });
    const outcome = await supervisor.replaceAttached("install-a");
    assert.equal(outcome.kind, "replaced", JSON.stringify(outcome));
    await until(() => !alive(old.pid!));
    await until(() => supervisor.state.mode === "owned" && supervisor.state.phase === "ready");
    assert.equal(spawned(), 1);
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
});

test("launching an older desktop cannot replace a newer live host, including the manual restart action", async () => {
  const dir = tempDir();
  const stopLog = join(dir, "stop-log");
  const old = await outsideHost(dir, { ...OLD, FAKE_HOST_VERSION: "goat2-v1.8.0", GOAT2_APP_OWNER_ID: "install-a", FAKE_HOST_STOP_IDLE_LOG: stopLog });
  const { supervisor, spawned } = await supervised(dir, { expectedVersion: "goat2-v1.3.0", autoReplaceOwnerId: "install-a", attachWatchMs: 30 });
  supervisor.start();
  await until(() => supervisor.state.mode === "attached" && supervisor.state.phase === "ready");
  assert.equal(supervisor.state.replaceQueued, false);
  const result = await supervisor.replaceAttached("install-a");
  assert.equal(result.kind, "refused");
  assert.equal(existsSync(stopLog), false);
  assert.equal(alive(old.pid!), true);
  assert.equal(spawned(), 0);
  old.kill("SIGTERM");
  await until(() => supervisor.state.phase === "blocked");
  assert.equal(spawned(), 0, "the obsolete app cannot fill a restarting host's vacant slot");
});

test("only ordered releases on the running host's train can replace it; dev hashes have no order", () => {
  assert.ok(canReplaceHost("goat2-v1.2.0-nightly.20261210.2", "goat2-v1.2.0-nightly.20261210.11"));
  assert.ok(!canReplaceHost("goat2-v1.2.0-nightly.20261210.11", "goat2-v1.2.0-nightly.20261210.2"));
  assert.ok(!canReplaceHost("goat2-v1.2.0-nightly.2", "goat2-v1.2.0"));
  assert.ok(canReplaceHost("goat2-v1.2.0-nightly.99999999", "goat2-v1.2.0-nightly.20261210.1"));
  assert.ok(!canReplaceHost("0.0.0+dev", "0.0.0+ffff"));
  assert.ok(canReplaceHost("0.0.0+dev", "0.0.0+dev"));
  assert.ok(!canReplaceHost("", ""));
});

test("a staged UI across several releases keeps an active app-managed host until it becomes idle", async () => {
  const dataDir = tempDir();
  const busy = join(dataDir, "busy");
  writeFileSync(busy, "1");
  const owner = { GOAT2_APP_OWNER_ID: "install-a", GOAT2_HOST_OWNER: "app", FAKE_HOST_VERSION: "goat2-v1.0.0", FAKE_HOST_BUSY_FILE: busy, FAKE_HOST_EOF_STOPS: "1" };
  const { supervisor: previous } = await supervised(dataDir, {expectedVersion:owner.FAKE_HOST_VERSION}, owner);
  previous.start();
  await until(() => previous.state.phase === "ready");
  const record = readHostRecord(dataDir)!;
  cleanups.push(() => { if (alive(record.pid)) process.kill(record.pid, "SIGKILL"); });
  const stagedPath = join(dataDir, "Staged.app");
  const archive = join(stagedPath, "Contents/Resources/app.asar");
  mkdirSync(archive, {recursive:true});
  const args = { dataDir, stagedPath, expectedPid: record.pid, targetVersion: "1.12.0", platform: "darwin" as const };
  const writeStamp = (version:string, epoch?:string) => writeFileSync(join(archive, "build-info.json"), JSON.stringify({ channel:"stable",hostVersion:version,desktopHostCompatibility:epoch }));
  assert.equal(await compatibleHostForStagedApp(args), null);
  for (const epoch of [undefined, "a-breaking-wire-or-storage-epoch"]) {
    writeStamp("goat2-v1.12.0", epoch);
    assert.equal(await compatibleHostForStagedApp(args), null);
  }
  writeStamp("goat2-v1.11.0", "test-epoch");
  assert.equal(await compatibleHostForStagedApp(args), null);
  writeStamp("goat2-v1.12.0", "test-epoch");
  const identity = await compatibleHostForStagedApp(args);
  assert.deepEqual(identity, {pid:record.pid, instance:record.instance});
  assert.equal(await previous.releaseForUpdate({pid:record.pid, instance:"replaced"}), false);
  assert.equal(await previous.releaseForUpdate(identity!), true);
  assert.equal(previous.state.mode, "attached");
  assert.equal(previous.state.owner, "app");
  await previous.stop();
  assert.equal(alive(record.pid), true);
  const {supervisor:next} = await supervised(dataDir, {expectedVersion:"goat2-v1.12.0", autoReplaceOwnerId:"install-a", idleRetryMs:50}, {...owner, FAKE_HOST_VERSION:"goat2-v1.12.0"});
  next.start();
  await until(() => next.state.mode === "attached" && next.state.replaceQueued);
  assert.equal(next.state.pid, record.pid);
  writeFileSync(busy, "0");
  await until(() => next.state.mode === "owned" && next.state.phase === "ready");
  assert.equal(alive(record.pid), false);
});

test("the final owned-host stop refuses a busy host before an incompatible update", async () => {
  const dir = tempDir();
  const busy = join(dir, "busy");
  writeFileSync(busy, "1");
  const {supervisor} = await supervised(dir, {}, { FAKE_HOST_VERSION:"goat2-v1.0.0", FAKE_HOST_BUSY_FILE:busy, GOAT2_HOST_OWNER:"app" });
  supervisor.start();
  await until(() => supervisor.state.phase === "ready");
  assert.notEqual((await supervisor.stopForUpdate("0.9.0", false)).kind, "stopped");
  assert.notEqual((await supervisor.stopForUpdate("1.10.0", false)).kind, "stopped");
  assert.equal(alive(supervisor.state.pid!),true);
  writeFileSync(busy,"0");
  assert.equal((await supervisor.stopForUpdate("1.10.0", false)).kind, "stopped");
  await supervisor.stop();
  assert.equal(supervisor.state.phase,"stopped");
});

test("the final owned-host stop allows explicit cross-channel switches when idle", async () => {
  const dir = tempDir(), busy = join(dir, "busy");
  writeFileSync(busy, "1");
  const { supervisor } = await supervised(dir, {}, { FAKE_HOST_VERSION: "goat2-v0.1.0", FAKE_HOST_BUSY_FILE: busy, GOAT2_HOST_OWNER: "app" });
  supervisor.start(); await until(() => supervisor.state.phase === "ready");
  assert.notEqual((await supervisor.stopForUpdate("0.2.0-nightly.20261220.1", false)).kind, "stopped");
  writeFileSync(busy, "0");
  assert.equal((await supervisor.stopForUpdate("0.2.0-nightly.20261220.1", false)).kind, "stopped");
  await supervisor.stop(); assert.equal(supervisor.state.phase, "stopped");
});
