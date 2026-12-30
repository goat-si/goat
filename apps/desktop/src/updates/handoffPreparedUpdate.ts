import { randomUUID } from "node:crypto";
import { constants } from "node:fs";
import { rawFs } from "./rawFs.ts";
import { dirname, isAbsolute, join } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import {
  assertTreeContained,
  computeTreeManifestSha256,
  SWAP_HELPER_LOG_FILENAME,
  type InPlaceUpdateDeps,
  type InPlaceUpdateRequest,
  type InPlaceUpdateResult,
  type PreparedUpdateHandle,
} from "./prepareInPlaceUpdate.ts";
import { acquireSwapLock, releaseSwapLock, SWAP_LOCK_TTL_MS, updateSwapLockHelper } from "./swapBootGuard.ts";
import { helperEnvironment, relaunchCaArgs, relaunchIdentityArgs, SWAP_HELPER_MAX_WAIT_S, SWAP_HELPER_SCRIPT } from "./swapHelperScript.ts";
import { HELPER_PID_FILENAME } from "./updateLeftovers.ts";
import { startWindowsUpdateInstall } from "./windowsUpdateInstaller.ts";
import { findUpdateSupervisor } from "./updateSupervisor.ts";

// Real files only: the Electron ASAR hook would turn app.asar into a folder (rawFs.ts).
const { access, lstat, readFile, rm, writeFile } = rawFs;

function fail(detail: string): never {
  throw new UpdateDiagnostic("updateDiagnostic77", { v1: detail });
}

/** Disposes an unused/invalidated PreparedUpdateHandle cleanly (on channel switch, newer offer, dispose). */
export async function disposePreparedUpdate(handle: PreparedUpdateHandle | null | undefined): Promise<void> {
  if (!handle) return;
  try {
    if (handle.method !== "windows-installer" && handle.stagedPath.length > 0) {
      await rm(handle.stagedPath, { recursive: true, force: true }).catch(() => undefined);
    }
    if (handle.stagingDir.length > 0) {
      await rm(handle.stagingDir, { recursive: true, force: true }).catch(() => undefined);
    }
  } finally {
    handle.releaseStagingClaim();
  }
}

/**
 * Verifies a PreparedUpdateHandle is intact immediately prior to swap handoff:
 * checks `(dev, ino)` of both target and staged tree, `assertTreeContained`, and full recursive
 * tree manifest SHA-256 (Terra A-Gate P1 #1).
 */
export async function verifyPreparedHandleIntact(handle: PreparedUpdateHandle): Promise<boolean> {
  try {
    const stagedStat = await lstat(handle.stagedPath);
    if (stagedStat.isSymbolicLink()) return false;
    if (stagedStat.dev !== handle.stagedDevIno.dev || stagedStat.ino !== handle.stagedDevIno.ino) return false;
    if (handle.method !== "windows-installer") {
      const targetStat = await lstat(handle.targetPath);
      if (targetStat.isSymbolicLink()) return false;
      if (targetStat.dev !== handle.targetDevIno.dev || targetStat.ino !== handle.targetDevIno.ino) return false;
      if (stagedStat.isDirectory()) await assertTreeContained(handle.stagedPath);
    }
    const manifest = await computeTreeManifestSha256(handle.stagedPath);
    return manifest === handle.expectedTreeManifestSha256;
  } catch {
    return false;
  }
}

async function shouldUseSystemdRun(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
  deps: InPlaceUpdateDeps,
): Promise<boolean> {
  if (platform !== "linux") return false;
  const xdg = env["XDG_RUNTIME_DIR"];
  if (typeof xdg !== "string" || xdg.length === 0) return false;
  const checkPath = deps.pathExists ?? ((p: string) => access(p).then(() => true, () => false));
  if (!(await checkPath(join(xdg, "bus")))) return false;
  for (const dir of (env["PATH"] ?? "/usr/bin:/bin").split(":")) {
    if (dir.length > 0 && isAbsolute(dir)) {
      if (await access(join(dir, "systemd-run"), constants.X_OK).then(() => true, () => false)) return true;
    }
  }
  return false;
}

function escapeSystemdExecArgs(args: readonly string[]): string[] {
  return args.map((arg) => arg.replaceAll("$", () => "$$"));
}

/**
 * Waits for `$STAGING/helper.ready` (`<swapGeneration>:<helperPid>`) written atomically by
 * `SWAP_HELPER_SCRIPT` on startup. Critical for `systemd-run`, where `spawnDetached` returns the
 * transient `systemd-run` client PID that exits immediately while the real `/bin/sh` helper runs
 * inside the systemd user unit (C-Gate Round 2 P1 #3).
 */
