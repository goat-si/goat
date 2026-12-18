export const PRESERVED_EXTRA_CA_CERTS_ENV = "GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS";
export const ALLOW_UNSAFE_NO_SANDBOX_ENV = "GOAT2_ALLOW_UNSAFE_NO_SANDBOX";

const CONTROL_CHAR_PATTERN = /[\u0000-\u001F\u007F]/;

export interface LinuxChromeSandboxStat {
  readonly exists: boolean;
  readonly isSymlink: boolean;
  readonly isFile: boolean;
  readonly executable: boolean;
  readonly uid: number;
  readonly mode: number;
}

export interface LinuxSandboxProbeInput {
  readonly platform: NodeJS.Platform;
  readonly chromeSandbox: LinuxChromeSandboxStat;
  readonly userNamespacesAvailable: boolean;
  readonly env: Readonly<Record<string, string | undefined>>;
}

export type LinuxSandboxProbeVerdict =
  | {
      readonly allowed: true;
      readonly useNoSandbox: boolean;
      readonly reason: "non_linux" | "setuid_chrome_sandbox" | "unprivileged_userns" | "explicit_unsafe_opt_in";
    }
  | {
      readonly allowed: false;
      readonly useNoSandbox: false;
      readonly reason: "sandbox_unavailable";
      readonly diagnostic: string;
    };

export function isValidSetuidChromeSandbox(stat: LinuxChromeSandboxStat): boolean {
  return (
    stat.exists &&
    !stat.isSymlink &&
    stat.isFile &&
    stat.executable &&
    stat.uid === 0 &&
    (stat.mode & 0o7777) === 0o4755
  );
}

/**
 * Fail-closed Linux AppImage/desktop sandbox probe.
 * Refuses to silently downgrade to `--no-sandbox` when neither a non-symlink `0:4755` `chrome-sandbox`
 * nor unprivileged user namespaces are available, unless `GOAT2_ALLOW_UNSAFE_NO_SANDBOX=1` is set explicitly.
 */
export function evaluateLinuxSandboxProbe(input: LinuxSandboxProbeInput): LinuxSandboxProbeVerdict {
  if (input.platform !== "linux") {
    return { allowed: true, useNoSandbox: false, reason: "non_linux" };
  }
  if (isValidSetuidChromeSandbox(input.chromeSandbox)) {
    return { allowed: true, useNoSandbox: false, reason: "setuid_chrome_sandbox" };
  }
  if (input.userNamespacesAvailable) {
    return { allowed: true, useNoSandbox: false, reason: "unprivileged_userns" };
  }
  if (input.env[ALLOW_UNSAFE_NO_SANDBOX_ENV] === "1") {
    return { allowed: true, useNoSandbox: true, reason: "explicit_unsafe_opt_in" };
  }
  return {
    allowed: false,
    useNoSandbox: false,
    reason: "sandbox_unavailable",
    diagnostic:
      "GOAT 2 refused to start without a Chromium sandbox: chrome-sandbox is not root-owned mode 4755 and unprivileged user namespaces are unavailable. Enable user namespaces or configure chrome-sandbox (or explicitly set GOAT2_ALLOW_UNSAFE_NO_SANDBOX=1 to override).",
  };
}

/**
 * Recovers a Linux `NODE_EXTRA_CA_CERTS` path preserved by the AppImage/desktop launcher before
 * Electron's `EnableNodeOptionsEnvironmentVariable=false` fuse stripped `NODE_EXTRA_CA_CERTS`.
 */
export function resolvePreservedLinuxExtraCaCerts(
  env: Readonly<Record<string, string | undefined>>,
): string | undefined {
  const raw = env[PRESERVED_EXTRA_CA_CERTS_ENV] ?? env["NODE_EXTRA_CA_CERTS"];
  if (typeof raw !== "string" || raw.length === 0) return undefined;
  const trimmed = raw.replace(/\r?\n$/, "");
  if (!trimmed.startsWith("/") || CONTROL_CHAR_PATTERN.test(trimmed)) return undefined;
  return trimmed;
}

/** Runs the fail-closed Linux sandbox & preserved-CA startup diagnostic probe asynchronously. */
export async function logLinuxStartupSandboxStatus(
  execPath: string,
  argv: ReadonlyArray<string>,
  env: Readonly<Record<string, string | undefined>>,
  log: (line: string) => void,
): Promise<void> {
  const [{ access, lstat }, { constants }, { dirname, join }] = await Promise.all([
    import("node:fs/promises"),
    import("node:fs"),
    import("node:path"),
  ]);
  const helperPath = join(dirname(execPath), "chrome-sandbox");
  let chromeSandbox: LinuxChromeSandboxStat = {
    exists: false, isSymlink: false, isFile: false, executable: false, uid: -1, mode: 0,
  };
  try {
    const st = await lstat(helperPath);
    let executable = false;
    try { await access(helperPath, constants.X_OK); executable = true; } catch { executable = false; }
    chromeSandbox = {
      exists: true, isSymlink: st.isSymbolicLink(), isFile: st.isFile(), executable, uid: st.uid, mode: st.mode,
    };
  } catch { /* chrome-sandbox absent */ }
  const verdict = evaluateLinuxSandboxProbe({
    platform: "linux",
    chromeSandbox,
    userNamespacesAvailable: !argv.includes("--no-sandbox"),
    env,
  });
  if (!verdict.allowed) log(`linux sandbox probe: ${verdict.diagnostic}`);
  if (resolvePreservedLinuxExtraCaCerts(env) !== undefined) {
    log("linux startup: preserved NODE_EXTRA_CA_CERTS path detected");
  }
}
