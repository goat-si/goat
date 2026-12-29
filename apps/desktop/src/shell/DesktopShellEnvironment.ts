// Adapted from GOAT v1 apps/desktop/src/shell/DesktopShellEnvironment.ts (origin/dev 916b5ccc1b2),
// installPosixEnvironment and its cache: an app opened from Finder or the Dock gets launchd's minimal
// PATH, so the host and the agent CLIs it starts (codex, pi, opencode, muse) would not be found.
// v1's rules are kept (login shell probe -ilc with a 10 s deadline, launchctl PATH fallback on macOS,
// login shell PATH first then the inherited one, well-known CLI folders appended, preferred and
// fill-if-missing variables, locale hydration, cache keyed by platform/home/SHELL/ZDOTDIR).
// GOAT 2 differences: no Effect services; the result goes into the host's environment object (the
// host has no channel for later updates, so a refresh applies to the next host start); v1-only names
// (GOAT_RELEASE_BASE_URL, GOAT/T3 telemetry switches) and the Linux DBus/Windows probes are left out.
import { spawn } from "node:child_process";
import { mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { resolvePreservedLinuxExtraCaCerts } from "../app/linuxSandboxProbe.ts";
import { appendWellKnownCliDirs, LOGIN_SHELL_RETRY_DELAYS_MS, POSIX_LOGIN_SHELL_PROBE_TIMEOUT_MS } from "./cliPath.ts";
import { buildEnvironmentCaptureCommand, extractEnvironmentValues } from "./shellEnvironmentCapture.ts";
import { listLoginShellCandidates, mergePathValues } from "./shellPath.ts";
import { dropSshSessionEnvironment } from "./sshSessionEnvironment.ts";

// Kept here for existing importers; main.ts imports the small module directly so it stays out of the boot chunk.
export { dropSshSessionEnvironment, SSH_SESSION_ENV_NAMES } from "./sshSessionEnvironment.ts";

/**
 * Claude Code's environment credentials (the probe in crates/goat2-engine-claude/src/probe/auth_status.rs reads the
 * first three) and the endpoint a key belongs to: a gateway key must not reach the default endpoint without its
 * ANTHROPIC_BASE_URL. A Finder launch lost them all (#5591).
 */
const CLAUDE_CREDENTIAL_ENV_NAMES = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN", "ANTHROPIC_BASE_URL"] as const;
/** The proxy family in both spellings tools read (curl reads only the lowercase http_proxy) (#5613). */
const PROXY_ENV_NAMES = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "all_proxy", "no_proxy"] as const;
export const LOGIN_SHELL_ENV_NAMES = [
  "PATH",
  "ANDROID_HOME",
  "ANDROID_SDK_ROOT",
  "DBUS_SESSION_BUS_ADDRESS",
  "DISPLAY",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "SSH_AUTH_SOCK",
  "HOMEBREW_PREFIX",
  "HOMEBREW_CELLAR",
  "HOMEBREW_REPOSITORY",
  "XDG_CONFIG_HOME",
  "XDG_CURRENT_DESKTOP",
  "XDG_DATA_HOME",
  "XDG_RUNTIME_DIR",
  "XDG_SESSION_DESKTOP",
  "XDG_SESSION_TYPE",
  "WAYLAND_DISPLAY",
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "NODE_EXTRA_CA_CERTS",
  "CODEX_CA_CERTIFICATE",
  "REQUESTS_CA_BUNDLE",
  "OTEL_SDK_DISABLED",
  "__MISE_DIFF",
  "JAVA_HOME",
  "PNPM_HOME",
  ...CLAUDE_CREDENTIAL_ENV_NAMES,
  ...PROXY_ENV_NAMES,
] as const;
const SHELL_PREFERRED_ENV_NAMES = [
  "DBUS_SESSION_BUS_ADDRESS",
  "XDG_CURRENT_DESKTOP",
  "XDG_SESSION_DESKTOP",
  "XDG_SESSION_TYPE",
  // Forward mise's PATH delta too, or mise x can rebuild PATH into a recursive same-named wrapper.
  "__MISE_DIFF",
] as const;
const FILL_IF_MISSING_ENV_NAMES = [
  "DISPLAY",
  "HOMEBREW_PREFIX",
  "HOMEBREW_CELLAR",
  "HOMEBREW_REPOSITORY",
  "XDG_CONFIG_HOME",
  "XDG_DATA_HOME",
  "XDG_RUNTIME_DIR",
  "WAYLAND_DISPLAY",
  // Shell CA settings are required by Node/OpenSSL builds without bundled roots for registry TLS.
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "NODE_EXTRA_CA_CERTS",
  // Codex reads its own CA variable; Python tools read REQUESTS_CA_BUNDLE (#5613).
  "CODEX_CA_CERTIFICATE",
  "REQUESTS_CA_BUNDLE",
  "JAVA_HOME",
  "PNPM_HOME",
  "OTEL_SDK_DISABLED",
] as const;
/**
 * Each group comes from one place: the shell's values apply whole, and only when the launch environment (launchctl
 * setenv, a Terminal launch) sets none of the group, so a value set there on purpose is never mixed with or replaced
 * by the shell's.
 */
