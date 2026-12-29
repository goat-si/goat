import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, existsSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test, type TestContext } from "node:test";
import { fileURLToPath } from "node:url";
import {
  HostSupervisor,
  groupAlive,
  endRecordedEngineGroups,
  killGroup,
  parseAnnounce,
  type HostPhase,
  type HostState,
  type KillGroupOptions,
  type ProcessTreeOps,
} from "./hostSupervisor.ts";
import { cleanHostTestEnv } from "./test-fixtures/cleanTestEnv.ts";
import { applyHostMallocEnv } from "./backend/hostMallocEnv.ts";

const FAKE_HOST = fileURLToPath(new URL("./test-fixtures/fake-host.mjs", import.meta.url));

// A failing assertion skips that test's stop(); stop every supervisor at the end so leaked fake
// hosts never keep the test process alive.
const supervisors: HostSupervisor[] = [];
after(() => Promise.all(supervisors.map((supervisor) => supervisor.stop())).then(() => undefined));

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

/** killGroup that reports the group still alive (without touching it) the first time, then works. */
function survivesFirstKill(): (pgid: number, graceMs: number, killWaitMs?: number, options?: KillGroupOptions) => Promise<boolean> {
  let calls = 0;
  return (pgid, graceMs, killWaitMs, options) => (++calls === 1 ? Promise.resolve(false) : killGroup(pgid, graceMs, killWaitMs, options));
}

/**
 * killGroup whose calls wait until the test releases them, so "nothing happens while the group is still being ended"
 * holds for as long as the test looks, whatever the load (optionally the first call reports a surviving group without
 * touching it, as survivesFirstKill). Call it before harness(): its release runs before the harness stops the supervisor.
 */
function heldKills(t: TestContext, options: { readonly firstSurvives?: boolean } = {}) {
  let release: () => void = () => undefined;
  const released = new Promise<void>((resolve) => {
    release = resolve;
  });
  let calls = 0;
  const kill = async (pgid: number, graceMs: number, killWaitMs?: number, killOptions?: KillGroupOptions): Promise<boolean> => {
    calls += 1;
    if (options.firstSurvives === true && calls === 1) return false;
    await released;
    return killGroup(pgid, graceMs, killWaitMs, killOptions);
  };
  t.after(() => release());
  return { kill, release: () => release(), calls: () => calls };
}

/**
 * Another platform's process ops over a pid that always answers alive: on Windows, once the host's
 * exit was seen, its pid may already belong to an unrelated process (corpus windows-fast-pid-reuse).
 */
function strangerHoldsThePid(platform: NodeJS.Platform): ProcessTreeOps & { readonly sent: NodeJS.Signals[] } {
  const sent: NodeJS.Signals[] = [];
  return { platform, alive: () => true, signal: (_pgid, signal) => void sent.push(signal), sent };
}

test("Windows: a host pid whose exit was seen is never signalled, even when that pid answers alive again", async () => {
  const ops = strangerHoldsThePid("win32");
  assert.equal(await killGroup(4242, 0, 0, { ops, leaderExited: () => true }), true);
  assert.deepEqual(ops.sent, [], "taskkill was sent to a pid the host no longer owns");
});

test("Windows: a host that exits during the grace wait gets no SIGKILL at its reused pid", async () => {
  const ops = strangerHoldsThePid("win32");
  let exited = false;
  const signal = ops.signal;
  const watched: ProcessTreeOps = { ...ops, signal: (pgid, sig) => { signal(pgid, sig); if (sig === "SIGTERM") exited = true; } };
  assert.equal(await killGroup(4242, 50, 0, { ops: watched, leaderExited: () => exited }), true);
  assert.deepEqual(ops.sent, ["SIGTERM"], "a SIGKILL (taskkill /F) went to the reused pid");
});

test("POSIX: the group is still signalled after its leader exited (its agents keep the group)", async () => {
  const ops = strangerHoldsThePid("darwin");
  assert.equal(await killGroup(4242, 0, 0, { ops, leaderExited: () => true }), false);
  assert.deepEqual(ops.sent, ["SIGTERM", "SIGKILL"]);
});

test("the supervisor tells killGroup whether the host's exit was seen: after a crash yes, at quit of a live host no", async (t) => {
  const calls: Array<{ readonly pgid: number; readonly leaderExited: boolean | undefined }> = [];
  const recording = (pgid: number, graceMs: number, killWaitMs?: number, options?: KillGroupOptions) => {
    calls.push({ pgid, leaderExited: options?.leaderExited?.() });
    return killGroup(pgid, graceMs, killWaitMs, options);
  };
  const h = await harness(t, "crash-on-request", { killGroup: recording });
  h.supervisor.start();
  await h.reached("ready");
  const [crashed] = h.pids("host");
  h.exit(crashed);
  await until(() => h.pids("host").length === 2);
  await h.reached("ready");
  const [, live] = h.pids("host");
  await h.supervisor.stop();
  assert.deepEqual(calls, [
    { pgid: crashed, leaderExited: true },
    { pgid: live, leaderExited: false },
  ]);
});


