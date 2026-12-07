import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdir, rm, writeFile, chmod, readFile } from "node:fs/promises";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import * as path from "node:path";
import * as Effect from "effect/Effect";
import { keyedSemaphoreCount, makeProcess, processEnvironment } from "../../src/host/process.ts";

const port = makeProcess();
const node = (script: string, extra = {}) => ({ operation: "test", command: process.execPath, args: ["-e", script], cwd: process.cwd(), ...extra });
const run = (input: ReturnType<typeof node>) => Effect.runPromise(port.run(input));
const failure = (input: ReturnType<typeof node>) => Effect.runPromise(Effect.result(port.run(input))).then((r) => { assert.equal(r._tag, "Failure"); return r.failure; });
// Keep the readiness watchdog real even when the process timeout uses a mock clock.
const realSetTimeout = setTimeout;
const realClearTimeout = clearTimeout;
const sleep = (ms: number) => new Promise<void>((resolve) => realSetTimeout(resolve, ms));
const ps = promisify(execFile);

async function within<T>(promise: Promise<T>, description: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([promise, new Promise<never>((_, reject) => {
      timer = realSetTimeout(() => reject(new Error(`Timed out waiting for ${description}`)), 10_000);
    })]);
  } finally { if (timer) realClearTimeout(timer); }
}

function pidReady() {
  let resolve!: (pid: number) => void;
  let reject!: (reason: Error) => void;
  const promise = new Promise<number>((yes, no) => { resolve = yes; reject = no; });
  let output = "";
  return { promise, onStdoutChunk: (chunk: Uint8Array) => {
    output += Buffer.from(chunk).toString();
    if (!output.includes("\n")) return;
    const line = output.slice(0, output.indexOf("\n"));
    const pid = Number(line);
    if (!/^\d+$/.test(line) || !Number.isSafeInteger(pid) || pid <= 0) reject(new Error(`Invalid child ready line: ${line}`));
    else resolve(pid);
  } };
}

async function waitUntil(check: () => boolean | Promise<boolean>, description: string) {
  const deadline = performance.now() + 10_000;
  while (!(await check())) {
    if (performance.now() >= deadline) throw new Error(`Timed out waiting for ${description}`);
    await sleep(25);
  }
}

async function exitedOrZombie(pid: number): Promise<boolean> {
  try { process.kill(pid, 0); } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ESRCH") return true;
    throw error;
  }
  if (process.platform === "linux") {
    try {
      const stat = await readFile(`/proc/${pid}/stat`, "utf8");
      return stat.slice(stat.lastIndexOf(")") + 2).startsWith("Z ");
    } catch (error) {
      if (["ENOENT", "ESRCH"].includes((error as NodeJS.ErrnoException).code ?? "")) return true;
      throw error;
    }
  }
  // macOS has no /proc; distinguish an exited zombie from a running process via ps.
  try { return (await ps("ps", ["-o", "stat=", "-p", String(pid)])).stdout.trim().startsWith("Z"); }
  catch (error) {
    const result = error as { code?: string | number; stdout?: string };
    if (result.code === 1 && !result.stdout?.trim()) return true;
    throw error;
  }
}

test("stdin, argument arrays, bounded output, invalid UTF-8 and nonzero results", async () => {
  const result = await run(node('process.stdin.pipe(process.stdout);process.stderr.write(Buffer.from([255]));', { stdin: "literal $(nothing)", maxOutputBytes: 8, appendTruncationMarker: true }));
  assert.equal(result.stdout, "literal \n\n[truncated]");
  assert.equal(result.stdoutTruncated, true);
  assert.equal(result.stderrInvalidUtf8, true);
  const exit = await run(node('process.stdout.write("ok");process.exit(7)', { allowNonZeroExit: true }));
  assert.equal(exit.exitCode, 7); assert.equal(exit.stdout, "ok");
  const limit = await failure(node('process.stdout.write("x".repeat(5000))', { maxOutputBytes: 10, outputMode: "error" }));
  assert.equal(limit._tag, "VcsProcessOutputLimitError");
});