const SHELL_GROUP_ENV_NAMES: ReadonlyArray<ReadonlyArray<string>> = [CLAUDE_CREDENTIAL_ENV_NAMES, PROXY_ENV_NAMES];
/** Never written to the cache: credentials, and proxy URLs that can carry a user and password. It keeps their names only. */
const LIVE_ONLY_ENV_NAMES: ReadonlyArray<string> = [...CLAUDE_CREDENTIAL_ENV_NAMES, ...PROXY_ENV_NAMES];
/**
 * Warm cached launches without owed live-only settings never wait on the login shell (they wait
 * only for fast session CA recovery on macOS while discovery refreshes asynchronously in the
 * background). Cold uncached launches wait at most COLD_LAUNCH_SHELL_WAIT_MS so fast Finder
 * shells deliver PATH/credentials/proxies on first launch while slow/hung shells cannot stall boot
 * for 10 s. Cached launches that explicitly owe live-only credentials or proxies wait up to
 * LIVE_ANSWER_WAIT_MS on spawn (never on attach to an already-running host).
 */
export const COLD_LAUNCH_SHELL_WAIT_MS = 3_000;
export const LIVE_ANSWER_WAIT_MS = POSIX_LOGIN_SHELL_PROBE_TIMEOUT_MS;
const ANDROID_SDK_ENV_NAMES = ["ANDROID_HOME", "ANDROID_SDK_ROOT"] as const;
const LOCALE_ENV_NAMES = ["LANG", "LC_ALL", "LC_CTYPE"] as const;
const FALLBACK_LC_CTYPE = "en_US.UTF-8";
const LAUNCHCTL_TIMEOUT_MS = 2_000;

// The packaged node-options fuse unsets NODE_EXTRA_CA_CERTS before startup. Recover
// just this launchd setting for child processes, without restoring NODE_OPTIONS.
async function launchSessionCA(options: ShellEnvironmentOptions, inheritedEnv?: Env): Promise<string | undefined> {
  if (options.probes?.stopped) return undefined;
  if (options.platform === "linux") {
    return resolvePreservedLinuxExtraCaCerts(inheritedEnv ?? process.env);
  }
  if (options.platform !== "darwin") return undefined;
  const run = options.run ?? runCommandOutput;
  const output = await run("/bin/launchctl", ["getenv", "NODE_EXTRA_CA_CERTS"], {
    env: {},
    timeoutMs: LAUNCHCTL_TIMEOUT_MS,
    ...(options.probes ? { probes: options.probes } : {}),
  });
  const path = output.replace(/\r?\n$/, "");
  return path.startsWith("/") && !/[\0\r\n]/.test(path) ? path : undefined;
}

/** Every name the shell may set, cleared and re-applied on each refresh (v1 ShellEnvironmentPatch fields). */
const PATCH_ENV_NAMES: ReadonlyArray<string> = Array.from(new Set<string>([...LOGIN_SHELL_ENV_NAMES]));

type Env = NodeJS.ProcessEnv;

export type CommandRunner = (
  command: string,
  args: ReadonlyArray<string>,
  options: { readonly env: Env; readonly timeoutMs: number; readonly probes?: LiveShellProbes },
) => Promise<string>;

