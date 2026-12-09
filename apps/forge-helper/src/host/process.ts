import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { existsSync } from "node:fs";
import type { Readable, Writable } from "node:stream";
import * as Effect from "effect/Effect";
import * as Semaphore from "effect/Semaphore";
import {
  VcsProcessExitError, VcsProcessSpawnError, VcsProcessTimeoutError,
  VcsProcessOutputLimitError, VcsProcessOutputReadError, VcsProcessStdinWriteError,
  VcsProcessMissingExitCodeError,
} from "../../../../packages/v1/contracts/src/vcs.ts";
import type { SourceControlProcessInput, SourceControlProcessOutput } from "../../../../packages/v1/source-control-core/src/server/SourceControlHost.ts";
import type { ChildProcessSpawner } from "effect/process";

// Adapted from v1 apps/server/src/vcs/VcsProcess.ts:91-190, 209-430 at 25cd07b7.
const selectors = new Set(["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_QUARANTINE_PATH", "GIT_ALTERNATE_OBJECT_DIRECTORIES"]);
// GOAT 1 apps/server/src/vcs/statusRefreshEnvironment.ts:1: git never opens a credential
// prompt, a Git Credential Manager window or an askpass dialog; it fails instead.
const nonInteractive: Readonly<Record<string, string>> = { GIT_TERMINAL_PROMPT: "0", GCM_INTERACTIVE: "never", GIT_ASKPASS: "", SSH_ASKPASS: "", SSH_ASKPASS_REQUIRE: "never" };
export function processEnvironment(input: SourceControlProcessInput, inherited: NodeJS.ProcessEnv = process.env): NodeJS.ProcessEnv {
  const env = { ...inherited };
  if (input.command === "git") {
    for (const key of Object.keys(env)) {
      const name = process.platform === "win32" ? key.toUpperCase() : key;
      if (selectors.has(name) || Object.hasOwn(nonInteractive, name)) delete env[key];
    }
    env.LANGUAGE = "C";
    env.GIT_OPTIONAL_LOCKS = "0";
    Object.assign(env, nonInteractive);
  }
  Object.assign(env, input.env);
  // The packaged helper runs on the app's Electron binary as Node. That switch belongs to the
  // wrapper alone (wrapperRuntime): a git, gh or glab child that inherited it would start other
  // Electron apps it runs (an editor, a credential helper) as Node (#4288).
  for (const key of Object.keys(env)) if ((process.platform === "win32" ? key.toUpperCase() : key) === "ELECTRON_RUN_AS_NODE") delete env[key];
  // Windows keys are case-insensitive: a caller's spelling replaces every variant it did not set
  // itself, so the child never sees an inherited or default value next to the override (e.g.
  // GIT_ASKPASS and git_askpass). Spellings the caller passes together (NO_PROXY, no_proxy) stay.
  if (process.platform === "win32") {
    const overrides = input.env ?? {};
    for (const key of Object.keys(overrides)) {
      for (const other of Object.keys(env)) if (!Object.hasOwn(overrides, other) && other.toUpperCase() === key.toUpperCase()) delete env[other];
    }
  }
  const countKeys = Object.keys(env).filter((k) => process.platform === "win32" ? k.toUpperCase() === "GIT_CONFIG_COUNT" : k === "GIT_CONFIG_COUNT");
  const existing = env[countKeys.at(-1) ?? "GIT_CONFIG_COUNT"];
  if (existing !== undefined && existing !== "" && !/^[\s]*(?:\+?\d+|-0+)$/.test(existing)) return env;
  let count = existing ? Number.parseInt(existing, 10) : 0;
  if (!Number.isSafeInteger(count) || count < 0 || count > Number.MAX_SAFE_INTEGER - 3) return env;
  for (const [key, value] of [["safe.bareRepository", "explicit"], ["maintenance.auto", "false"], ["gc.auto", "0"]]) {
    env[`GIT_CONFIG_KEY_${count}`] = key;
    env[`GIT_CONFIG_VALUE_${count}`] = value;
    count++;
  }
  for (const key of new Set([...countKeys, "GIT_CONFIG_COUNT"])) env[key] = String(count);
  return env;
}

