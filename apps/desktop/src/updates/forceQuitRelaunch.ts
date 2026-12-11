import { spawn as nodeSpawn } from "node:child_process";
import { constants as fsConstants } from "node:fs";
import { access } from "node:fs/promises";
import { isAbsolute } from "node:path";
import { resolveMacAppBundlePath } from "./detectUpdateEnvironment.ts";
import { helperEnvironment } from "./swapHelperScript.ts";

export interface ForceQuitAndRelaunchDeps {
  readonly platform?: NodeJS.Platform;
  readonly isPackaged: boolean;
  readonly execPath: string;
  readonly processId?: number;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly stopOwnedHost?: () => Promise<void>;
  readonly hostStopTimeoutMs?: number;
  readonly shellPath?: string;
  readonly relaunchLogPath?: string;
  readonly isTargetLaunchable?: (target: string, kind: "open" | "exec") => Promise<boolean>;
  readonly relaunchApp: () => void;
  readonly exitApp: (code: number) => void;
  readonly spawnDetached?: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => Promise<void> | void;
  readonly log?: (line: string) => void;
}

const DEFAULT_HOST_STOP_TIMEOUT_MS = 2_000;
const DEFAULT_SPAWN_WAIT_TIMEOUT_MS = 2_000;

/**
 * Constant POSIX sh relauncher: waits briefly for the old process PID to exit (so SingletonLock
 * is released) and then reopens the macOS `.app` bundle via LaunchServices (`open -n`, falling
 * back to `open`) or re-executes a Linux `$APPIMAGE` directly (avoiding the unmounting FUSE
 * `$APPDIR`), recording any launch failure to `$LOG` when provided.
 */
const POSIX_RELAUNCH_SCRIPT = [
  'PID=$1; KIND=$2; TARGET=$3; LOG=$4',
  'log_err() { if [ -n "$LOG" ]; then mkdir -p "$(dirname "$LOG")" 2>/dev/null || true; printf "%s %s\\n" "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo now)" "$1" >> "$LOG" 2>/dev/null; fi; }',
  "i=0",
  'while kill -0 "$PID" 2>/dev/null && [ "$i" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done',
  'if [ "$KIND" = open ]; then',
  '  open -n "$TARGET" >/dev/null 2>&1 && exit 0',
  '  rc=$?',
  '  log_err "relaunch open -n failed (code $rc), retrying open"',
  '  open "$TARGET" >/dev/null 2>&1 && exit 0',
  '  rc=$?',
  '  log_err "relaunch open failed (code $rc)"',
  '  exit "$rc"',
  "else",
  '  if [ ! -x "$TARGET" ]; then',
  '    log_err "relaunch exec failed: target not executable"',
  "    exit 126",
  "  fi",
  '  nohup "$TARGET" >/dev/null 2>&1 </dev/null &',
  '  child_pid=$!',
  "  sleep 0.1",
  '  if ! kill -0 "$child_pid" 2>/dev/null; then',
  '    wait "$child_pid" 2>/dev/null',
  '    rc=$?',
  '    [ "$rc" -ne 0 ] && log_err "relaunch exec failed (code $rc)"',
  '    exit "$rc"',
  "  fi",
  "fi",
].join("\n");

function defaultIsTargetLaunchable(target: string, kind: "open" | "exec"): Promise<boolean> {
  return access(target, kind === "exec" ? fsConstants.X_OK : fsConstants.F_OK).then(
    () => true,
    () => false,
  );
}

function defaultSpawnDetached(file: string, args: readonly string[], env: NodeJS.ProcessEnv): Promise<void> {
  return new Promise((resolvePromise, reject) => {
    const child = nodeSpawn(file, [...args], { detached: true, stdio: "ignore", env, windowsHide: true });
    let settled = false;
    const finish = (err?: Error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.removeListener("spawn", onSpawn);
      child.removeListener("error", onError);
      if (err) {
        reject(err);
      } else {
        child.unref();
        resolvePromise();
      }
    };
    const onSpawn = () => finish();
    const onError = (err: Error) => finish(err);
    const timer = setTimeout(
      () => finish(new Error(`detached relaunch helper spawn timed out (${file})`)),
      DEFAULT_SPAWN_WAIT_TIMEOUT_MS,
    );
    timer.unref?.();
    child.once("spawn", onSpawn);
    child.once("error", onError);
  });
}

/**
 * Escape-hatch & unlinked-bundle quit/relaunch across macOS, Windows, and Linux:
 * 1. Best-effort bounded stop of owned host (never hangs the escape hatch past 2 s).
 * 2. macOS packaged `.app`: verifies target exists, awaits detached wait-for-exit + `open -n <bundle>`
 *    helper spawn (falling back to `app.relaunch()` on target/spawn error).
 * 3. Linux AppImage: verifies `$APPIMAGE` is executable, awaits detached wait-for-exit + scrubbed env
 *    helper spawn (avoiding unmounting FUSE `$APPDIR`).
 * 4. Windows and unpackaged builds: `app.relaunch()`.
 * 5. Immediate `app.exit(0)`.
 */
export async function performForceQuitAndRelaunch(deps: ForceQuitAndRelaunchDeps): Promise<void> {
  const platform = deps.platform ?? process.platform;
  const env = deps.env ?? process.env;
  const pid = deps.processId ?? process.pid;
  const shellPath = deps.shellPath ?? "/bin/sh";
  const relaunchLogPath = deps.relaunchLogPath ?? "";
  const isTargetLaunchable = deps.isTargetLaunchable ?? defaultIsTargetLaunchable;
  const stopTimeoutMs = Math.max(50, deps.hostStopTimeoutMs ?? DEFAULT_HOST_STOP_TIMEOUT_MS);

  if (deps.stopOwnedHost) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      await Promise.race([
        deps.stopOwnedHost().catch(() => undefined),
        new Promise<void>((resolve) => {
          timer = setTimeout(resolve, stopTimeoutMs);
          timer.unref?.();
        }),
      ]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
    }
  }

  const spawnDetached = deps.spawnDetached ?? defaultSpawnDetached;
  let launchedViaHelper = false;

  if (platform === "darwin" && deps.isPackaged) {
    const bundlePath = resolveMacAppBundlePath(deps.execPath);
    if (bundlePath !== null && (await isTargetLaunchable(bundlePath, "open"))) {
      try {
        await spawnDetached(
          shellPath,
          ["-c", POSIX_RELAUNCH_SCRIPT, "goat2-relaunch", String(pid), "open", bundlePath, relaunchLogPath],
          helperEnvironment(env),
        );
        launchedViaHelper = true;
      } catch (error) {
        deps.log?.(`updates: detached macOS relaunch failed, falling back to app.relaunch: ${String(error)}`);
      }
    }
  } else if (platform === "linux" && typeof env["APPIMAGE"] === "string" && isAbsolute(env["APPIMAGE"])) {
    const appImagePath = env["APPIMAGE"];
    if (await isTargetLaunchable(appImagePath, "exec")) {
      try {
        await spawnDetached(
          shellPath,
          ["-c", POSIX_RELAUNCH_SCRIPT, "goat2-relaunch", String(pid), "exec", appImagePath, relaunchLogPath],
          helperEnvironment(env),
        );
        launchedViaHelper = true;
      } catch (error) {
        deps.log?.(`updates: detached AppImage relaunch failed, falling back to app.relaunch: ${String(error)}`);
      }
    }
  }

  if (!launchedViaHelper) {
    deps.relaunchApp();
  }
  deps.exitApp(0);
}