/**
 * v1 loginShellRetry LiveShellProbes, adapted: a probe process counts from its spawn until its exit
 * is observed (a killed shell stuck in the kernel never exits), so a retry starts only when every
 * earlier probe is known to be gone.
 */
/** True while any process is left in the group (EPERM still means alive). */
function probeGroupAlive(pgid: number): boolean {
  try {
    process.kill(-pgid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code === "EPERM";
  }
}

export class LiveShellProbes {
  /**
   * Live probes; pid is the probe's process group (probes are spawned detached). A probe stays here
   * after its shell exits while anything is left in its group (a child holding stdout, say), so
   * stop() can still kill it and a retry does not start beside it.
   */
  readonly #running = new Set<{ readonly pid: number | undefined; exited: boolean }>();
  #stopped = false;
  track(child: { readonly pid?: number | undefined; once(event: "exit", listener: () => void): unknown }): void {
    const token = { pid: child.pid, exited: false };
    this.#running.add(token);
    child.once("exit", () => {
      token.exited = true;
      this.#prune();
    });
  }
  get allGone(): boolean {
    this.#prune();
    return this.#running.size === 0;
  }
  /** Drops probes whose shell exited and whose group is empty. */
  #prune(): void {
    for (const token of this.#running) {
      if (token.exited && (token.pid === undefined || !probeGroupAlive(token.pid))) this.#running.delete(token);
    }
  }
  /** True after stop(): no further probe may start. */
  get stopped(): boolean {
    return this.#stopped;
  }
  /**
   * App quit ends discovery: no new probe starts, every live probe's group gets SIGKILL (the probe's
   * own deadline timer dies with the app), and we wait at most waitMs for their exits.
   */
  async stop(waitMs = 2_000): Promise<void> {
    this.#stopped = true;
    for (const { pid } of this.#running) {
      if (pid === undefined) continue;
      try {
        process.kill(-pid, "SIGKILL");
      } catch {
        // Already gone.
      }
    }
    const deadline = Date.now() + waitMs;
    while (!this.allGone && Date.now() < deadline) await new Promise((resolve) => setTimeout(resolve, 25));
  }
}

const trimmed = (value: string | undefined): string | undefined => {
  const t = value?.trim();
  return t ? t : undefined;
};

// Windows variable names ignore case, JS object keys do not: a copy of process.env there holds
// "Path", and writing "PATH" would add a second key whose winner depends on the reader (corpus
// env-path-vs-PATH-casing). On win32 these use the key env already has and leave one key per name
// Elsewhere they are plain.
function envKeys(env: Env, name: string, platform: NodeJS.Platform): string[] {
  if (platform !== "win32") return name in env ? [name] : [];
  const upper = name.toUpperCase();
  const keys = Object.keys(env).filter((key) => key.toUpperCase() === upper);
  // The exact spelling first, so it is the one read when two spellings are present.
  return keys.sort((a, b) => Number(b === name) - Number(a === name));
}

/** env's value for name (on Windows, under whatever casing it has). */
export function getEnv(env: Env, name: string, platform: NodeJS.Platform): string | undefined {
  const [key] = envKeys(env, name, platform);
  return key === undefined ? undefined : env[key];
}

/** Sets name, through the key env already uses; on Windows other spellings of it are removed. */
export function setEnv(env: Env, name: string, value: string, platform: NodeJS.Platform): void {
  const [key = name, ...others] = envKeys(env, name, platform);
  for (const other of others) delete env[other];
  env[key] = value;
}

/** Removes name, every spelling of it on Windows. */
export function deleteEnv(env: Env, name: string, platform: NodeJS.Platform): void {
  for (const key of envKeys(env, name, platform)) delete env[key];
}

/**
 * v1 runCommandOutput / readEnvironmentFromLoginShell: stdout of a zero exit, else "". Detached, so job
 * control on an inherited controlling TTY cannot stop the probe; on the deadline the whole group gets
 * SIGKILL (interactive shells can ignore SIGTERM, and a shell's children must not outlive the probe).
 */