type FailureKind = "authentication" | "rate-limited" | "not-found" | "command-failed";
function classify(stderr: string, custom?: SourceControlProcessInput["classifyFailure"]): FailureKind {
  let result: FailureKind | null = null;
  try { result = custom?.(stderr) ?? null; } catch { /* Caller failure cannot expose output. */ }
  const s = stderr.toLowerCase();
  if (result === "authentication" || /authentication failed|not logged in|no oauth token|unauthorized/.test(s)) return "authentication";
  if (result === "rate-limited" || /api rate limit|rate limit exceeded|secondary rate limit|too many requests|http 429/.test(s)) return "rate-limited";
  return result ?? "command-failed";
}

const safeContext = (input: SourceControlProcessInput) => ({ operation: "source-control", command: input.command === "git" ? "git" : "process", cwd: "", argumentCount: input.args.length });
const safeCause = new Error("Process boundary failed");

// Nothing sensitive is in this program's argv or environment. It reads the complete
// launch description on fd 5 only after the in-group watcher acknowledges readiness.
// EOF or a partial description cannot start a CLI. Once complete, execve replaces
// the wrapper with the CLI, preserving its process-group identity.
const WRAPPER = `
const fs = require('node:fs');
const path = require('node:path');
let spec;
try { spec = JSON.parse(fs.readFileSync(5, 'utf8')); fs.closeSync(5); } catch { process.exit(125); }
const candidates = spec.command.includes('/') ? [spec.command] :
  (spec.env.PATH ?? '/usr/bin:/bin').split(':').map(dir => path.join(dir || '.', spec.command));
const executable = candidates.find(candidate => {
  try { fs.accessSync(candidate, fs.constants.X_OK); return !fs.statSync(candidate).isDirectory(); }
  catch { return false; }
});
if (!executable) { try { fs.writeSync(6, 'spawn'); } catch {} process.exit(125); }
// execvp (used by spawn) runs executable text without a shebang through sh.
// Preserve that behavior without interpolating command or arguments into a script.
let plainText = false;
try {
  const fd = fs.openSync(executable, 'r');
  try {
    const buffer = Buffer.alloc(512), length = fs.readSync(fd, buffer, 0, buffer.length, 0);
    plainText = !(length >= 2 && buffer[0] === 35 && buffer[1] === 33) && !buffer.subarray(0, length).includes(0);
  } finally { fs.closeSync(fd); }
} catch { /* Execute-only files are still passed directly to execve. */ }
try {
  fs.closeSync(6);
  if (plainText) process.execve('/bin/sh', ['/bin/sh', executable, ...spec.args], spec.env);
  process.execve(executable, [spec.command, ...spec.args], spec.env);
} catch { process.exit(125); }
`;

// Only the watcher inherits the read end of the lifeline. The helper alone holds
// its write end. No untrusted value is interpolated into either fixed program.
const WATCHER_WRAPPER = `
ulimit -c 0 || exit 125
(
  exec 0<&- 1>&- 2>&- 5<&- 6>&-
  printf 'ready\\n' >&4 || kill -KILL 0
  exec 4>&-
  IFS= read -r _ <&3
  kill -KILL 0
) &
exec 3<&- 4>&-
exec "$@"
`;

export type WrapperRuntime = { readonly command: string; readonly env: Readonly<Record<string, string>> };