async function harness(
  t: TestContext,
  mode: string,
  extra: Partial<ConstructorParameters<typeof HostSupervisor>[0]> = {},
  fakeEnv: Record<string, string> = {},
) {
  const dir = mkdtempSync(join(tmpdir(), "goat2-desktop-test-"));
  const pidsFile = join(dir, "pids");
  const states: HostState[] = [];
  // Port 0: each fake host binds a free port itself and announces it (no probe port another process could take first).
  const env = cleanHostTestEnv({ ...fakeEnv, GOAT2_HOST_PORT: "0", FAKE_HOST_PIDS: pidsFile, FAKE_HOST_EXIT_DIR: dir, FAKE_HOST_MODE: mode });
  const supervisor = new HostSupervisor({
    command: process.execPath,
    args: [FAKE_HOST],
    env,
    healthUrl: (announce) => `http://127.0.0.1:${announce.port}/health`,
    healthIntervalMs: 20,
    stopGraceMs: 300,
    restartDelayMs: () => 50,
    onState: (state) => states.push(state),
    ...extra,
  });
  supervisors.push(supervisor);
  // Per test, also when it fails: its hosts stop and its files go (no group is killed from a recorded pid).
  t.after(async () => {
    await supervisor.stop();
    rmSync(dir, { recursive: true, force: true });
  });
  const pids = (role: string) =>
    existsSync(pidsFile)
      ? readFileSync(pidsFile, "utf8").trim().split("\n").filter((line) => line.startsWith(role + " ")).map((line) => Number(line.split(" ")[1]))
      : [];
  const phases = () => states.map((state) => state.phase);
  const reached = (phase: HostPhase) => until(() => supervisor.state.phase === phase);
  /** Asks the fake host with this pid to exit (crash-on-request: code 1, exit-clean-on-request: code 0). */
  const exit = (pid: number | undefined) => {
    assert.ok(pid !== undefined, "no host to ask to exit");
    writeFileSync(join(dir, String(pid)), "");
  };
  return { supervisor, pids, phases, reached, states, env, exit };
}