export const runCommandOutput: CommandRunner = (command, args, options) =>
  new Promise((resolve) => {
    if (process.platform === "win32" || options.probes?.stopped === true) {
      resolve("");
      return;
    }
    let settled = false;
    const finish = (value: string) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(value);
    };
    let child: ReturnType<typeof spawn>;
    try {
      child = spawn(command, [...args], { windowsHide: true, env: options.env, detached: true, stdio: ["ignore", "pipe", "ignore"] });
    } catch {
      resolve("");
      return;
    }
    if (child.pid !== undefined) options.probes?.track(child);
    const chunks: Buffer[] = [];
    let size = 0;
    child.stdout?.on("data", (chunk: Buffer) => {
      size += chunk.length;
      if (size <= 4 * 1024 * 1024) chunks.push(chunk);
    });
    const timer = setTimeout(() => {
      try {
        if (child.pid !== undefined) process.kill(-child.pid, "SIGKILL");
      } catch {
        // Already gone.
      }
      // Wait briefly for the kernel to reap the killed probe so probes.allGone is true before trying a fallback shell.
      const reapTimer = setTimeout(() => finish(""), 500);
      reapTimer.unref?.();
      child.once("exit", () => {
        clearTimeout(reapTimer);
        finish("");
      });
    }, options.timeoutMs);
    child.once("error", () => finish(""));
    child.once("close", (code) => finish(code === 0 ? Buffer.concat(chunks).toString("utf8") : ""));
  });

export interface ShellEnvironmentOptions {
  readonly platform: NodeJS.Platform;
  readonly homeDirectory: string;
  readonly cacheFile: string;
  readonly log?: (line: string) => void;
  readonly run?: CommandRunner;
  readonly loginShellTimeoutMs?: number;
  /** v1 readUserLoginShell (os.userInfo().shell); injectable for tests. */
  readonly userShell?: string;
  /** Counts this environment's probe processes (set by DesktopShellEnvironment). */
  readonly probes?: LiveShellProbes;
}

/**
 * v1 installPosixEnvironment: applies the login shell's environment onto env (a copy of the inherited
 * one). Returns true when the person's own first-choice shell answered with a PATH.
 */
export async function installPosixEnvironment(env: Env, options: ShellEnvironmentOptions): Promise<boolean> {
  const run = options.run ?? runCommandOutput;
  const { platform } = options;
  const get = (name: string) => getEnv(env, name, platform);
  const set = (name: string, value: string) => setEnv(env, name, value, platform);
  const shellEnvironment: Partial<Record<string, string>> = {};
  const candidates = listLoginShellCandidates(platform, get("SHELL"), options.userShell);
  let answeredBy: string | undefined;
  for (const shell of candidates) {
    if (options.probes?.stopped === true) break;
    // A timed-out probe that has not exited (stuck after SIGKILL) must not overlap another login
    // shell; launchctl below only reads launchd state and still runs.
    if (options.probes !== undefined && !options.probes.allGone) {
      options.log?.(`shell environment: an earlier login shell has not exited; not trying ${shell}`);
      break;
    }
    const output = await run(shell, ["-ilc", buildEnvironmentCaptureCommand(shell, LOGIN_SHELL_ENV_NAMES)], {
      env,
      timeoutMs: options.loginShellTimeoutMs ?? POSIX_LOGIN_SHELL_PROBE_TIMEOUT_MS,
      ...(options.probes ? { probes: options.probes } : {}),
    });
    if (output === "") options.log?.(`shell environment: login shell ${shell} gave no answer`);
    Object.assign(shellEnvironment, extractEnvironmentValues(output, LOGIN_SHELL_ENV_NAMES));
    if (shellEnvironment.PATH) {
      answeredBy = shell;
      break;
    }
  }

  let launchctlPath: string | undefined;
  if (platform === "darwin" && !shellEnvironment.PATH && options.probes?.stopped !== true) {
    const value = (await run("/bin/launchctl", ["getenv", "PATH"], {
      env,
      timeoutMs: LAUNCHCTL_TIMEOUT_MS,
      ...(options.probes ? { probes: options.probes } : {}),
    })).replace(
      /\r?\n$/,
      "",
    );
    launchctlPath = value.length > 0 ? value : undefined;
  }
  const mergedPath = [shellEnvironment.PATH || launchctlPath, get("PATH") || undefined].reduce<string | undefined>(
    (merged, value) => mergePathValues(merged, value, platform),
    undefined,
  );
  if (mergedPath !== undefined) set("PATH", mergedPath);
  if (!get("SSH_AUTH_SOCK") && shellEnvironment.SSH_AUTH_SOCK) set("SSH_AUTH_SOCK", shellEnvironment.SSH_AUTH_SOCK);
  for (const name of SHELL_PREFERRED_ENV_NAMES) {
    const value = shellEnvironment[name];
    if (value) set(name, value);
  }
  for (const name of FILL_IF_MISSING_ENV_NAMES) {
    const value = shellEnvironment[name];
    if (!get(name) && value) set(name, value);
  }
  for (const group of SHELL_GROUP_ENV_NAMES) {
    if (group.some((name) => trimmed(get(name)) !== undefined)) continue;
    for (const name of group) {
      const value = shellEnvironment[name];
      if (value !== undefined && trimmed(value) !== undefined) set(name, value);
    }
  }
  if (ANDROID_SDK_ENV_NAMES.every((name) => trimmed(get(name)) === undefined)) {
    for (const name of ANDROID_SDK_ENV_NAMES) {
      const value = trimmed(shellEnvironment[name]);
      if (value !== undefined) set(name, value);
    }
  }
  // Hydrate locale variables together; inherited LC_ALL can override LANG or LC_CTYPE.
  if (platform === "darwin" && LOCALE_ENV_NAMES.every((name) => trimmed(get(name)) === undefined)) {
    for (const name of LOCALE_ENV_NAMES) {
      const value = trimmed(shellEnvironment[name]);
      if (value !== undefined) set(name, value);
    }
    // launchd lacks locale; UTF-8 LC_CTYPE fixes pbcopy's MacRoman decoding without changing C formatting or collation.
    if (LOCALE_ENV_NAMES.every((name) => trimmed(get(name)) === undefined)) set("LC_CTYPE", FALLBACK_LC_CTYPE);
  }
  // A fallback shell's PATH is used but is not the person's, so discovery stays unfinished.
  return answeredBy === candidates[0] && Boolean(shellEnvironment.PATH);
}