/**
 * The program that runs WRAPPER as Node. In the packaged app the helper itself runs on the app's
 * Electron binary (the host sets ELECTRON_RUN_AS_NODE=1 and main.ts removes it). Started again
 * without the switch, that binary is the GUI app: it registers a Dock icon, quits or waits as a
 * second instance, and the command never runs (#4288). So the wrapper gets the switch back, and on
 * macOS it runs from the LSUIElement "<App> Helper" binary when the bundle has one, as Electron's
 * own child_process.fork does (process.helperExecPath), so a Node child never becomes a Dock app.
 * The command the wrapper execs gets processEnvironment(input), which never carries the switch.
 */
export function wrapperRuntime(execPath: string, electron: string | undefined, platform: NodeJS.Platform = process.platform, exists: (file: string) => boolean = existsSync): WrapperRuntime {
  if (!electron) return { command: execPath, env: {} };
  const bundle = platform === "darwin" ? /^(.+\.app)\/Contents\/MacOS\/([^/]+)$/.exec(execPath) : null;
  const helper = bundle ? `${bundle[1]}/Contents/Frameworks/${bundle[2]} Helper.app/Contents/MacOS/${bundle[2]} Helper` : undefined;
  return { command: helper && exists(helper) ? helper : execPath, env: { ELECTRON_RUN_AS_NODE: "1" } };
}