test("only the spawned host gets the macOS allocator settings; the shared env other launchers read stays as it is", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-desktop-test-"));
  try {
    const envLog = join(dir, "env.json");
    const h = await harness(t, "", { prepareSpawnEnv: (env) => applyHostMallocEnv(env, "darwin") }, { FAKE_HOST_ENV_LOG: envLog });
    const before = { ...h.env };
    h.supervisor.start();
    await h.reached("ready");
    assert.deepEqual(JSON.parse(readFileSync(envLog, "utf8")), {
      MallocSpaceEfficient: "1",
      MallocNanoZone: "0",
      GOAT2_HOST_MALLOC_ENV: "MallocSpaceEfficient,MallocNanoZone",
    });
    assert.deepEqual(h.env, before);
    assert.equal(h.env.MallocNanoZone, undefined);
    await h.supervisor.stop();
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("start line: only a JSON object with wsUrl counts", () => {
  assert.equal(parseAnnounce("booting"), null);
  assert.equal(parseAnnounce('{"port":1}'), null);
  assert.deepEqual(parseAnnounce('{"wsUrl":"ws://127.0.0.1:1/ws","mcpUrl":"http://x","port":1,"generation":2}'), {
    wsUrl: "ws://127.0.0.1:1/ws",
    mcpUrl: "http://x",
    port: 1,
    generation: 2,
  });
});

test("ready after /health, start line recorded, stop kills the whole group including an agent that ignores SIGTERM", async (t) => {
  const h = await harness(t, "grandchild,ignore-term");
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.supervisor.state.announce !== null);
  const announced = h.supervisor.state.announce;
  assert.ok(announced !== null && typeof announced.port === "number" && announced.port > 0, "the start line carries the bound port");
  assert.equal(announced.wsUrl, `ws://127.0.0.1:${announced.port}/ws`);
  await until(() => h.pids("agent").length === 1);
  const [host] = h.pids("host");
  const [agent] = h.pids("agent");
  assert.ok(host !== undefined && agent !== undefined);
  assert.ok(alive(host) && alive(agent));
  await h.supervisor.stop();
  assert.equal(h.supervisor.state.phase, "stopped");
  assert.equal(groupAlive(host), false);
  assert.equal(alive(agent), false, "agent in the host's group survived quit");
  assert.deepEqual(h.phases().slice(-2), ["stopping", "stopped"]);
});

test("a crashed host's leftover agents are killed, then the host restarts", async (t) => {
  const h = await harness(t, "grandchild,crash-on-request");
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  const [firstHost] = h.pids("host");
  const [firstAgent] = h.pids("agent");
  h.exit(firstHost);
  await until(() => h.pids("host").length === 2);
  const [, secondHost] = h.pids("host");
  assert.ok(firstHost !== undefined && secondHost !== undefined && firstAgent !== undefined);
  assert.notEqual(firstHost, secondHost);
  assert.equal(alive(firstAgent), false, "orphaned agent from the crashed host still running");
  assert.ok(h.phases().includes("restarting"));
  const atExit = h.states.find((state) => state.lastExit === "code=1");
  assert.equal(atExit?.phase, "restarting", "host shown as up while its leftover group was being cleaned");
  assert.equal(h.supervisor.state.lastExit, "code=1");
  await h.supervisor.stop();
  for (const agent of h.pids("agent")) assert.equal(alive(agent), false);
});

test("a host that keeps dying pauses in crash-loop after v1's 5 restarts, and start() leaves the pause", async (t) => {
  const h = await harness(t, "exit-now");
  h.supervisor.start();
  await h.reached("crash-loop");
  assert.equal(h.pids("host").length, 6, "first start + 5 restarts");
  assert.equal(h.supervisor.state.lastExit, "code=3");
  await new Promise((resolve) => setTimeout(resolve, 200));
  assert.equal(h.pids("host").length, 6, "no spawn during the pause");
  h.supervisor.start();
  await until(() => h.pids("host").length >= 7);
  await h.supervisor.stop();
});

test("stop() during the restart wait does not start another host", async (t) => {
  // The wait is long enough that the test sees "restarting" before it ends, and short enough that a restart timer
  // stop() left running would start a host inside the settle below.
  const h = await harness(t, "exit-now", { restartDelayMs: () => 1_000 });
  h.supervisor.start();
  await h.reached("restarting");
  await h.supervisor.stop();
  // discipline-allow: test-fixed-sleep observation window: a restart timer stop() left running (1 s) would start a host in it
  await new Promise((resolve) => setTimeout(resolve, 1_500));
  assert.equal(h.pids("host").length, 1);
  assert.equal(h.supervisor.state.phase, "stopped");
});

test("start() while a crashed host's group is being cleaned does not start a second host", async (t) => {
  // The crashed group's cleanup waits until the test releases it, so the starts below land while it runs.
  const held = heldKills(t);
  const h = await harness(t, "grandchild,crash-on-request", { killGroup: held.kill });
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  h.exit(h.pids("host")[0]);
  await until(() => h.supervisor.state.lastExit === "code=1" && held.calls() >= 1);
  h.supervisor.start();
  h.supervisor.start();
  // discipline-allow: test-fixed-sleep observation window while held kills keep the cleanup running; no deadline races it
  await new Promise((resolve) => setTimeout(resolve, 100));
  assert.equal(h.pids("host").length, 1, "a host started while the crashed group was still being cleaned");
  held.release();
  await until(() => h.pids("host").length === 2);
  // Outlast the 50 ms restart delay: a manual start that raced recovery would add a host now.
  // discipline-allow: test-fixed-sleep observation window for an extra host; nothing the test waits for comes in it
  await new Promise((resolve) => setTimeout(resolve, 500));
  assert.equal(h.pids("host").length, 2, "manual start raced recovery into an extra host");
  await h.supervisor.stop();
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false);
});

test("a missing binary is a crash, not a thrown error", async () => {
  const supervisor = new HostSupervisor({
    command: "/nonexistent/goat2-host",
    env: {},
    healthUrl: () => "http://127.0.0.1:9/health",
    restartDelayMs: () => 10,
  });
  supervisor.start();
  await until(() => supervisor.state.phase === "crash-loop");
  assert.match(supervisor.state.lastExit ?? "", /ENOENT/);
  await supervisor.stop();
});

test("a host that exits 0 before it was ever ready (the empty stub) is not restarted", async (t) => {
  const h = await harness(t, "exit-clean");
  h.supervisor.start();
  await h.reached("exited");
  await new Promise((resolve) => setTimeout(resolve, 300));
  assert.equal(h.pids("host").length, 1);
  assert.equal(h.supervisor.state.lastExit, "code=0");
  assert.ok(!h.phases().includes("restarting"));
  h.supervisor.start();
  await until(() => h.pids("host").length === 2);
  await h.reached("exited");
  await h.supervisor.stop();
});

test("a host that was ready and then exits 0 is still restarted", async (t) => {
  const h = await harness(t, "exit-clean-on-request");
  h.supervisor.start();
  await h.reached("ready");
  h.exit(h.pids("host")[0]);
  await until(() => h.pids("host").length === 2);
  assert.equal(h.states.find((state) => state.lastExit === "code=0")?.phase, "restarting");
  await h.supervisor.stop();
});

const settle = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

test("ready needs both signals: /health 200 without a start line stays starting", async (t) => {
  const h = await harness(t, "no-announce");
  h.supervisor.start();
  await settle(600);
  assert.equal(h.supervisor.state.phase, "starting");
  await h.supervisor.stop();
});