/** Drops ephemeral per-shell symlink directories (such as fnm_multishells) that vanish once a login shell exits. */
function stripEphemeralCachedPathEntries(pathValue: string, platform: NodeJS.Platform): string {
  const sep = platform === "win32" ? ";" : ":";
  return pathValue
    .split(sep)
    .filter((entry) => entry.length > 0 && !/[\\/]fnm_multishells(?:[\\/]|$)/.test(entry))
    .join(sep);
}

/** v1 CACHED_ENV_NAMES: only these survive to the next launch; session values (SSH_AUTH_SOCK, locale,
 * display/XDG sockets) are never cached, they belong to the session that is running. Neither are LIVE_ONLY_ENV_NAMES. */
const CACHED_ENV_NAMES = [
  "PATH",
  "__MISE_DIFF",
  "HOMEBREW_PREFIX",
  "HOMEBREW_CELLAR",
  "HOMEBREW_REPOSITORY",
  "JAVA_HOME",
  "PNPM_HOME",
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "NODE_EXTRA_CA_CERTS",
  "CODEX_CA_CERTIFICATE",
  "REQUESTS_CA_BUNDLE",
] as const;
const MAX_CACHE_BYTES = 1024 * 1024;

/**
 * v1 ShellEnvironmentCache decode: version 1, string key, an object of string values; anything else is a miss.
 * shellOnly (GOAT 2) names the LIVE_ONLY_ENV_NAMES the shell exported; a cache written before it has none (undefined).
 */
function decodeCache(
  text: string,
): { key: string; environment: Record<string, string>; shellOnly: ReadonlyArray<string> | undefined } | undefined {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return undefined;
  }
  if (typeof value !== "object" || value === null) return undefined;
  const { version, key, environment, shellOnly } = value as Record<string, unknown>;
  if (version !== 1 || typeof key !== "string") return undefined;
  if (typeof environment !== "object" || environment === null || Array.isArray(environment)) return undefined;
  const entries = Object.entries(environment as Record<string, unknown>);
  if (!entries.every(([, entry]) => typeof entry === "string")) return undefined;
  if (shellOnly !== undefined && (!Array.isArray(shellOnly) || !shellOnly.every((name) => typeof name === "string"))) return undefined;
  return { key, environment: Object.fromEntries(entries) as Record<string, string>, shellOnly: shellOnly as ReadonlyArray<string> | undefined };
}