// Zombies are dead but can remain in a group until their new parent reaps them.
// Check the actual live members rather than treating kill(-pgid, 0) as proof of life.
async function waitGroupGone(pgid: number): Promise<void> {
  const deadline = performance.now() + 5_000;
  for (;;) {
    const snapshot = spawnSync("/bin/ps", ["-e", "-o", "pgid=,stat="], { encoding: "utf8", timeout: 1_000, maxBuffer: 8_000_000 });
    if (snapshot.error || snapshot.status !== 0) throw new Error("Cannot inspect process groups");
    const live = snapshot.stdout.trim().split("\n").filter(Boolean).some((line) => {
      const match = /^\s*(\d+)\s+(\S+)\s*$/.exec(line);
      const group = match?.[1], stat = match?.[2];
      if (group === undefined || stat === undefined) throw new Error("Invalid process snapshot");
      return Number(group) === pgid && !stat.startsWith("Z");
    });
    if (!live) return;
    if (performance.now() >= deadline) throw new Error("Process group did not stop");
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
}

type KeyedGate = {
  semaphore: ReturnType<typeof Semaphore.makeUnsafe>;
  active: number;
};

/** The unix wrapper's extra pipes: fd 3 lifeline, fd 4 control ("ready"), fd 5 launch request, fd 6 launch failure. */
type WrapperPipes = { lifeline: Writable; control: Readable; launch: Writable; failure: Readable };
type ChildPipes = { stdin: Writable; stdout: Readable; stderr: Readable; wrapper: WrapperPipes | undefined };

/** Every pipe the child was spawned with, or undefined when the runtime handed one back missing. */
function childPipes(child: ChildProcess, wrapped: boolean): ChildPipes | undefined {
  const { stdin, stdout, stderr } = child;
  if (!stdin || !stdout || !stderr) return undefined;
  if (!wrapped) return { stdin, stdout, stderr, wrapper: undefined };
  const extra = child.stdio as Array<Readable | Writable | null | undefined>;
  const [lifeline, control, launch, failure] = [extra[3], extra[4], extra[5], extra[6]];
  if (!lifeline || !control || !launch || !failure) return undefined;
  return { stdin, stdout, stderr, wrapper: { lifeline: lifeline as Writable, control: control as Readable, launch: launch as Writable, failure: failure as Readable } };
}

const keyedStores = new WeakMap<object, Map<string, KeyedGate>>();

/** Number of currently tracked keyed concurrency semaphores (0 when idle). */
export function keyedSemaphoreCount(port: object): number {
  return keyedStores.get(port)?.size ?? 0;
}

/** A single instance is shared by the registry. Cancellation holds permits until the child closes. */
export function makeProcess(hooks?: { beforeHandoff?: (pid: number) => Promise<void>; runtime?: { execPath: string; electron: string | undefined } }) {
  const total = Semaphore.makeUnsafe(8);
  const nonGit = Semaphore.makeUnsafe(4);
  const keyed = new Map<string, KeyedGate>();
  let wrapper: WrapperRuntime | undefined;
  const runtime = () => wrapper ??= wrapperRuntime(hooks?.runtime?.execPath ?? process.execPath, hooks?.runtime ? hooks.runtime.electron : process.versions.electron);
  const run = (input: SourceControlProcessInput) => {
    const execute = Effect.callback<SourceControlProcessOutput, VcsProcessSpawnError | VcsProcessExitError | VcsProcessTimeoutError | VcsProcessOutputLimitError | VcsProcessOutputReadError | VcsProcessStdinWriteError | VcsProcessMissingExitCodeError>((resume) => {
      const context = safeContext(input);
      const timeoutMs = input.timeoutMs ?? 30_000;
      const max = input.maxOutputBytes ?? 1_000_000;
      let child: ChildProcess;
      let pipes: ChildPipes | undefined;
      let done = false;
      let windowsKill: Promise<void> | undefined;
      let unixKillStarted = false;
      let drainTimer: ReturnType<typeof setTimeout> | undefined;
      let reason: "timeout" | "stdout" | "stderr" | "stdin" | "read" | "spawn" | undefined;
      let readStream: "stdout" | "stderr" = "stdout";
      let observed = 0;
      let closed!: () => void;
      const closedPromise = new Promise<void>((resolve) => { closed = resolve; });
      const out = { stdout: [] as Buffer[], stderr: [] as Buffer[] };
      const sizes = { stdout: 0, stderr: 0 };
      const truncated = { stdout: false, stderr: false };
      const kill = () => {
        if (!child || child.pid === undefined) return;
        if (process.platform === "win32") {
          windowsKill ??= new Promise<void>((resolve) => {
            const finish = () => { try { child.kill("SIGKILL"); } catch { /* already exited */ } resolve(); };
            try {
              const killer = spawn("taskkill", ["/pid", String(child.pid), "/t", "/f"], { stdio: "ignore", windowsHide: true, shell: false });
              const deadline = setTimeout(() => { try { killer.kill("SIGKILL"); } catch { /* already exited */ } finish(); }, 1_000);
              killer.once("error", () => { clearTimeout(deadline); finish(); });
              killer.once("close", () => { clearTimeout(deadline); finish(); });
            } catch { finish(); }
          });
          return;
        }
        if (unixKillStarted) return;
        unixKillStarted = true;
        pipes?.wrapper?.lifeline.destroy();
        pipes?.wrapper?.launch.destroy();
        // A process that escaped into a new group can still hold inherited pipes.
        // Stop waiting for those pipes after the bounded drain; it is outside our group.
        drainTimer = setTimeout(() => { child.stdout?.destroy(); child.stderr?.destroy(); }, 5_000);
      };
      if (!Number.isSafeInteger(max) || max < 0 || !Number.isFinite(timeoutMs) || timeoutMs < 0) {
        resume(Effect.fail(new VcsProcessSpawnError({ ...context, cause: safeCause })));
        return;
      }
      try {
        child = process.platform === "win32"
          ? spawn(input.command, [...input.args], { cwd: input.spawnCwd ?? input.cwd, env: processEnvironment(input), shell: false, windowsHide: true, stdio: ["pipe", "pipe", "pipe"] })
          : spawn("/bin/sh", ["-c", WATCHER_WRAPPER, "forge-wrapper", runtime().command, "--no-warnings", "-e", WRAPPER], { cwd: input.spawnCwd ?? input.cwd, env: { ...runtime().env }, shell: false, detached: true, stdio: ["pipe", "pipe", "pipe", "pipe", "pipe", "pipe", "pipe"] });
      } catch {
        resume(Effect.fail(new VcsProcessSpawnError({ ...context, cause: safeCause })));
        return;
      }
      pipes = childPipes(child, process.platform !== "win32");
      const timer = setTimeout(() => { reason ??= "timeout"; kill(); }, timeoutMs);
      const collect = (stream: "stdout" | "stderr", chunk: Buffer) => {
        if (stream === "stdout" && input.onStdoutChunk) {
          try { input.onStdoutChunk(chunk); } catch { reason ??= "read"; readStream = stream; kill(); return; }
        }
        const previous = sizes[stream];
        sizes[stream] += chunk.length;
        const remaining = Math.max(0, max - previous);
        if (remaining > 0) out[stream].push(chunk.subarray(0, remaining));
        if (sizes[stream] > max) {
          truncated[stream] = true;
          if ((input.outputMode ?? "truncate") === "error" && !reason) { reason = stream; observed = sizes[stream]; kill(); }
        }
      };
      child.on("error", () => { reason ??= "spawn"; });
      if (pipes === undefined) {
        // Node opens every "pipe" entry it was asked for; a missing one means the child cannot be driven. Nothing was
        // launched yet (the unix wrapper waits for its launch request): end the whole tree and let the close handler
        // below confirm it is gone before the run fails and its permits are released.
        reason = "spawn";
        for (const stream of child.stdio) stream?.destroy();
        if (process.platform !== "win32" && child.pid !== undefined) { try { process.kill(-child.pid, "SIGKILL"); } catch { /* already gone */ } }
        kill();
      } else {
        const { stdin, stdout, stderr, wrapper } = pipes;
        stdout.on("data", (chunk: Buffer) => collect("stdout", chunk));
        stderr.on("data", (chunk: Buffer) => collect("stderr", chunk));
        stdout.on("error", () => { reason ??= "read"; readStream = "stdout"; kill(); });
        stderr.on("error", () => { reason ??= "read"; readStream = "stderr"; kill(); });
        stdin.on("error", () => { if (input.stdin !== undefined) { reason ??= "stdin"; kill(); } });
        if (wrapper !== undefined) {
          const { lifeline, control: controlPipe, launch: launchPipe, failure } = wrapper;
          lifeline.on("error", () => { reason ??= "spawn"; kill(); });
          launchPipe.on("error", () => { reason ??= "spawn"; kill(); });
          failure.on("data", () => { reason ??= "spawn"; });
          let control = "";
          let ready = false;
          controlPipe.on("data", (chunk: Buffer) => {
            control += chunk.toString();
            if (control === "ready\n" && !ready) {
              ready = true;
              void Promise.resolve().then(() => {
                const pid = child.pid;
                if (pid === undefined) throw new Error("the wrapper reported ready without a pid");
                return hooks?.beforeHandoff?.(pid);
              }).then(() => {
                if (!unixKillStarted) launchPipe.end(JSON.stringify({ command: input.command, args: input.args, env: processEnvironment(input) }));
              }).catch(() => { reason ??= "spawn"; kill(); });
            } else if (!"ready\n".startsWith(control)) { reason ??= "spawn"; kill(); }
          });
          controlPipe.on("end", () => { if (!ready) { reason ??= "spawn"; kill(); } });
          controlPipe.on("error", () => { reason ??= "spawn"; kill(); });
          // The leader may exit while a reparented descendant still owns stdout/stderr.
          child.on("exit", kill);
        }
        stdin.end(input.stdin);
      }
      child.on("close", (code) => { void (async () => {
        if (windowsKill) await windowsKill;
        if (process.platform !== "win32" && child.pid !== undefined) {
          try {
            await waitGroupGone(child.pid);
          } catch { process.kill(process.pid, "SIGKILL"); return; }
        }
        clearTimeout(timer); if (drainTimer) clearTimeout(drainTimer); done = true; closed();
        if (reason === "spawn") return resume(Effect.fail(new VcsProcessSpawnError({ ...context, cause: safeCause })));
        if (reason === "timeout") return resume(Effect.fail(new VcsProcessTimeoutError({ ...context, timeoutMs })));
        if (reason === "stdout" || reason === "stderr") return resume(Effect.fail(new VcsProcessOutputLimitError({ ...context, stream: reason, maxBytes: max, observedBytes: observed })));
        if (reason === "stdin") return resume(Effect.fail(new VcsProcessStdinWriteError({ ...context, stdinBytes: Buffer.byteLength(input.stdin ?? ""), cause: safeCause })));
        if (reason === "read") return resume(Effect.fail(new VcsProcessOutputReadError({ ...context, stream: readStream, cause: safeCause })));
        if (code === null) return resume(Effect.fail(new VcsProcessMissingExitCodeError(context)));
        const decode = (stream: "stdout" | "stderr") => {
          const bytes = Buffer.concat(out[stream]);
          let invalid = false;
          try { new TextDecoder("utf-8", { fatal: true }).decode(bytes); } catch { invalid = true; }
          return { text: bytes.toString("utf8") + (truncated[stream] && input.appendTruncationMarker ? "\n\n[truncated]" : ""), invalid };
        };
        const stdout = decode("stdout"), stderr = decode("stderr");
        if (code !== 0 && !input.allowNonZeroExit) {
          const failureKind = classify(stderr.text, input.classifyFailure);
          const retryable = input.command === "git" && failureKind === "command-failed" && /unable to create [^\n]*\.lock['"]?: file exists|(?:unable to stat|lstat\(|error: open\()[^\n]+: no such file or directory/i.test(stderr.text);
          // notFoundDetail is a static diagnostic supplied by the caller, never command output.
          const sensitive = [...input.args, ...Object.values(input.env ?? {}), input.stdin, input.command, input.cwd].filter((v): v is string => typeof v === "string" && v.length > 3);
          const notFoundDetail = input.notFoundDetail;
          const detail = failureKind === "not-found" && notFoundDetail && !sensitive.some((v) => notFoundDetail.includes(v)) ? notFoundDetail : undefined;
          return resume(Effect.fail(VcsProcessExitError.fromProcessExit(context, { exitCode: code, stderr: stderr.text, stderrTruncated: truncated.stderr }, failureKind, { retryable, ...(detail ? { notFoundDetail: detail } : {}) })));
        }
        resume(Effect.succeed({ exitCode: code as ChildProcessSpawner.ExitCode, stdout: stdout.text, stderr: stderr.text, stdoutTruncated: truncated.stdout, stderrTruncated: truncated.stderr, stdoutInvalidUtf8: stdout.invalid, stderrInvalidUtf8: stderr.invalid }));
      })(); });
      return Effect.promise(async () => { if (!done) { kill(); await closedPromise; } });
    });
    let bounded = total.withPermits(1)(execute);
    if (input.command !== "git") bounded = nonGit.withPermits(1)(bounded);
    if (input.concurrency) {
      const { key, limit } = input.concurrency;
      if (!Number.isSafeInteger(limit) || limit < 1) return Effect.fail(new VcsProcessSpawnError({ ...safeContext(input), cause: safeCause }));
      const inner = bounded;
      bounded = Effect.acquireUseRelease(
        Effect.sync(() => {
          let entry = keyed.get(key);
          if (!entry) {
            entry = { semaphore: Semaphore.makeUnsafe(limit), active: 0 };
            keyed.set(key, entry);
          }
          entry.active += 1;
          return entry;
        }),
        (entry) => entry.semaphore.withPermits(1)(inner),
        (entry) => Effect.sync(() => {
          entry.active -= 1;
          if (entry.active <= 0 && keyed.get(key) === entry) keyed.delete(key);
        }),
      );
    }
    return bounded;
  };
  const port = { run };
  keyedStores.set(port, keyed);
  return port;
}

/** All production host operations, including the GitLab probe, share these limits. */
export const sharedProcess = makeProcess();