test("glab-style stdin remains separate from credential handoff", async () => {
  const script = 'if(process.env.TEST_SECRET!=="synthetic-token")process.exit(2);process.stdin.pipe(process.stdout)';
  const result = await run(node(script, { args: ["-e", script, "api", "--input", "-"], env: { TEST_SECRET: "synthetic-token" }, stdin: '{"query":"example"}' }));
  assert.equal(result.stdout, '{"query":"example"}');
});

test("executable text without a shebang keeps spawn's shell behavior", { skip: process.platform === "win32" }, async () => {
  const root = path.join(process.env.HOME!, ".cache/goat2/scratch/forge/no-shebang-test", String(process.pid));
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  try {
    const script = path.join(root, "plain-script");
    await writeFile(script, 'printf "%s|%s" "$1" "$TEST_SECRET"\n');
    await chmod(script, 0o700);
    const result = await Effect.runPromise(port.run({ operation: "test", command: script, args: ["literal $(nothing)"], cwd: root, env: { TEST_SECRET: "synthetic-secret" } }));
    assert.equal(result.stdout, "literal $(nothing)|synthetic-secret");
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("failure classification discards canaries in arguments, environment, stderr and causes", async () => {
  const canary = "synthetic-secret-canary";
  const err = await failure(node('process.stderr.write(process.env.TEST_SECRET + " unauthorized");process.exit(2)', { args: ["-e", 'process.stderr.write(process.env.TEST_SECRET + " unauthorized");process.exit(2)', canary], env: { TEST_SECRET: canary } }));
  assert.equal(err._tag, "VcsProcessExitError"); assert.equal(err.failureKind, "authentication");
  assert.ok(!JSON.stringify(err).includes(canary)); assert.ok(!String(err).includes(canary));
  const missing = await failure(node('process.stderr.write("missing");process.exit(2)', { classifyFailure: () => "not-found", notFoundDetail: "Pull request was not found." }));
  assert.equal(missing._tag, "VcsProcessExitError");
  assert.equal(missing.detail, "Pull request was not found.");
});

test("timeout and Effect cancellation kill and reap child", async (t) => {
  const script = 'process.stdout.write(String(process.pid)+"\\n");setInterval(()=>{},1000)';
  const timedReady = pidReady();
  const timedController = new AbortController();
  // The host registers its timer at spawn. Do not advance its clock until the child is ready.
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const pendingTimeout = Effect.runPromise(Effect.result(port.run(node(script, { timeoutMs: 250, onStdoutChunk: timedReady.onStdoutChunk }))), { signal: timedController.signal });
  void pendingTimeout.catch(() => {});
  let settled = false;
  void pendingTimeout.then(() => { settled = true; }, () => { settled = true; });
  try {
    const timedPid = await within(timedReady.promise, "timed child readiness");
    t.mock.timers.tick(249);
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(settled, false);
    t.mock.timers.tick(1);
    const timed = await within(pendingTimeout, "timed child exit");
    assert.equal(timed._tag, "Failure"); assert.equal(timed.failure._tag, "VcsProcessTimeoutError");
    assert.throws(() => process.kill(timedPid, 0), { code: "ESRCH" });
  } finally {
    timedController.abort();
    await pendingTimeout.catch(() => {});
    t.mock.timers.reset();
  }
  const ready = pidReady();
  const controller = new AbortController();
  const promise = Effect.runPromise(port.run(node(script, { onStdoutChunk: ready.onStdoutChunk })), { signal: controller.signal });
  void promise.catch(() => {});
  try {
    const pid = await within(ready.promise, "cancelled child readiness");
    controller.abort();
    await within(assert.rejects(promise), "cancelled child exit");
    assert.throws(() => process.kill(pid, 0), { code: "ESRCH" });
  } finally { controller.abort(); await promise.catch(() => {}); }
});

test("interruption kills the child and its descendants", { skip: process.platform === "win32" }, async () => {
  const ready = pidReady();
  const controller = new AbortController();
  let descendant: number | undefined;
  const script = 'const {spawn}=require("node:child_process");const c=spawn(process.execPath,["-e",\'process.stdout.write(String(process.pid)+"\\\\n");setInterval(()=>{},1000)\'],{stdio:["ignore","pipe","ignore"]});c.stdout.pipe(process.stdout,{end:false});setInterval(()=>{},1000)';
  const promise = Effect.runPromise(port.run(node(script, { onStdoutChunk: ready.onStdoutChunk })), { signal: controller.signal });
  void promise.catch(() => {});
  try {
    // The descendant itself writes this line, so its PID is not merely spawn's early promise.
    const descendantPid = await within(ready.promise, "descendant readiness");
    descendant = descendantPid;
    process.kill(descendantPid, 0);
    controller.abort();
    await within(assert.rejects(promise), "child tree exit");
    await waitUntil(() => exitedOrZombie(descendantPid), `descendant ${descendantPid} to stop`);
  } finally {
    controller.abort(); await promise.catch(() => {});
    if (descendant !== undefined && !(await exitedOrZombie(descendant))) {
      try { process.kill(descendant, "SIGKILL"); } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error;
      }
      await waitUntil(() => exitedOrZombie(descendant!), `descendant ${descendant} cleanup`);
    }
  }
});

test("cancellation settles after a reparented descendant holding stdout dies", { skip: process.platform === "win32" }, async () => {
  const ready = pidReady();
  const descendant = 'const p=process.ppid;process.send("ready");const t=setInterval(()=>{if(process.ppid!==p){clearInterval(t);process.stdout.write(String(process.pid)+"\\n");setInterval(()=>{},1000)}},10)';
  const middle = `require('node:child_process').spawn(process.execPath,['-e',${JSON.stringify(descendant)}],{stdio:['ignore','inherit','inherit','ipc']}).on('message',()=>process.exit())`;
  const script = `require('node:child_process').spawn(process.execPath,['-e',${JSON.stringify(middle)}],{stdio:'inherit'});setInterval(()=>{},1000)`;
  const controller = new AbortController();
  const task = Effect.runPromise(port.run(node(script, { timeoutMs: 60_000, onStdoutChunk: ready.onStdoutChunk })), { signal: controller.signal });
  void task.catch(() => {});
  let pid: number | undefined;
  try {
    pid = await within(ready.promise, "reparented pipe holder readiness");
    controller.abort();
    await within(assert.rejects(task), "cancellation with reparented pipe holder");
    assert.equal(await exitedOrZombie(pid), true, "descendant stopped before cancellation settled");
  } finally {
    controller.abort();
    if (pid !== undefined && !(await exitedOrZombie(pid))) process.kill(pid, "SIGKILL");
    await task.catch(() => {});
  }
});

test("successful exit kills a reparented descendant before returning", { skip: process.platform === "win32" }, async () => {
  const root = path.join(process.env.HOME!, ".cache/goat2/scratch/forge/reparent-success", String(process.pid));
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  const file = path.join(root, "ready");
  const descendant = 'const fs=require("node:fs");const p=process.ppid;process.send("ready");const t=setInterval(()=>{if(process.ppid!==p){clearInterval(t);fs.writeFileSync(process.argv[1],String(process.pid));setInterval(()=>{},1000)}},10)';
  const middle = `require('node:child_process').spawn(process.execPath,['-e',${JSON.stringify(descendant)},process.argv[1]],{stdio:['ignore','ignore','ignore','ipc']}).on('message',()=>process.exit())`;
  const script = `const fs=require('node:fs');require('node:child_process').spawn(process.execPath,['-e',${JSON.stringify(middle)},process.argv[1]],{stdio:'ignore'}).unref();const t=setInterval(()=>{if(fs.existsSync(process.argv[1]))clearInterval(t)},10)`;
  const task = run(node(script, { args: ["-e", script, file], timeoutMs: 60_000 }));
  void task.catch(() => {});
  let pid: number | undefined;
  try {
    await waitUntil(async () => { try { pid = Number(await readFile(file, "utf8")); return pid > 0; } catch { return false; } }, "reparented detached-output descendant readiness");
    await within(task, "successful process completion");
    assert.equal(await exitedOrZombie(pid!), true, "descendant stopped before success");
  } finally {
    if (pid !== undefined && !(await exitedOrZombie(pid))) process.kill(pid, "SIGKILL");
    await task.catch(() => {});
    await rm(root, { recursive: true, force: true });
  }
});

test("each request has its own group and cancellation leaves the other running", { skip: process.platform === "win32" }, async () => {
  const script = 'const {spawn}=require("node:child_process");const c=spawn(process.execPath,["-e",\'process.stdout.write(JSON.stringify({parent:process.ppid,child:process.pid})+"\\\\n");setInterval(()=>{},1000)\'],{stdio:["ignore","pipe","ignore"]});c.stdout.pipe(process.stdout,{end:false});setInterval(()=>{},1000)';
  function start() {
    let resolve!: (value: { parent: number; child: number }) => void;
    const ready = new Promise<{ parent: number; child: number }>((r) => { resolve = r; });
    let output = "";
    const controller = new AbortController();
    const task = Effect.runPromise(port.run(node(script, { onStdoutChunk: (chunk: Uint8Array) => {
      output += Buffer.from(chunk).toString();
      if (output.includes("\n")) resolve(JSON.parse(output.slice(0, output.indexOf("\n"))));
    } })), { signal: controller.signal });
    void task.catch(() => {});
    return { ready, controller, task };
  }
  const first = start(), second = start();
  const pids: number[] = [];
  try {
    const [a, b] = await within(Promise.all([first.ready, second.ready]), "both request trees ready");
    pids.push(a.parent, a.child, b.parent, b.child);
    const pgid = async (pid: number) => (await ps("ps", ["-o", "pgid=", "-p", String(pid)])).stdout.trim();
    const helperGroup = await pgid(process.pid);
    const firstGroup = await pgid(a.parent), secondGroup = await pgid(b.parent);
    assert.notEqual(firstGroup, helperGroup);
    assert.notEqual(secondGroup, helperGroup);
    assert.notEqual(firstGroup, secondGroup);
    assert.equal(await pgid(a.child), firstGroup);
    assert.equal(await pgid(b.child), secondGroup);
    first.controller.abort();
    await within(assert.rejects(first.task), "first request cancellation");
    await waitUntil(async () => (await exitedOrZombie(a.parent)) && (await exitedOrZombie(a.child)), "first request tree to stop");
    assert.equal(await exitedOrZombie(b.parent), false);
    assert.equal(await exitedOrZombie(b.child), false);
  } finally {
    first.controller.abort(); second.controller.abort();
    await Promise.allSettled([first.task, second.task]);
    for (const pid of pids) if (!(await exitedOrZombie(pid))) {
      try { process.kill(pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
    }
    for (const pid of pids) await waitUntil(() => exitedOrZombie(pid), `fixture process ${pid} cleanup`);
  }
});

// Each fake reports readiness and stays alive until the test opens a file gate. This
// makes the observed peak independent of how long a newly spawned Node takes to run.
const gatedScript = 'const fs=require("node:fs");process.stdout.write("start\\n");const t=setInterval(()=>{if(fs.existsSync(process.env.FORGE_TEST_RELEASE)){clearInterval(t);}},25)';
async function concurrencyBatch(root: string, name: string, jobs: boolean[], limit: number, concurrency?: { key: string; limit: number }) {
  const release = path.join(root, name);
  let active = 0, peak = 0, started = 0;
  const controller = new AbortController();
  const tasks = jobs.map((isGit) => {
    let announced = false;
    return Effect.runPromise(port.run({
      operation: "test", command: isGit ? "git" : process.execPath,
      args: isGit ? [] : ["-e", gatedScript],
      cwd: root, env: { PATH: `${root}${path.delimiter}${process.env.PATH ?? ""}`, FORGE_TEST_RELEASE: release },
      ...(concurrency ? { concurrency } : {}),
      onStdoutChunk: () => { if (!announced) { announced = true; started++; active++; peak = Math.max(peak, active); } },
    }), { signal: controller.signal }).finally(() => { if (announced) active--; });
  });
  const all = Promise.all(tasks);
  void all.catch(() => {});
  try {
    await waitUntil(() => started >= limit, `${limit} ${name} children to start`);
    assert.equal(active, limit);
    // The first wave remains alive while queued requests have a chance to acquire permits.
    await sleep(100);
    assert.equal(started, limit);
    await writeFile(release, "release");
    await within(all, `${name} children to exit`);
    assert.equal(started, jobs.length);
    assert.equal(peak, limit);
  } finally {
    controller.abort();
    await Promise.allSettled(tasks);
  }
}

test("four non-git permits and keyed limits are held until exit", async () => {
  const root = path.join(process.env.HOME!, ".cache/goat2/scratch/forge/host-process-concurrency-test", String(process.pid));
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  try {
    await concurrencyBatch(root, "non-git", Array(7).fill(false), 4);
    await concurrencyBatch(root, "keyed", Array(5).fill(false), 2, { key: "limited", limit: 2 });
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("Git and non-Git processes share eight total slots", async () => {
  const root = path.join(process.env.HOME!, ".cache/goat2/scratch/forge/host-process-test", String(process.pid));
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  try {
    const fakeGit = path.join(root, "git");
    await writeFile(fakeGit, `#!${process.execPath}\n${gatedScript}\n`);
    await chmod(fakeGit, 0o755);
    await concurrencyBatch(root, "all", [...Array(4).fill(true), ...Array(4).fill(false), ...Array(4).fill(true)], 8);
  } finally { await rm(root, { recursive: true, force: true }); }
});

test("Git environment clears inherited selectors and supplies hardened config without mutation", () => {
  const inherited = { GIT_DIR: "/wrong", GIT_WORK_TREE: "/wrong", GIT_CONFIG_COUNT: "1", GIT_CONFIG_KEY_0: "user.name", GIT_CONFIG_VALUE_0: "Example" };
  const env = processEnvironment({ command: "git", operation: "test", cwd: "/", args: [] }, inherited);
  assert.equal(env.GIT_DIR, undefined); assert.equal(env.GIT_WORK_TREE, undefined);
  assert.equal(env.LANGUAGE, "C"); assert.equal(env.GIT_CONFIG_COUNT, "4");
  assert.equal(env.GIT_CONFIG_KEY_1, "safe.bareRepository"); assert.equal(env.GIT_CONFIG_VALUE_1, "explicit");
  assert.equal(env.GIT_CONFIG_KEY_2, "maintenance.auto"); assert.equal(env.GIT_CONFIG_KEY_3, "gc.auto");
  assert.equal(inherited.GIT_DIR, "/wrong"); assert.equal(inherited.GIT_CONFIG_COUNT, "1");
});

test("Git environment never prompts for credentials (GOAT 1 statusRefreshEnvironment parity)", () => {
  const inherited = { GIT_TERMINAL_PROMPT: "1", GCM_INTERACTIVE: "always", GIT_ASKPASS: "/usr/bin/askpass", SSH_ASKPASS: "/usr/bin/ssh-askpass", SSH_ASKPASS_REQUIRE: "force", PATH: "/usr/bin" };
  const env = processEnvironment({ command: "git", operation: "test", cwd: "/", args: ["fetch"] }, inherited);
  assert.equal(env.GIT_TERMINAL_PROMPT, "0");
  assert.equal(env.GCM_INTERACTIVE, "never");
  assert.equal(env.GIT_ASKPASS, "");
  assert.equal(env.SSH_ASKPASS, "");
  assert.equal(env.SSH_ASKPASS_REQUIRE, "never");
  assert.equal(env.PATH, "/usr/bin");
  assert.equal(inherited.GIT_TERMINAL_PROMPT, "1");
  // Other CLIs keep their inherited environment.
  const other = processEnvironment({ command: "gh", operation: "test", cwd: "/", args: [] }, inherited);
  assert.equal(other.GIT_TERMINAL_PROMPT, "1"); assert.equal(other.GIT_ASKPASS, "/usr/bin/askpass");
});

test("on Windows a caller's env override replaces every case variant of that key", () => {
  const platform = Object.getOwnPropertyDescriptor(process, "platform")!;
  Object.defineProperty(process, "platform", { ...platform, value: "win32" });
  try {
    const env = processEnvironment({ command: "git", operation: "test", cwd: "/", args: [], env: { git_askpass: "C:\\helper.exe" } }, { Git_Terminal_Prompt: "1", Path: "C:\\bin" });
    const keys = (name: string) => Object.keys(env).filter((k) => k.toUpperCase() === name);
    assert.deepEqual(keys("GIT_ASKPASS"), ["git_askpass"]);
    assert.equal(env.git_askpass, "C:\\helper.exe");
    assert.deepEqual(keys("GIT_TERMINAL_PROMPT"), ["GIT_TERMINAL_PROMPT"]);
    assert.equal(env.GIT_TERMINAL_PROMPT, "0");
    assert.equal(env.Path, "C:\\bin");
    // Spellings the caller set itself all stay (gitlabRedirectProbe passes NO_PROXY and no_proxy).
    const both = processEnvironment({ command: "git", operation: "test", cwd: "/", args: [], env: { NO_PROXY: "a", no_proxy: "a" } }, { No_Proxy: "old" });
    assert.deepEqual(Object.keys(both).filter((k) => k.toUpperCase() === "NO_PROXY").sort(), ["NO_PROXY", "no_proxy"]);
  } finally { Object.defineProperty(process, "platform", platform); }
});

test("idle keyed semaphores are evicted once active callers finish", async () => {
  const localPort = makeProcess();
  const root = path.join(process.env.HOME!, ".cache/goat2/scratch/forge/host-process-keyed-evict-test", String(process.pid));
  await rm(root, { recursive: true, force: true }); await mkdir(root, { recursive: true });
  try {
    // Constructing an unexecuted Effect must not allocate a map entry.
    void localPort.run(node('process.stdout.write("unused")', { concurrency: { key: "never-run", limit: 1 } }));
    assert.equal(keyedSemaphoreCount(localPort), 0);

    // First run registers key with limit 1 and finishes; entry must be evicted afterward.
    await Effect.runPromise(localPort.run(node('process.stdout.write("first")', { concurrency: { key: "ephemeral-repo", limit: 1 } })));
    assert.equal(keyedSemaphoreCount(localPort), 0);

    // Failures also evict idle entries.
    const failed = await Effect.runPromise(Effect.result(localPort.run(node("process.exit(3)", { concurrency: { key: "failing-repo", limit: 1 } }))));
    assert.equal(failed._tag, "Failure");
    assert.equal(keyedSemaphoreCount(localPort), 0);

    // Interrupted callers also evict idle entries once settled.
    const ready = pidReady();
    const controller = new AbortController();
    const pending = Effect.runPromise(
      localPort.run(node('process.stdout.write(String(process.pid)+"\\n");setInterval(()=>{},1000)', { concurrency: { key: "aborted-repo", limit: 1 }, onStdoutChunk: ready.onStdoutChunk })),
      { signal: controller.signal },
    );
    void pending.catch(() => {});
    try {
      await within(ready.promise, "aborted keyed child readiness");
      assert.equal(keyedSemaphoreCount(localPort), 1);
      controller.abort();
      await within(assert.rejects(pending), "aborted keyed child exit");
    } finally { controller.abort(); await pending.catch(() => {}); }
    assert.equal(keyedSemaphoreCount(localPort), 0);

    // Sequential ephemeral keys never accumulate.
    for (let i = 0; i < 8; i++) {
      await Effect.runPromise(localPort.run(node('process.stdout.write("ok")', { concurrency: { key: `ephemeral-${i}`, limit: 1 } })));
    }
    assert.equal(keyedSemaphoreCount(localPort), 0);

    // Because the idle entry was evicted on the shared test port too, a subsequent batch with limit 2 runs 2 concurrently instead of sticking to the stale limit-1 semaphore.
    await run(node('process.stdout.write("first")', { concurrency: { key: "ephemeral-repo", limit: 1 } }));
    assert.equal(keyedSemaphoreCount(port), 0);
    await concurrencyBatch(root, "evicted-key", Array(4).fill(false), 2, { key: "ephemeral-repo", limit: 2 });
    assert.equal(keyedSemaphoreCount(port), 0);
  } finally { await rm(root, { recursive: true, force: true }); }
});