/**
 * v1 loginShellRetry discoverWithRetries: one discovery, then a fixed number of further ones with
 * growing gaps until one succeeds. A further one starts only when every earlier probe process is
 * known to have exited; otherwise the retries end there. POSIX only.
 */
export async function discoverWithRetries(
  discover: () => Promise<boolean>,
  platform: NodeJS.Platform,
  earlierProbesGone: () => boolean,
  options: {
    readonly delays?: ReadonlyArray<number>;
    readonly sleep?: (ms: number) => Promise<void>;
    readonly log?: (line: string) => void;
  } = {},
): Promise<boolean> {
  const sleep =
    options.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms).unref?.()));
  if (await discover()) return true;
  if (platform !== "darwin" && platform !== "linux") return false;
  for (const delay of options.delays ?? LOGIN_SHELL_RETRY_DELAYS_MS) {
    await sleep(delay);
    if (!earlierProbesGone()) {
      options.log?.("shell environment: a login shell probe is not known to have exited; no further probes");
      return false;
    }
    if (await discover()) return true;
  }
  options.log?.("shell environment: the login shell never answered with a PATH; no further probes");
  return false;
}

/**
 * The host's environment from the person's login shell (v1 DesktopShellEnvironment, adapted).
 * target is the object the host is spawned with: installCached() fills it from the last answer at
 * once; refresh() asks the login shell and rewrites the shell-owned names in place, so the next host
 * start (crash restart included) gets the fresh values; a good answer is cached for the next launch.
 */
export class DesktopShellEnvironment {
  readonly #options: ShellEnvironmentOptions;
  readonly #inherited: Env;
  readonly #key: string;
  /** v1 `latest`: a snapshot (cached or answered) is in target; a failed refresh must not replace it. */
  #hasSnapshot = false;
  /** Set by installCached: the cached answer lacks values the login shell exports that are never cached. */
  #needsLiveAnswer = false;

  #firstAnswer: Promise<unknown> = Promise.resolve();
  #sessionCAReady: Promise<void> = Promise.resolve();
  #resolveSessionCA: (() => void) | null = null;

  readonly #probes = new LiveShellProbes();

