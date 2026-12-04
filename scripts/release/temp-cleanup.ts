import { rm as fsRm } from "node:fs/promises";
import { setTimeout as delay } from "node:timers/promises";

// Removes a verifier temp folder. On Windows a binary the verifier just ran (hc.exe --version under x64
// emulation on arm64, release run 47367001889) can stay locked for a moment after its process exited and
// was reaped, so unlink fails with EPERM/EBUSY (ENOTEMPTY: a folder whose last entry is still being freed).
// Those codes are retried with a bounded linear backoff (7 waits, 7 s in all); anything else, or the same
// code after the last attempt, throws with the path, code and attempt count. herdr-core 0.1.22's
// `--version` starts no child (clap prints and exits before any core/socket work), so there is no
// leftover process to wait for here.

export type TempTreeRm = (path: string, options: { readonly recursive: true; readonly force: true }) => Promise<void>;

export interface RemoveTempTreeOptions {
  readonly rm?: TempTreeRm;
  readonly sleep?: (ms: number) => Promise<void>;
}

export const TEMP_REMOVE_ATTEMPTS = 8;
const TEMP_REMOVE_STEP_MS = 250;
const RETRYABLE_CODES: ReadonlySet<string> = new Set(["EPERM", "EBUSY", "ENOTEMPTY"]);

function errorCode(err: unknown): string | undefined {
  const code = (err as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : undefined;
}

export async function removeTempTree(path: string, options: RemoveTempTreeOptions = {}): Promise<void> {
  const rm = options.rm ?? fsRm;
  const sleep = options.sleep ?? ((ms: number) => delay(ms));
  for (let attempt = 1; ; attempt += 1) {
    try {
      await rm(path, { recursive: true, force: true });
      return;
    } catch (err) {
      const code = errorCode(err);
      const retryable = code !== undefined && RETRYABLE_CODES.has(code);
      if (!retryable || attempt >= TEMP_REMOVE_ATTEMPTS) {
        const detail = err instanceof Error ? err.message : String(err);
        const failure: NodeJS.ErrnoException = new Error(
          `could not remove temporary folder ${path}: ${code ?? "error"} after ${attempt} attempt${attempt === 1 ? "" : "s"} (${detail})`,
          { cause: err },
        );
        if (code !== undefined) failure.code = code;
        throw failure;
      }
      await sleep(TEMP_REMOVE_STEP_MS * attempt);
    }
  }
}