test("ready needs both signals: a start line with /health 503 or 204 stays starting", async (t) => {
  for (const status of ["503", "204"]) {
    const h = await harness(t, "", {}, { FAKE_HOST_HEALTH_STATUS: status });
    h.supervisor.start();
    await until(() => h.supervisor.state.announce !== null);
    await settle(400);
    assert.equal(h.supervisor.state.phase, "starting", `/health ${status} counted as ready`);
    await h.supervisor.stop();
  }
});

test("ready comes with whichever signal arrives last, in either order", async (t) => {
  const healthFirst = await harness(t, "", {}, { FAKE_HOST_ANNOUNCE_DELAY_MS: "400" });
  healthFirst.supervisor.start();
  await healthFirst.reached("ready");
  assert.notEqual(healthFirst.states.find((state) => state.phase === "ready")?.announce ?? null, null);
  await healthFirst.supervisor.stop();

  // /health answers 503 until the test opens its gate, so the start line surely comes first.
  const gateDir = mkdtempSync(join(tmpdir(), "goat2-desktop-gate-"));
  t.after(() => rmSync(gateDir, { recursive: true, force: true }));
  const healthOpen = join(gateDir, "health-open");
  const announceFirst = await harness(t, "", {}, { FAKE_HOST_HEALTH_GATE: healthOpen });
  announceFirst.supervisor.start();
  await until(() => announceFirst.supervisor.state.announce !== null);
  await settle(100);
  assert.equal(announceFirst.supervisor.state.phase, "starting");
  writeFileSync(healthOpen, "");
  await announceFirst.reached("ready");
  await announceFirst.supervisor.stop();
});

test("a host that announced but never passed /health and exits 0 is not restarted", async (t) => {
  const h = await harness(t, "exit-clean-on-request", {}, { FAKE_HOST_HEALTH_STATUS: "503" });
  h.supervisor.start();
  await until(() => h.supervisor.state.announce !== null);
  h.exit(h.pids("host")[0]);
  await h.reached("exited");
  await settle(300);
  assert.equal(h.pids("host").length, 1);
  await h.supervisor.stop();
});

test("restart() replaces the host and its whole group, and is not a crash", async (t) => {
  const h = await harness(t, "grandchild,ignore-term");
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  const [oldHost] = h.pids("host");
  const [oldAgent] = h.pids("agent");
  assert.ok(oldHost !== undefined && oldAgent !== undefined);
  await h.supervisor.restart();
  await h.reached("ready");
  assert.equal(h.pids("host").length, 2);
  assert.equal(alive(oldHost), false);
  assert.equal(alive(oldAgent), false, "the old host's agent survived the restart");
  assert.equal(h.supervisor.state.restarts, 0);
  assert.equal(h.supervisor.state.lastExit, null, "the old host's exit was taken for a crash");
  await h.supervisor.stop();
});

test("start() during restart() waits for the old group and starts exactly one new host", async (t) => {
  // Ending the old group waits until the test releases it, so the start below lands while it runs.
  const held = heldKills(t);
  const h = await harness(t, "grandchild,ignore-term", { killGroup: held.kill });
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  const [oldHost] = h.pids("host");
  const [oldAgent] = h.pids("agent");
  assert.ok(oldHost !== undefined && oldAgent !== undefined);
  const restarting = h.supervisor.restart();
  await until(() => held.calls() >= 1);
  // Menu "Start Host" pressed while the old group is still being ended.
  h.supervisor.start();
  await settle(100);
  assert.equal(h.pids("host").length, 1, "start() spawned a host before the old group was gone");
  held.release();
  await restarting;
  await h.reached("ready");
  assert.equal(alive(oldHost), false);
  assert.equal(alive(oldAgent), false);
  await settle(300);
  assert.equal(h.pids("host").length, 2, "restart() did not start exactly one replacement host");
  await h.supervisor.stop();
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false);
});

test("restart() holds the replacement while the old group survives SIGKILL, then starts exactly one", async (t) => {
  // The first kill reports a survivor; the retries wait until the test releases them.
  const held = heldKills(t, { firstSurvives: true });
  const h = await harness(t, "grandchild,ignore-term", { killGroup: held.kill, stuckRetryMs: 50 });
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  const [oldHost] = h.pids("host");
  assert.ok(oldHost !== undefined);
  const restarting = h.supervisor.restart();
  await h.reached("stuck");
  assert.equal(h.supervisor.state.stuckGroup, oldHost);
  h.supervisor.start();
  await until(() => held.calls() >= 2);
  await settle(100);
  assert.equal(h.pids("host").length, 1, "a replacement started while the old group was still alive");
  assert.equal(alive(oldHost), true);
  held.release();
  await restarting;
  await h.reached("ready");
  assert.equal(alive(oldHost), false);
  assert.equal(h.supervisor.state.stuckGroup, null);
  await settle(200);
  assert.equal(h.pids("host").length, 2);
  await h.supervisor.stop();
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false);
});

