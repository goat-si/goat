// @effect-diagnostics nodeBuiltinImport:off - runs at test setup and process exit, outside any Effect runtime.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

const LEAK_PREFIX = "goat-";
const SANDBOX_PREFIX = "goat-test-";
/** Preserves the original parent dir so reused workers never nest sandboxes. */
const PARENT_ENV = "GOAT_TEST_PARENT_TMPDIR";
export const GUARD_ENV = "GOAT_TEST_TMP_GUARD";

const SIGNALS = ["SIGINT", "SIGTERM", "SIGHUP"] as const;
const WINDOWS_TEMP_ENV_KEYS = ["TMPDIR", "TEMP", "TMP"] as const;
const POSIX_TEMP_ENV_KEYS = ["TMPDIR"] as const;

// macOS sockaddr_un.sun_path holds 104 bytes including NUL; leave room for `<sandbox>/goat2-<12-hex>/<24-hex>.sock`.
const DARWIN_SUN_PATH_BYTES = 103;
const LONGEST_SANDBOX_SOCKET_RELATIVE_PATH = NodePath.posix.join(
  `${SANDBOX_PREFIX}XXXXXX`,
  `goat2-${"0".repeat(12)}`,
  `${"0".repeat(24)}.sock`,
);

/** Falls back to `/tmp` on macOS when inherited `TMPDIR` would push test Unix sockets past `sun_path` (EINVAL). */
export const sandboxParentFor = (
  platform: NodeJS.Platform,
  inherited: string,
  resolveTmp: () => string,
): string => {
  if (
    platform !== "darwin" ||
    Buffer.byteLength(NodePath.posix.join(inherited, LONGEST_SANDBOX_SOCKET_RELATIVE_PATH)) <=
      DARWIN_SUN_PATH_BYTES
  ) {
    return inherited;
  }
  try {
    const fallback = resolveTmp();
    return Buffer.byteLength(fallback) < Buffer.byteLength(inherited) ? fallback : inherited;
  } catch {
    return inherited;
  }
};

const sandboxParent = (platform: NodeJS.Platform): string =>
  sandboxParentFor(platform, NodeOS.tmpdir(), () => NodeFS.realpathSync.native("/tmp"));

export interface TestTempSandbox {
  readonly directory: string;
  readonly close: () => ReadonlyArray<string>;
}

const removeQuietly = (path: string) => {
  try {
    NodeFS.rmSync(path, { recursive: true, force: true, maxRetries: 3 });
  } catch {
    // Best effort on exit.
  }
};

export const enterTestTempSandbox = (
  // oxlint-disable-next-line goat/no-global-process-runtime -- Every test config loads this setup, and HostProcess imports node:sea, which mobile tests cannot bundle.
  platform: NodeJS.Platform = NodeOS.platform(),
): TestTempSandbox => {
  const keys = platform === "win32" ? WINDOWS_TEMP_ENV_KEYS : POSIX_TEMP_ENV_KEYS;
  const previousEnv = new Map<string, string | undefined>(
    keys.map((key) => [key, process.env[key]]),
  );
  const previousParent = process.env[PARENT_ENV];
  const currentTmp = NodeOS.tmpdir();
  const parent =
    NodePath.basename(currentTmp).startsWith(SANDBOX_PREFIX) && previousParent !== undefined
      ? previousParent
      : sandboxParent(platform);
  const directory = NodeFS.mkdtempSync(NodePath.join(parent, SANDBOX_PREFIX));
  process.env[PARENT_ENV] = parent;
  for (const key of keys) {
    process.env[key] = directory;
  }

  const onExit = () => removeQuietly(directory);
  const onSignal = (signal: NodeJS.Signals) => {
    removeQuietly(directory);
    // Our listener suppresses the default exit. Re-raise only when nobody else handles it.
    if (process.listenerCount(signal) === 1) {
      detach();
      process.kill(process.pid, signal);
    }
  };
  const detach = () => {
    process.off("exit", onExit);
    for (const signal of SIGNALS) process.off(signal, onSignal);
  };
  process.on("exit", onExit);
  for (const signal of SIGNALS) process.on(signal, onSignal);

  return {
    directory,
    close: () => {
      detach();
      if (previousParent === undefined) delete process.env[PARENT_ENV];
      else process.env[PARENT_ENV] = previousParent;
      for (const [key, value] of previousEnv) {
        if (value === undefined) delete process.env[key];
        else process.env[key] = value;
      }
      let leaked: string[] = [];
      try {
        leaked = NodeFS.readdirSync(directory).filter((name) => name.startsWith(LEAK_PREFIX));
      } catch {
        // A test that deleted the sandbox itself leaked nothing into it.
      }
      removeQuietly(directory);
      return leaked.sort();
    },
  };
};

export const describeLeaks = (leaked: ReadonlyArray<string>): string =>
  [
    `This test file left ${leaked.length} ${LEAK_PREFIX}* temp entr${leaked.length === 1 ? "y" : "ies"} behind.`,
    "Delete them in afterEach/afterAll, or create them with a scoped helper such as makeTempDirectoryScoped:",
    ...leaked.map((name) => `  ${name}`),
  ].join("\n");
