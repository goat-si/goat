import { spawn as nodeSpawn } from "node:child_process";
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
  readonly relaunchApp: () => void;
  readonly exitApp: (code: number) => void;
  readonly spawnDetached?: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => void;
  readonly log?: (line: string) => void;
}

const DEFAULT_HOST_STOP_TIMEOUT_MS = 2_000;

/**
 * Constant POSIX sh relauncher: waits briefly for the old process PID to exit (so SingletonLock
 * is released) and then reopens the macOS `.app` bundle via LaunchServices (`open -n`) or
 * re-executes a Linux `$APPIMAGE` directly (avoiding the unmounting FUSE `$APPDIR`).
 */
const POSIX_RELAUNCH_SCRIPT = [
  'PID=$1; KIND=$2; TARGET=$3',
  "i=0",
  'while kill -0 "$PID" 2>/dev/null && [ "$i" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done',
  'if [ "$KIND" = open ]; then open -n "$TARGET" >/dev/null 2>&1 || true',
  'else nohup "$TARGET" >/dev/null 2>&1 </dev/null & fi',
].join("\n");

function defaultSpawnDetached(file: string, args: readonly string[], env: NodeJS.ProcessEnv): void {
  const child = nodeSpawn(file, [...args], { detached: true, stdio: "ignore", env, windowsHide: true });
  child.unref();
}

/**
 * Escape-hatch & unlinked-bundle quit/relaunch across macOS, Windows, and Linux:
 * 1. Best-effort bounded stop of owned host (never hangs the escape hatch past 2 s).
 * 2. macOS packaged `.app`: detached wait-for-exit + `open -n <bundle>` (re-enters LaunchServices
 *    on the new on-disk bundle).
 * 3. Linux AppImage: detached wait-for-exit + scrubbed env + `$APPIMAGE` (avoids unmounting FUSE).
 * 4. Windows and unpackaged builds: `app.relaunch()`.
 * 5. Immediate `app.exit(0)`.
 */
export async function performForceQuitAndRelaunch(deps: ForceQuitAndRelaunchDeps): Promise<void> {
  const platform = deps.platform ?? process.platform;
  const env = deps.env ?? process.env;
  const pid = deps.processId ?? process.pid;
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
    if (bundlePath !== null) {
      try {
        spawnDetached(
          "/bin/sh",
          ["-c", POSIX_RELAUNCH_SCRIPT, "goat2-relaunch", String(pid), "open", bundlePath],
          helperEnvironment(env),
        );
        launchedViaHelper = true;
      } catch (error) {
        deps.log?.(`updates: detached macOS relaunch failed, falling back to app.relaunch: ${String(error)}`);
      }
    }
  } else if (platform === "linux" && typeof env["APPIMAGE"] === "string" && isAbsolute(env["APPIMAGE"])) {
    try {
      spawnDetached(
        "/bin/sh",
        ["-c", POSIX_RELAUNCH_SCRIPT, "goat2-relaunch", String(pid), "exec", env["APPIMAGE"]],
        helperEnvironment(env),
      );
      launchedViaHelper = true;
    } catch (error) {
      deps.log?.(`updates: detached AppImage relaunch failed, falling back to app.relaunch: ${String(error)}`);
    }
  }

  if (!launchedViaHelper) {
    deps.relaunchApp();
  }
  deps.exitApp(0);
}