test("crash recovery holds the restart while the crashed group survives SIGKILL", async (t) => {
  // The first kill reports a survivor; the retries wait until the test releases them.
  const held = heldKills(t, { firstSurvives: true });
  const h = await harness(t, "grandchild,crash-on-request", { killGroup: held.kill, stuckRetryMs: 50 });
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  h.exit(h.pids("host")[0]);
  await h.reached("stuck");
  const [agent] = h.pids("agent");
  assert.ok(agent !== undefined);
  assert.equal(alive(agent), true);
  h.supervisor.start();
  await until(() => held.calls() >= 2);
  await settle(150);
  assert.equal(h.pids("host").length, 1, "recovery or start() spawned beside a surviving group");
  held.release();
  await until(() => h.pids("host").length === 2);
  assert.equal(alive(agent), false);
  await h.reached("ready");
  await h.supervisor.stop();
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false);
});

test("stop() returns when the host itself survives SIGKILL and never reports its exit", async (t) => {
  // killWaitMs 500: stop() waits that long for the survivor's exit, far inside the bound below.
  const h = await harness(t, "grandchild,ignore-term", { killGroup: survivesFirstKill(), killWaitMs: 500 });
  h.supervisor.start();
  await h.reached("ready");
  const [host] = h.pids("host");
  assert.ok(host !== undefined);
  // The simulated survivor: this test's own host, never signalled (survivesFirstKill) and never reaped, so its pid is
  // still its own; end its group after the test, also when the test fails.
  t.after(() => {
    if (alive(host)) process.kill(-host, "SIGKILL");
  });
  const started = Date.now();
  await h.supervisor.stop();
  assert.ok(Date.now() - started < 4_000, "stop() waited for the exit of a host that survived SIGKILL");
  assert.equal(h.supervisor.state.phase, "stopped");
});

test("stop() while an old group is stuck returns without waiting out the retry interval", async (t) => {
  const h = await harness(t, "grandchild,ignore-term", { killGroup: survivesFirstKill(), stuckRetryMs: 60_000, killWaitMs: 500 });
  h.supervisor.start();
  await h.reached("ready");
  const [oldHost] = h.pids("host");
  assert.ok(oldHost !== undefined);
  // The simulated survivor (as above): end its group after the test, also when the test fails.
  t.after(() => {
    if (alive(oldHost)) process.kill(-oldHost, "SIGKILL");
  });
  void h.supervisor.restart();
  await h.reached("stuck");
  const started = Date.now();
  await h.supervisor.stop();
  assert.ok(Date.now() - started < 3_000, "stop() waited for the stuck-group retry");
  assert.equal(h.supervisor.state.phase, "stopped");
  assert.equal(h.pids("host").length, 1);
});

test("restart() during a stuck crash cleanup keeps showing the stuck state", async (t) => {
  // The first kill reports a survivor; the retries wait until the test releases them.
  const held = heldKills(t, { firstSurvives: true });
  const h = await harness(t, "grandchild,crash-on-request", { killGroup: held.kill, stuckRetryMs: 50 });
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  h.exit(h.pids("host")[0]);
  await h.reached("stuck");
  const stuckGroup = h.supervisor.state.stuckGroup;
  assert.notEqual(stuckGroup, null);
  const restarting = h.supervisor.restart();
  assert.equal(h.supervisor.state.phase, "stuck", "Restart Host hid the group that will not exit");
  assert.equal(h.supervisor.state.stuckGroup, stuckGroup);
  await until(() => held.calls() >= 2);
  await settle(150);
  assert.equal(h.supervisor.state.phase, "stuck");
  assert.equal(h.pids("host").length, 1);
  held.release();
  await restarting;
  await h.reached("ready");
  assert.equal(h.supervisor.state.stuckGroup, null);
  await settle(200);
  assert.equal(h.pids("host").length, 2, "restart after a stuck cleanup did not start exactly one host");
  await h.supervisor.stop();
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false);
});

test("stop() during restart() ends the old group and starts nothing", async (t) => {
  const h = await harness(t, "grandchild,ignore-term");
  h.supervisor.start();
  await h.reached("ready");
  await until(() => h.pids("agent").length === 1);
  const restarting = h.supervisor.restart();
  await h.supervisor.stop();
  // Quitting ends the work: when stop() returns, the old group must already be gone.
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false, "stop() returned before the old group was gone");
  await restarting;
  await settle(300);
  assert.equal(h.pids("host").length, 1);
  for (const pid of [...h.pids("host"), ...h.pids("agent")]) assert.equal(alive(pid), false);
  assert.equal(h.supervisor.state.phase, "stopped");
});

test("a /health redirect to a 200 page is not ready", async (t) => {
  const h = await harness(t, "health-redirect");
  h.supervisor.start();
  await until(() => h.supervisor.state.announce !== null);
  await settle(400);
  assert.equal(h.supervisor.state.phase, "starting");
  await h.supervisor.stop();
});

test("a /health 200 seen before the start line is not carried over", async (t) => {
  // 200 for the first 150 ms, 503 after; the start line comes at 400 ms.
  const h = await harness(t, "", {}, { FAKE_HOST_HEALTH_UNTIL_MS: "150", FAKE_HOST_ANNOUNCE_DELAY_MS: "400" });
  h.supervisor.start();
  await until(() => h.supervisor.state.announce !== null);
  await settle(400);
  assert.equal(h.supervisor.state.phase, "starting");
  await h.supervisor.stop();
});

