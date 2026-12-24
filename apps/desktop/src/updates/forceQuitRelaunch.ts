import { spawn as nodeSpawn } from "node:child_process";
import { constants as fsConstants } from "node:fs";
import { access } from "node:fs/promises";
import { basename, isAbsolute, join } from "node:path";
import { createQuitTrace } from "../app/quitTrace.ts";
import { resolveMacAppBundlePath } from "./detectUpdateEnvironment.ts";
import { helperEnvironment, RELAUNCH_IDENTITY_SH, relaunchCaArgs, relaunchIdentityArgs } from "./swapHelperScript.ts";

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
  readonly allowFailureUi?: boolean;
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
 * back to `open`, then direct bundle executable launch) or re-executes a Linux `$APPIMAGE`
 * directly (retrying with `APPIMAGE_EXTRACT_AND_RUN=1` if FUSE fails, then `$FALLBACK`),
 * recording any failure to `$LOG` when provided. $7/$8 carry an absolute GOAT2_DATA_DIR and a custom
 * GOAT2_HOST_PORT back to the reopened app (#5946; the scrubbed helper env has neither), $9 the saved CA file.
 */
const POSIX_RELAUNCH_SCRIPT = [
  'PID=$1; KIND=$2; TARGET=$3; LOG=$4; FALLBACK=$5; ALLOW_UI=$6; RELAUNCH_DATA_DIR=${7:-}; RELAUNCH_HOST_PORT=${8:-}; RELAUNCH_CA_CERTS=${9:-}',
  RELAUNCH_IDENTITY_SH,
  'log_err() { if [ -n "$LOG" ]; then mkdir -p "$(dirname "$LOG")" 2>/dev/null || true; printf "%s %s\\n" "$(date -u +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || echo now)" "$1" >> "$LOG" 2>/dev/null; fi; }',
  'notify_failure() {',
  '  [ "$ALLOW_UI" = "1" ] || return 0',
  '  if [ "$KIND" = open ]; then',
  '    [ -e "$TARGET" ] && open -R "$TARGET" >/dev/null 2>&1 || true',
  '    if command -v osascript >/dev/null 2>&1; then',
  '      osascript -e \'display alert "GOAT 2 could not reopen" message "Please reopen GOAT 2 from Applications." as warning giving up after 30\' >/dev/null 2>&1 || true',
  "    fi",
  "  else",
  '    { command -v notify-send >/dev/null 2>&1 && notify-send -u critical "GOAT 2 could not reopen" "Please reopen GOAT 2 manually. Details were saved to the update log." >/dev/null 2>&1; } ||',
  '    { command -v zenity >/dev/null 2>&1 && zenity --error --timeout=30 --title="GOAT 2 could not reopen" --text="Please reopen GOAT 2 manually." >/dev/null 2>&1; } ||',
  '    { command -v kdialog >/dev/null 2>&1 && kdialog --error "GOAT 2 could not reopen. Please reopen GOAT 2 manually." >/dev/null 2>&1; } || true',
  "  fi",
  "}",
  'try_exec() {',
  '  bin=$1; extract=$2',
  '  [ -n "$bin" ] && [ -x "$bin" ] || return 126',
  '  if [ "$extract" = "1" ]; then env APPIMAGE_EXTRACT_AND_RUN=1 nohup "$bin" >/dev/null 2>&1 </dev/null &',
  '  else nohup "$bin" >/dev/null 2>&1 </dev/null & fi',
  '  child_pid=$!',
  "  k=0",
  '  while [ "$k" -lt 6 ]; do',
  "    sleep 0.1",
  '    if command -v ps >/dev/null 2>&1; then',
  '      st=$(ps -o state= -p "$child_pid" 2>/dev/null | tr -d " \\t")',
  '      case "$st" in ""|Z*) wait "$child_pid" 2>/dev/null; return $? ;; esac',
  '    elif ! kill -0 "$child_pid" 2>/dev/null; then',
  '      wait "$child_pid" 2>/dev/null',
  "      return $?",
  "    fi",
  "    k=$((k + 1))",
  "  done",
  "  return 0",
  "}",
  "i=0",
  'while kill -0 "$PID" 2>/dev/null && [ "$i" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done',
  "export_relaunch_identity",
  'if [ "$KIND" = open ]; then',
  '  open -n "$TARGET" >/dev/null 2>&1 && exit 0',
  '  rc=$?',
  '  log_err "relaunch open -n failed (code $rc), retrying open"',
  '  open "$TARGET" >/dev/null 2>&1 && exit 0',
  '  rc=$?',
  '  log_err "relaunch open failed (code $rc), trying direct executable fallback"',
  '  try_exec "$FALLBACK" 0 && exit 0',
  '  rc=$?',
  '  log_err "relaunch direct fallback failed (code $rc)"',
  "  notify_failure",
  '  exit "$rc"',
  "else",
  '  if [ ! -x "$TARGET" ]; then',
  '    log_err "relaunch exec failed: target not executable"',
  '    try_exec "$FALLBACK" 0 && exit 0',
  "    notify_failure",
  "    exit 126",
  "  fi",
  '  try_exec "$TARGET" 0 && exit 0',
  '  rc=$?',
  '  log_err "relaunch exec failed (code $rc), retrying with APPIMAGE_EXTRACT_AND_RUN=1"',
  '  try_exec "$TARGET" 1 && exit 0',
  '  rc=$?',
  '  log_err "relaunch AppImage extract-and-run failed (code $rc), trying fallback executable"',
  '  if [ -n "$FALLBACK" ] && [ "$FALLBACK" != "$TARGET" ]; then',
  '    try_exec "$FALLBACK" 0 && exit 0',
  '    rc=$?',
  '    log_err "relaunch fallback executable failed (code $rc)"',
  "  fi",
  "  notify_failure",
  '  exit "$rc"',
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
    const timer = setTimeout(() => {
      const timeoutError = new Error();
      timeoutError.name = "ETIMEDOUT";
      finish(Object.assign(timeoutError, { code: "ETIMEDOUT" }));
    }, DEFAULT_SPAWN_WAIT_TIMEOUT_MS);
    timer.unref?.();
    child.once("spawn", onSpawn);
    child.once("error", onError);
  });
}