  constructor(inherited: Env, options: ShellEnvironmentOptions) {
    this.#options = { ...options, probes: options.probes ?? this.#probes };
    this.#inherited = { ...inherited };
    // The login shell probe, every published env and the cache start without an SSH session.
    dropSshSessionEnvironment(this.#inherited, options.platform);
    this.#key = JSON.stringify([options.platform, options.homeDirectory, inherited.SHELL ?? "", inherited.ZDOTDIR ?? ""]);
  }

  /** Applies the cached answer to target; false when there is none (or it is invalid) for this platform/home/shell. */
  installCached(target: Env): boolean {
    // v1 installIntoProcess: the host's first checks get the well-known folders (and UTF-8 LC_CTYPE on macOS) even before any answer.
    const ambient: Env = { ...this.#inherited };
    if (this.#options.platform === "darwin" && LOCALE_ENV_NAMES.every((name) => trimmed(getEnv(ambient, name, "darwin")) === undefined)) {
      setEnv(ambient, "LC_CTYPE", FALLBACK_LC_CTYPE, "darwin");
    }
    this.#publish(target, ambient);
    let text: string;
    try {
      if (statSync(this.#options.cacheFile).size > MAX_CACHE_BYTES) return false;
      text = readFileSync(this.#options.cacheFile, "utf8");
    } catch {
      return false;
    }
    const cache = decodeCache(text);
    if (cache === undefined || cache.key !== this.#key) return false;
    // Only a good answer (a PATH) is ever cached; one without a PATH cannot stand in for discovery.
    if (trimmed(cache.environment.PATH) === undefined) return false;
    const cached: Record<string, string> = {};
    const { platform } = this.#options;
    // A cache from before shellOnly cannot say, so that launch waits for the shell once.
    const { shellOnly } = cache;
    this.#needsLiveAnswer =
      shellOnly === undefined ||
      SHELL_GROUP_ENV_NAMES.some(
        (group) =>
          group.some((name) => shellOnly.includes(name)) &&
          group.every((name) => trimmed(getEnv(this.#inherited, name, platform)) === undefined),
      );
    for (const name of CACHED_ENV_NAMES) {
      const value = cache.environment[name];
      // mise's metadata must describe the cached PATH entries restored alongside it.
      if (name !== "PATH" && name !== "__MISE_DIFF" && getEnv(this.#inherited, name, platform) !== undefined) continue;
      if (typeof value === "string") cached[name] = value;
    }
    const baseline: Env = { ...this.#inherited };
    if (platform === "darwin" && LOCALE_ENV_NAMES.every((name) => trimmed(getEnv(baseline, name, platform)) === undefined)) {
      setEnv(baseline, "LC_CTYPE", FALLBACK_LC_CTYPE, platform);
    }
    if (cached.PATH) {
      const cleanedCachedPath = stripEphemeralCachedPathEntries(cached.PATH, platform);
      cached.PATH = mergePathValues(cleanedCachedPath || undefined, getEnv(this.#inherited, "PATH", platform), platform) ?? cleanedCachedPath;
    }
    for (const [name, value] of Object.entries(cached)) setEnv(baseline, name, value, platform);
    this.#publish(target, baseline);
    this.#hasSnapshot = true;
    return true;
  }

  /** True after installCached when the login shell exported credentials or proxies last time and this launch lacks them. */
  get needsLiveAnswer(): boolean {
    return this.#needsLiveAnswer;
  }

  /**
   * What a host spawn waits for. Warm cached launches without owed live-only settings wait only for
   * fast launch-session CA recovery (never the login shell) while discovery refreshes asynchronously.
   * Uncached cold launches wait up to COLD_LAUNCH_SHELL_WAIT_MS; cached launches with owed live-only
   * credentials or proxies wait up to LIVE_ANSWER_WAIT_MS. Never awaited on attach to a live host.
   */
  hostStartReady(
    first: Promise<boolean>,
    cached: boolean,
    sleep: (ms: number) => Promise<void> = (ms) => new Promise<void>((resolve) => setTimeout(resolve, ms).unref?.()),
  ): Promise<unknown> {
    if (cached && !this.#needsLiveAnswer) return this.#sessionCAReady;
    const waitMs = cached ? LIVE_ANSWER_WAIT_MS : COLD_LAUNCH_SHELL_WAIT_MS;
    return Promise.all([this.#sessionCAReady, Promise.race([first, sleep(waitMs)])]);
  }

  /**
   * The first discovery and v1's bounded retries (30 s, 2 min, 10 min). first settles with the first
   * probe's result (what a waiting host start needs); a later success rewrites target, which the next
   * host start reads, and calls onLateAnswer so the shell can say a restart picks it up.
   */
  startDiscovery(
    target: Env,
    options: {
      readonly onLateAnswer?: () => void;
      readonly delays?: ReadonlyArray<number>;
      readonly sleep?: (ms: number) => Promise<void>;
    } = {},
  ): { readonly first: Promise<boolean>; readonly settled: Promise<boolean> } {
    let resolveFirst!: (answered: boolean) => void;
    const first = new Promise<boolean>((resolve) => (resolveFirst = resolve));
    this.#sessionCAReady = new Promise<void>((resolve) => (this.#resolveSessionCA = resolve));
    this.#firstAnswer = Promise.race([first, new Promise<void>((resolve) => setTimeout(resolve, LIVE_ANSWER_WAIT_MS).unref?.())]);
    let attempts = 0;
    const discover = async () => {
      let answered = false;
      try {
        answered = await this.refresh(target);
      } catch (error) {
        this.#options.log?.(`shell environment: ${String(error)}`);
      } finally {
        this.#resolveSessionCA?.();
        this.#resolveSessionCA = null;
      }
      attempts += 1;
      if (attempts === 1) resolveFirst(answered);
      else if (answered) options.onLateAnswer?.();
      return answered;
    };
    const probes = this.#options.probes ?? this.#probes;
    const settled = discoverWithRetries(discover, this.#options.platform, () => probes.allGone && !probes.stopped, {
      ...(options.delays ? { delays: options.delays } : {}),
      ...(options.sleep ? { sleep: options.sleep } : {}),
      ...(this.#options.log ? { log: this.#options.log } : {}),
    });
    return { first, settled };
  }

  /**
   * Settles when the login shell first answered or failed to, at the latest LIVE_ANSWER_WAIT_MS after discovery started.
   * The proxy variables are never cached, so a request that needs them waits for this.
   */
  firstAnswer(): Promise<unknown> {
    return this.#firstAnswer;
  }

  /** App quit: ends discovery and kills any login shell still probing (bounded wait). */
  stop(waitMs?: number): Promise<void> {
    return (this.#options.probes ?? this.#probes).stop(waitMs);
  }

  /** Asks the login shell; true when the person's own shell answered with a PATH. */
  async refresh(target: Env): Promise<boolean> {
    // From the inherited baseline, so values the shell no longer sets do not survive.
    const fresh: Env = { ...this.#inherited };
    let sessionCA: string | undefined;
    try {
      sessionCA = fresh.NODE_EXTRA_CA_CERTS === undefined ? await launchSessionCA(this.#options, fresh) : undefined;
      if (sessionCA !== undefined) {
        // A cached host start can proceed while the login shell is still running.
        target.NODE_EXTRA_CA_CERTS = sessionCA;
        fresh.NODE_EXTRA_CA_CERTS = sessionCA;
      }
    } finally {
      this.#resolveSessionCA?.();
      this.#resolveSessionCA = null;
    }
    const prepared = await installPosixEnvironment(fresh, this.#options);
    // v1: publish when the shell answered, or when nothing better is there yet; a failed probe never
    // replaces a cached answer (a later host restart would lose the person's CLI folders).
    if (prepared || !this.#hasSnapshot) {
      this.#publish(target, fresh);
      this.#hasSnapshot = true;
    } else {
      this.#options.log?.("shell environment: login shell did not answer; keeping the cached answer");
    }
    if (prepared) {
      const { platform } = this.#options;
      const environment: Record<string, string> = {};
      for (const name of CACHED_ENV_NAMES) {
        // Re-read session trust on each launch, even when the shell cache is warm.
        if (name === "NODE_EXTRA_CA_CERTS" && sessionCA !== undefined) continue;
        const value = getEnv(fresh, name, platform);
        if (value !== undefined) {
          environment[name] = name === "PATH" ? stripEphemeralCachedPathEntries(value, platform) : value;
        }
      }
      // Names only: the next launch learns it must wait for the shell, and never reads a credential or proxy from disk.
      const shellOnly = LIVE_ONLY_ENV_NAMES.filter(
        (name) => getEnv(fresh, name, platform) !== undefined && getEnv(this.#inherited, name, platform) === undefined,
      );
      try {
        mkdirSync(dirname(this.#options.cacheFile), { recursive: true });
        const temporary = `${this.#options.cacheFile}.tmp`;
        writeFileSync(temporary, JSON.stringify({ version: 1, key: this.#key, environment, shellOnly }), { mode: 0o600 });
        renameSync(temporary, this.#options.cacheFile);
      } catch (error) {
        this.#options.log?.(`shell environment: could not cache: ${String(error)}`);
      }
    }
    return prepared;
  }

  /**
   * Writes the shell-owned names of source into target (absent ones removed); PATH gets the
   * well-known CLI folders. On macOS the SSH session variables are removed from target too.
   */
  #publish(target: Env, source: Env): void {
    const { platform } = this.#options;
    dropSshSessionEnvironment(target, platform);
    for (const name of PATCH_ENV_NAMES) {
      const value = getEnv(source, name, platform);
      if (value === undefined) deleteEnv(target, name, platform);
      else setEnv(target, name, value, platform);
    }
    const path = appendWellKnownCliDirs(getEnv(target, "PATH", platform), platform, this.#options.homeDirectory, getEnv(target, "APPDATA", platform));
    if (path) setEnv(target, "PATH", path, platform);
  }
}