test("self-hosted GOAT env vars are scrubbed so fake hosts never touch an inherited GOAT2_DATA_DIR", async () => {
  const canaryDir = mkdtempSync(join(tmpdir(), "goat2-selfhost-canary-"));
  const cleaned = cleanHostTestEnv(
    { GOAT2_HOST_PORT: "12345" },
    {
      PATH: "/usr/bin:/bin",
      GOAT2_DATA_DIR: canaryDir,
      GOAT2_HOST_PORT: "3874",
      GOAT2_HOST_OWNER: "app",
      GOAT2_APP_OWNER_ID: "live-app-owner",
      GOAT2_ENGINE_HELPER_ENTRY: "/Applications/GOAT 2 (Nightly).app/Contents/Resources/engine-helper/dist/main.js",
      GOAT2_FORGE_HELPER_ENTRY: "/Applications/GOAT 2 (Nightly).app/Contents/Resources/forge-helper/dist/main.js",
      GOAT_ACP_MCP_ENDPOINT: "http://127.0.0.1:9999/mcp",
      T3CODE_WORKTREE: "/tmp/t3",
      T3_ACP_MCP_ENDPOINT: "http://127.0.0.1:9998/mcp",
      ELECTRON_RUN_AS_NODE: "1",
    },
  );
  assert.equal(cleaned.PATH, "/usr/bin:/bin");
  assert.equal(cleaned.GOAT2_HOST_PORT, "12345");
  for (const key of [
    "GOAT2_DATA_DIR",
    "GOAT2_HOST_OWNER",
    "GOAT2_APP_OWNER_ID",
    "GOAT2_ENGINE_HELPER_ENTRY",
    "GOAT2_FORGE_HELPER_ENTRY",
    "GOAT_ACP_MCP_ENDPOINT",
    "T3CODE_WORKTREE",
    "T3_ACP_MCP_ENDPOINT",
    "ELECTRON_RUN_AS_NODE",
  ]) {
    assert.equal(cleaned[key], undefined, `${key} must be scrubbed`);
  }
});

test("O1-01: hung host spawn times out into start-timeout without crash-looping", async () => {
  const { hostEndpointOf } = await import("./app/hostEndpoint.ts");
  const phases: string[] = [];
  const supervisor = new HostSupervisor({
    command: process.execPath,
    args: ["-e", "process.stderr.write('waiting on firewall bind\\n'); setInterval(() => {}, 1000);"],
    env: cleanHostTestEnv({ PATH: process.env.PATH }),
    healthUrl: (a) => a.wsUrl.replace(/^ws:/, "http:").replace(/\/ws$/, "/health"),
    readyTimeoutMs: 250,
    stopGraceMs: 200,
    killWaitMs: 200,
    onState: (s) => phases.push(s.phase),
  });
  supervisors.push(supervisor);
  try {
    supervisor.start();
    await until(() => supervisor.state.phase === "start-timeout", 5_000);
    assert.equal(supervisor.state.phase, "start-timeout");
    assert.equal(supervisor.state.restarts, 0);
    assert.ok(supervisor.state.lastError?.includes("waiting on firewall bind") || supervisor.state.lastError?.includes("did not become ready"));
    const ep = hostEndpointOf(supervisor.state);
    assert.equal(ep.status, "down");
    assert.ok(typeof ep.reason === "string" && ep.reason.length > 0);
    assert.equal(phases.includes("crash-loop"), false);
  } finally {
    await supervisor.stop();
  }
});

test("O1-02: stderr diagnostics are redacted before entering HostState and HostEndpoint", async () => {
  const { hostEndpointOf } = await import("./app/hostEndpoint.ts");
  const supervisor = new HostSupervisor({
    command: process.execPath,
    args: ["-e", "process.stderr.write('port 4193 already used Bearer secret_abc123 sk-test1234567890 ?token=leak999\\n'); process.exit(0);"],
    env: cleanHostTestEnv({ PATH: process.env.PATH }),
    healthUrl: (a) => a.wsUrl.replace(/^ws:/, "http:").replace(/\/ws$/, "/health"),
    readyTimeoutMs: 5_000,
  });
  supervisors.push(supervisor);
  try {
    supervisor.start();
    await until(() => supervisor.state.phase === "exited" && supervisor.state.lastError !== null, 5_000);
    assert.equal(supervisor.state.phase, "exited");
    const err = supervisor.state.lastError ?? "";
    assert.ok(err.includes("port 4193 already used"));
    assert.equal(err.includes("secret_abc123"), false);
    assert.equal(err.includes("sk-test1234567890"), false);
    assert.equal(err.includes("leak999"), false);
    const ep = hostEndpointOf(supervisor.state);
    assert.equal(ep.status, "down");
    assert.equal(ep.reason, err);
  } finally {
    await supervisor.stop();
  }
});