/**
 * Escape-hatch & unlinked-bundle quit/relaunch across macOS, Windows, and Linux:
 * 1. Best-effort bounded stop of owned host (never hangs the escape hatch past 2 s).
 * 2. macOS packaged `.app`: verifies target exists, awaits detached wait-for-exit + `open -n <bundle>`
 *    helper spawn (with `open` and direct bundle binary fallbacks; falls back to `app.relaunch()`
 *    on target/spawn error).
 * 3. Linux AppImage: verifies `$APPIMAGE` is executable, awaits detached wait-for-exit + scrubbed env
 *    helper spawn (with `APPIMAGE_EXTRACT_AND_RUN=1` and `execPath` fallbacks).
 * 4. Windows and unpackaged builds: `app.relaunch()`.
 * 5. Immediate `app.exit(0)`.
 */
export async function performForceQuitAndRelaunch(deps: ForceQuitAndRelaunchDeps): Promise<void> {
  const platform = deps.platform ?? process.platform;
  const env = deps.env ?? process.env;
  const pid = deps.processId ?? process.pid;
  const shellPath = deps.shellPath ?? "/bin/sh";
  const relaunchLogPath = deps.relaunchLogPath ?? "";
  const allowFailureUi = deps.allowFailureUi === false ? "0" : "1";
  const identity = [...relaunchIdentityArgs(env["GOAT2_DATA_DIR"], env["GOAT2_HOST_PORT"]), ...relaunchCaArgs(env)];
  const isTargetLaunchable = deps.isTargetLaunchable ?? defaultIsTargetLaunchable;
  const stopTimeoutMs = Math.max(50, deps.hostStopTimeoutMs ?? DEFAULT_HOST_STOP_TIMEOUT_MS);
  const trace = createQuitTrace({ trigger: "update", ...(deps.log ? { log: deps.log } : {}) });
  trace.mark("relaunch-begin", `platform=${platform} packaged=${deps.isPackaged}`);

  if (deps.stopOwnedHost) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let stopOutcome = "done";
    try {
      await Promise.race([
        deps.stopOwnedHost().catch(() => { stopOutcome = "error"; }),
        new Promise<void>((resolve) => {
          timer = setTimeout(() => { stopOutcome = "timeout"; resolve(); }, stopTimeoutMs);
          timer.unref?.();
        }),
      ]);
    } finally {
      if (timer !== undefined) clearTimeout(timer);
    }
    trace.mark("host-stop", stopOutcome);
  }

  const spawnDetached = deps.spawnDetached ?? defaultSpawnDetached;
  let launchedViaHelper = false;

  if (platform === "darwin" && deps.isPackaged) {
    const bundlePath = resolveMacAppBundlePath(deps.execPath);
    if (bundlePath !== null && (await isTargetLaunchable(bundlePath, "open"))) {
      const macFallbackExec = join(bundlePath, "Contents", "MacOS", basename(deps.execPath));
      try {
        await spawnDetached(
          shellPath,
          ["-c", POSIX_RELAUNCH_SCRIPT, "goat2-relaunch", String(pid), "open", bundlePath, relaunchLogPath, macFallbackExec, allowFailureUi, ...identity],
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
          ["-c", POSIX_RELAUNCH_SCRIPT, "goat2-relaunch", String(pid), "exec", appImagePath, relaunchLogPath, deps.execPath, allowFailureUi, ...identity],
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
  trace.mark("app-exit", launchedViaHelper ? "helper" : "app-relaunch");
  deps.exitApp(0);
}
