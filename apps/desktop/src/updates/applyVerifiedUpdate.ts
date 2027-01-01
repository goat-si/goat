import { execFile as nodeExecFile, spawn as nodeSpawn } from "node:child_process";
import {
  disposePreparedUpdate,
  handoffPreparedUpdate,
  verifyPreparedHandleIntact,
} from "./handoffPreparedUpdate.ts";
import { assertLinuxElfArch } from "./linuxUpdateArchive.ts";
import {
  computeTreeManifestSha256,
  exchangeAvailable,
  prepareInPlaceUpdate,
  selectInPlaceMethod,
  SWAP_HELPER_LOG_FILENAME,
  treeCoveredBy,
  UpdateDiskSpaceError,
  type ExecFileResult,
  type InPlaceMethod,
  type InPlaceUpdateDeps,
  type InPlaceUpdateRequest,
  type InPlaceUpdateResult,
  type PreparedUpdateHandle,
  type PrepareUpdateOutcome,
} from "./prepareInPlaceUpdate.ts";
import { helperEnvironment, SWAP_HELPER_MAX_WAIT_S, SWAP_HELPER_SCRIPT } from "./swapHelperScript.ts";
import { assertTreeContained, assertUpdateWritable } from "./updateTree.ts";
import { startIndependentWindowsHelper, startWindowsHelperOutsideJob } from "./windowsUpdateInstaller.ts";

export {
  assertLinuxElfArch,
  assertTreeContained,
  assertUpdateWritable,
  computeTreeManifestSha256,
  disposePreparedUpdate,
  exchangeAvailable,
  handoffPreparedUpdate,
  helperEnvironment,
  prepareInPlaceUpdate,
  selectInPlaceMethod,
  SWAP_HELPER_LOG_FILENAME,
  SWAP_HELPER_MAX_WAIT_S,
  SWAP_HELPER_SCRIPT,
  treeCoveredBy,
  UpdateDiskSpaceError,
  verifyPreparedHandleIntact,
  type ExecFileResult,
  type InPlaceMethod,
  type InPlaceUpdateDeps,
  type InPlaceUpdateRequest,
  type InPlaceUpdateResult,
  type PreparedUpdateHandle,
  type PrepareUpdateOutcome,
};

/**
 * Convenience wrapper that runs Phase 1 (`prepareInPlaceUpdate`) followed immediately by
 * Phase 2 (`handoffPreparedUpdate`). Production updates invoke the two phases separately so
 * heavy mount/extract/verify work finishes in the background before the user clicks Restart.
 */
export async function applyVerifiedUpdateInPlace(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
): Promise<InPlaceUpdateResult> {
  const prepared = await prepareInPlaceUpdate(request, deps);
  if (prepared.kind === "not-applicable") return { kind: "not-applicable" };
  const result = await handoffPreparedUpdate(prepared.handle, request, deps);
  if (result.kind === "deferred") {
    await disposePreparedUpdate(prepared.handle);
  }
  return result;
}

/** Production dependencies: argv-only execFile and a detached, unreferenced helper. */
export function createNodeInPlaceUpdateDeps(): InPlaceUpdateDeps {
  return {
    execFile: (file, args, env) =>
      new Promise((resolvePromise, reject) => {
        nodeExecFile(
          file,
          [...args],
          {
            maxBuffer: 16 * 1024 * 1024,
            timeout: 15 * 60 * 1000,
            env: env ?? process.env,
            windowsHide: true,
          },
          (error, stdout, stderr) => {
            if (error) reject(error);
            else resolvePromise({ stdout: String(stdout), stderr: String(stderr) });
          },
        );
      }),
    spawnDetached: (file, args, env) => {
      if (process.platform === "win32") return startIndependentWindowsHelper(file, args, env);
      return new Promise((resolvePromise, reject) => {
        const child = nodeSpawn(file, [...args], { detached: true, stdio: "ignore", env, windowsHide: true });
        child.once("error", reject);
        child.once("spawn", () => {
          child.unref();
          resolvePromise(child.pid);
        });
      });
    },
    ...(process.platform === "win32"
      ? { spawnOutsideJob: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => startWindowsHelperOutsideJob(file, args, env) }
      : {}),
    isProcessAlive: (pid) => {
      try {
        process.kill(pid, 0);
        return true;
      } catch (error) {
        return (error as NodeJS.ErrnoException).code !== "ESRCH";
      }
    },
    killProcess: (pid) => {
      process.kill(pid);
    },
    waitForHelperReady: true,
  };
}