/** Engines the fake hosts started in their own groups; killed at the end whatever a test did. */
const enginePids: number[] = [];
after(() => {
  for (const pid of enginePids) {
    try {
      process.kill(-pid, "SIGKILL");
    } catch {}
  }
});

async function engineHarness(t: TestContext, mode: string, fakeEnv: Record<string, string> = {}) {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-desktop-engine-"));
  const h = await harness(t, mode, { dataDir }, { GOAT2_DATA_DIR: dataDir, FAKE_HOST_ENGINE: "1", ...fakeEnv });
  const engines = () => {
    const pids = h.pids("engine");
    for (const pid of pids) if (!enginePids.includes(pid)) enginePids.push(pid);
    return pids;
  };
  return { ...h, dataDir, engines };
}

test("quit after a host shutdown that ran out of grace also ends the engine groups host.json recorded", { skip: process.platform === "win32" }, async (t) => {
  const h = await engineHarness(t, "ignore-term", { FAKE_HOST_STOP_HANGS: "1" });
  try {
    h.supervisor.start();
    await h.reached("ready");
    await until(() => h.engines().length === 1 && existsSync(join(h.dataDir, "host.json")));
    const [host] = h.pids("host");
    const [engine] = h.engines();
    assert.ok(host !== undefined && engine !== undefined);
    assert.ok(groupAlive(engine), "engine group not running before quit");
    await h.supervisor.stop();
    assert.equal(groupAlive(host), false);
    await until(() => !groupAlive(engine), 3_000).catch(() => undefined);
    assert.equal(groupAlive(engine), false, "engine group the host recorded survived quit");
  } finally {
    rmSync(h.dataDir, { recursive: true, force: true });
  }
});

test("a crashed host's recorded engine groups are ended before the next host starts", { skip: process.platform === "win32" }, async (t) => {
  const h = await engineHarness(t, "crash-on-request");
  try {
    h.supervisor.start();
    await h.reached("ready");
    await until(() => h.engines().length === 1);
    const [firstEngine] = h.engines();
    assert.ok(firstEngine !== undefined);
    h.exit(h.pids("host")[0]);
    await until(() => h.pids("host").length === 2);
    assert.equal(groupAlive(firstEngine), false, "crashed host's engine group still running after recovery");
    await h.reached("ready");
    await h.supervisor.stop();
  } finally {
    rmSync(h.dataDir, { recursive: true, force: true });
  }
});

test("a recorded engine group whose leader identity changed (reused pgid) is never signalled", { skip: process.platform === "win32" }, async () => {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-desktop-engine-"));
  try {
    const sent: number[] = [];
    const ops = { platform: "linux" as const, alive: () => true, identity: async (pid: number) => (pid === 6161 ? "same" : "now"), kill: (pgid: number) => void sent.push(pgid) };
    writeFileSync(
      join(dataDir, "host.json"),
      JSON.stringify({ pid: 4242, pgid: 4242, port: 1, generation: 1, instance: "ours", engineGroups: [{ pgid: 5151, identity: "then" }, { pgid: 6161, identity: "same" }] }),
    );
    assert.deepEqual(await endRecordedEngineGroups(dataDir, 4242, "ours", () => undefined, ops), [6161]);
    assert.deepEqual(sent, [6161]);
    sent.length = 0;
    assert.deepEqual(await endRecordedEngineGroups(dataDir, 7777, "ours", () => undefined, ops), [], "another pid's record was used");
    // A later host that got the ended host's pid (another app or the service) publishes another instance.
    assert.deepEqual(await endRecordedEngineGroups(dataDir, 4242, "earlier", () => undefined, ops), [], "a newer host with a reused pid lost its engines");
    assert.deepEqual(await endRecordedEngineGroups(dataDir, 4242, undefined, () => undefined, ops), [], "a host never seen publishing was trusted");
    assert.deepEqual(sent, []);
  } finally {
    rmSync(dataDir, { recursive: true, force: true });
  }
});

// The probes never settle: without the deadline this test would never end (its timeout fails it).
test("engine cleanup is bounded by one deadline even when identity probes never answer", { skip: process.platform === "win32", timeout: 5_000 }, async () => {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-desktop-engine-"));
  try {
    const sent: number[] = [];
    const engineGroups = Array.from({ length: 5 }, (_, i) => ({ pgid: 9000 + i, identity: "same" }));
    writeFileSync(join(dataDir, "host.json"), JSON.stringify({ pid: 4242, pgid: 4242, port: 1, generation: 1, instance: "ours", engineGroups }));
    const ended = await endRecordedEngineGroups(dataDir, 4242, "ours", () => undefined, {
      platform: "linux",
      alive: () => true,
      identity: () => new Promise<string | null>(() => undefined),
      kill: (pgid) => void sent.push(pgid),
    }, 200);
    assert.deepEqual(ended, []);
    assert.deepEqual(sent, [], "a group was signalled without a checked identity");
  } finally {
    rmSync(dataDir, { recursive: true, force: true });
  }
});

