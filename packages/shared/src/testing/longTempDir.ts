// @effect-diagnostics nodeBuiltinImport:off - runs once at test setup, outside any Effect runtime.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";

import { afterAll } from "vite-plus/test";

import { describeLeaks, enterTestTempSandbox, GUARD_ENV } from "./testTempSandbox.ts";

/** Canonicalizes process temp env (`TEMP`/`TMP` on Windows 8.3 short paths, `TMPDIR` on macOS `/var` symlinks) to match `realpath`. */
export const canonicalizeProcessTempDir = (): void => {
  let canonical: string;
  try {
    canonical = NodeFS.realpathSync.native(NodeOS.tmpdir());
  } catch {
    // Leave the host's value alone if it cannot be resolved.
    return;
  }
  // oxlint-disable-next-line goat/no-global-process-runtime -- Every test config loads this setup, and HostProcess imports node:sea, which mobile tests cannot bundle.
  if (NodeOS.platform() === "win32") {
    process.env.TEMP = canonical;
    process.env.TMP = canonical;
    return;
  }
  if (canonical !== NodeOS.tmpdir()) {
    process.env.TMPDIR = canonical;
  }
};

canonicalizeProcessTempDir();

// Each test file gets its own temp directory, deleted after the file's own hooks run.
const sandbox = enterTestTempSandbox();
afterAll(() => {
  const leaked = sandbox.close();
  if (leaked.length === 0) return;
  const message = describeLeaks(leaked);
  if (process.env[GUARD_ENV] === "fail") throw new Error(message);
  process.stderr.write(`${message}\n`);
});