async function waitForHelperReadyPid(
  stagingDir: string,
  swapGeneration: string,
  timeoutMs: number,
  ended: () => boolean = () => false,
): Promise<number | null> {
  const readyPath = join(stagingDir, "helper.ready");
  const prefix = `${swapGeneration}:`;
  const deadline = Date.now() + Math.max(100, timeoutMs);
  while (Date.now() <= deadline) {
    try {
      const content = (await readFile(readyPath, "utf8")).trim();
      if (content.startsWith(prefix)) {
        const pid = Number.parseInt(content.slice(prefix.length), 10);
        if (Number.isSafeInteger(pid) && pid > 1) return pid;
      }
    } catch {
      // Not written yet.
    }
    if (ended()) return null;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  return null;
}

/** Ends a helper that never reported ready. True once it is certainly gone, so another one may take its place. */
async function endUnreadyHelper(pid: number, deps: InPlaceUpdateDeps): Promise<boolean> {
  if (!deps.isProcessAlive) return false;
  try { deps.killProcess?.(pid); } catch { /* Already gone. */ }
  for (let attempt = 0; attempt < 40; attempt += 1) {
    if (!deps.isProcessAlive(pid)) return true;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  return false;
}

/**
 * Phase 2 — Instant Restart Handoff (`handoffPreparedUpdate`).
 * Verifies the sealed handle, acquires exclusive generation-scoped `swap.lock`, spawns the detached
 * swap helper, updates `swap.lock` with helperPid, and transfers staging ownership to the helper.
 */
export async function handoffPreparedUpdate(
  handle: PreparedUpdateHandle,
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
): Promise<InPlaceUpdateResult> {
  if (handle.method === "windows-installer") {
    const intact = await verifyPreparedHandleIntact(handle);
    if (!intact || (request.expectedDownloadSha256 !== undefined &&
      handle.expectedSealSha256.toLowerCase() !== request.expectedDownloadSha256.toLowerCase())) throw new UpdateDiagnostic("updateArtifactSwap");
    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) return { kind: "deferred" };
    const started = await startWindowsUpdateInstall(
      {
        setupPath: handle.stagedPath,
        expectedSetupSha256: request.expectedDownloadSha256 ?? handle.expectedSealSha256,
        updatesDir: request.updatesDir,
        processId: request.processId,
        ...(request.hostProcessId !== undefined ? { hostProcessId: request.hostProcessId } : {}),
        execPath: request.execPath,
        ...(request.expectedBundleId !== undefined ? { bundleId: request.expectedBundleId } : {}),
        env: helperEnvironment(request.env),
        ...(request.relaunchDataDir !== undefined ? { relaunchDataDir: request.relaunchDataDir } : {}),
        ...(request.waitSeconds !== undefined ? { waitSeconds: request.waitSeconds } : {}),
        ...(request.helperReadyTimeoutMs !== undefined ? { readyTimeoutMs: request.helperReadyTimeoutMs } : {}),
        ...(request.relaunchInBackground === true ? { relaunchInBackground: true } : {}),
        ...(request.stayClosed ? { stayClosed: true } : {}),
      },
      deps,
    );
    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) {
      if (started.helperPid !== undefined) {
        try { deps.killProcess?.(started.helperPid); } catch { /* Already gone. */ }
      }
      return { kind: "deferred" };
    }
    return {
      kind: "helper-spawned",
      method: handle.method,
      targetPath: handle.targetPath,
      logPath: started.logPath,
      cancelPath: started.cancelPath,
      ...(started.helperPid !== undefined ? { helperPid: started.helperPid } : {}),
    };
  }

  let swapGeneration: string | null = null;
  let handedOff = false;
  try {
    const intact = await verifyPreparedHandleIntact(handle);
    if (!intact) throw new UpdateDiagnostic("updateArtifactSwap");

    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) {
      // Preserve the valid pre-staged handle so the next restart attempt stays instant.
      return { kind: "deferred" };
    }

    const nowMs = Date.now();
    const waitSeconds = Math.max(0, Math.floor(request.waitSeconds ?? 0));
    const effectiveWaitS = waitSeconds > 0 ? waitSeconds : SWAP_HELPER_MAX_WAIT_S;
    const lockTtlMs = Math.max(SWAP_LOCK_TTL_MS, (effectiveWaitS + 120) * 1000);
    swapGeneration = randomUUID();
    const swapLockPath = await acquireSwapLock(request.updatesDir, {
      generation: swapGeneration,
      helperPid: null,
      oldPid: request.processId,
      targetPath: handle.targetPath,
      targetVersion: handle.version,
      createdAtMs: nowMs,
      deadlineMs: nowMs + lockTtlMs,
    });

    const logPath = join(request.updatesDir, SWAP_HELPER_LOG_FILENAME);
    const cancelPath = join(handle.stagingDir, "cancel");
    const shArgs = [
      "-c",
      SWAP_HELPER_SCRIPT,
      "goat2-update-helper",
      String(request.processId),
      handle.targetPath,
      handle.stagedPath,
      handle.stagedPath,
      handle.backupPath,
      handle.stagingDir,
      logPath,
      handle.relaunchKind,
      handle.relaunchPath,
      String(waitSeconds),
      handle.keepBackup ? "keep" : "delete",
      request.stayClosed ? "none" : request.relaunchInBackground === true ? "background" : "foreground",
      cancelPath,
      typeof request.hostProcessId === "number" && request.hostProcessId > 0 ? String(request.hostProcessId) : "",
      swapLockPath,
      swapGeneration,
      handle.expectedTreeManifestSha256,
      handle.swapExchangeBin ?? "",
      request.userDataDir ?? dirname(request.updatesDir),
      request.platform === "linux" && typeof request.env["APPDIR"] === "string" ? request.env["APPDIR"] : "",
      `${handle.stagedDevIno.dev}:${handle.stagedDevIno.ino}`,
      `${handle.targetDevIno.dev}:${handle.targetDevIno.ino}`,
      handle.oldRelaunchPath,
      // #5946: the active data folder and a custom host port survive the relaunch (the helper env has no GOAT2_ vars).
      ...relaunchIdentityArgs(request.relaunchDataDir, request.env["GOAT2_HOST_PORT"]),
      ...relaunchCaArgs(request.env),
    ];

    const useSystemd = await shouldUseSystemdRun(request.platform, request.env, deps);
    const supervisor = request.platform === "darwin" ? await findUpdateSupervisor(request.execPath) : null;
    const spawnFile = useSystemd ? "systemd-run" : supervisor ?? "/bin/sh";
    const spawnArgs = useSystemd
      ? ["--user", "--collect", "--quiet", "--property=KillMode=process", `--unit=goat2-desktop-update-${request.processId}`, "/bin/sh", ...escapeSystemdExecArgs(shArgs)]
      : supervisor !== null ? ["--handoff-v1", ...shArgs] : shArgs;

    let spawnedPid: number | undefined;
    let supervised = supervisor !== null && !useSystemd;
    try {
      try {
        spawnedPid = await deps.spawnDetached(spawnFile, spawnArgs, helperEnvironment(request.env));
      } catch (error) {
        if (supervisor === null) throw error;
        supervised = false;
        spawnedPid = await deps.spawnDetached("/bin/sh", shArgs, helperEnvironment(request.env));
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code === "EROFS") {
        throw new UpdateDiagnostic("updateInstallReadOnlyVolume");
      }
      fail("could not start the update helper: " + (error instanceof Error ? error.message : String(error)));
    }

    // C-Gate Round 2 P1 #3: under systemd-run, spawnedPid is the transient systemd-run client, NOT
    // the helper shell inside the unit. Always resolve the authenticated helper PID from helper.ready.
    const requireReady = useSystemd || deps.waitForHelperReady === true;
    let helperPid: number | undefined = spawnedPid;
    if (requireReady) {
      const readyTimeoutMs = request.helperReadyTimeoutMs ?? 5_000;
      const supervisorPid = supervised ? spawnedPid : undefined;
      let readyPid = await waitForHelperReadyPid(handle.stagingDir, swapGeneration, readyTimeoutMs, () =>
        supervisorPid !== undefined && deps.isProcessAlive?.(supervisorPid) === false);
      if (readyPid === null && supervisorPid !== undefined && await endUnreadyHelper(supervisorPid, deps)) {
        // The supervisor only adds following a moved app: without it the script does its work as before. A report the
        // supervisor wrote at the last moment names a helper that is gone.
        await rm(join(handle.stagingDir, "helper.ready"), { force: true });
        spawnedPid = await deps.spawnDetached("/bin/sh", shArgs, helperEnvironment(request.env));
        readyPid = await waitForHelperReadyPid(handle.stagingDir, swapGeneration, readyTimeoutMs);
        if (readyPid !== spawnedPid) readyPid = null;
      }
      if (readyPid === null) {
        if (!useSystemd && spawnedPid !== undefined) {
          try { deps.killProcess?.(spawnedPid); } catch { /* best effort */ }
        }
        fail("update helper did not report ready before handoff");
      }
      helperPid = readyPid;
    }

    if (helperPid !== undefined) {
      await updateSwapLockHelper(request.updatesDir, swapGeneration, helperPid).catch(() => undefined);
      await writeFile(join(handle.stagingDir, HELPER_PID_FILENAME), String(helperPid), { flag: "wx" }).catch(() => undefined);
    }
    handedOff = true;
    handle.releaseStagingClaim();
    return {
      kind: "helper-spawned",
      method: handle.method,
      targetPath: handle.targetPath,
      logPath,
      ...(helperPid !== undefined ? { helperPid } : {}),
      cancelPath,
      swapGeneration,
    };
  } catch (error) {
    if (!handedOff) {
      if (swapGeneration !== null) {
        await releaseSwapLock(request.updatesDir, swapGeneration).catch(() => undefined);
      }
      await disposePreparedUpdate(handle);
    }
    throw error;
  }
}