test("a verified engine group is signalled as soon as its own probe answers, not after slower ones", { skip: process.platform === "win32", timeout: 5_000 }, async () => {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-desktop-engine-"));
  try {
    const sent: number[] = [];
    let sentWhenSlowAnswered: number[] | null = null;
    let fastSignalled: () => void = () => undefined;
    const fastWasSignalled = new Promise<void>((resolve) => {
      fastSignalled = resolve;
    });
    writeFileSync(
      join(dataDir, "host.json"),
      JSON.stringify({ pid: 4242, pgid: 4242, port: 1, generation: 1, instance: "ours", engineGroups: [{ pgid: 6161, identity: "same" }, { pgid: 5151, identity: "slow" }] }),
    );
    const ended = await endRecordedEngineGroups(dataDir, 4242, "ours", () => undefined, {
      platform: "linux",
      alive: () => true,
      identity: async (pid) => {
        if (pid === 6161) return "same";
        // The slow probe answers only once the fast group was signalled: code that holds every signal until all
        // probes answered never gets there, the deadline wins and nothing is signalled.
        await fastWasSignalled;
        sentWhenSlowAnswered = [...sent];
        return "slow";
      },
      kill: (pgid) => {
        sent.push(pgid);
        if (pgid === 6161) fastSignalled();
      },
    }, 1_000);
    assert.deepEqual(sentWhenSlowAnswered, [6161], "a verified group waited for slower probes (its pgid could be reused meanwhile)");
    assert.deepEqual([...ended].sort(), [5151, 6161]);
  } finally {
    rmSync(dataDir, { recursive: true, force: true });
  }
});

test("setSpawnReady never blocks attaching to a live host, and gates only spawning", async (t) => {
  const dataDir = mkdtempSync(join(tmpdir(), "goat2-desktop-spawn-gate-"));
  const freshDir = mkdtempSync(join(tmpdir(), "goat2-desktop-spawn-gate-fresh-"));
  const owner = await harness(t, "normal", { dataDir }, { GOAT2_DATA_DIR: dataDir });
  const attacher = await harness(t, "normal", { dataDir }, { GOAT2_DATA_DIR: dataDir });
  const spawner = await harness(t, "normal", { dataDir: freshDir }, { GOAT2_DATA_DIR: freshDir });
  try {
    // Start a live host in dataDir first.
    owner.supervisor.start();
    await owner.reached("ready");

    // Attacher has a never-resolving spawn gate: attaching to the live host must succeed immediately.
    attacher.supervisor.setSpawnReady(new Promise<void>(() => undefined));
    attacher.supervisor.start();
    await attacher.reached("ready");
    assert.equal(attacher.supervisor.state.mode, "attached");
    assert.equal(attacher.pids("host").length, 0, "attacher must not spawn a second host");

    // Spawner has no running host in freshDir: must wait for the spawn gate before spawning.
    let releaseSpawn!: () => void;
    let markSubscribed!: () => void;
    const subscribed = new Promise<void>((resolve) => { markSubscribed = resolve; });
    const innerGate = new Promise<void>((resolve) => { releaseSpawn = resolve; });
    const trackedGate = {
      then<T1 = void, T2 = never>(
        onFulfilled?: ((value: void) => T1 | PromiseLike<T1>) | null,
        onRejected?: ((reason: unknown) => T2 | PromiseLike<T2>) | null,
      ) {
        markSubscribed();
        return innerGate.then(onFulfilled, onRejected);
      },
    } as Promise<void>;
    spawner.supervisor.setSpawnReady(trackedGate);
    spawner.supervisor.start();
    await subscribed;
    assert.equal(spawner.supervisor.state.phase, "starting");
    assert.equal(spawner.pids("host").length, 0, "spawner must wait on spawnReady before spawning");
    releaseSpawn();
    await spawner.reached("ready");
    assert.equal(spawner.supervisor.state.mode, "owned");
    assert.equal(spawner.pids("host").length, 1);

    // A rejected spawnReady gate logs and continues spawning instead of stranding "starting".
    const rejectedDir = mkdtempSync(join(tmpdir(), "goat2-desktop-spawn-gate-rej-"));
    const rej = await harness(t, "normal", { dataDir: rejectedDir }, { GOAT2_DATA_DIR: rejectedDir });
    try {
      rej.supervisor.setSpawnReady(Promise.reject(new Error("gate boom")));
      rej.supervisor.start();
      await rej.reached("ready");
      assert.equal(rej.supervisor.state.mode, "owned");
    } finally {
      await rej.supervisor.stop();
      rmSync(rejectedDir, { recursive: true, force: true });
    }
  } finally {
    await spawner.supervisor.stop();
    await attacher.supervisor.stop();
    await owner.supervisor.stop();
    rmSync(dataDir, { recursive: true, force: true });
    rmSync(freshDir, { recursive: true, force: true });
  }
});
