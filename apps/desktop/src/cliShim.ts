/**
 * C-REPL: Safe inspection and symlink synchronization for `~/.local/bin/{goat2,goat2-host,goat2-pen,goat2-pen-rust}`.
 *
 * Never silently clobbers regular-file binaries or an active running service/standalone host.
 * Instead detects stale regular-file binaries and surfaces clear version-mismatch diagnostics.
 */
import { execFile, execFileSync } from "node:child_process";
import {
  closeSync,
  existsSync,
  lstatSync,
  mkdirSync,
  openSync,
  readlinkSync,
  realpathSync,
  renameSync,
  symlinkSync,
  unlinkSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";

import type { DesktopBuildChannel } from "./app/desktopChannel.ts";

// goat2-pen-rust: a Pen service goat2-host moved to Rust starts it through this link, which outlives a moved or replaced
// app; a bundle without it (Dev) links nothing.
export const CLI_SHIM_NAMES = ["goat2", "goat2-host", "goat2-pen", "goat2-pen-rust"] as const;
export type CliShimName = (typeof CLI_SHIM_NAMES)[number];

export type CliShimEntryStatus =
  | "missing"
  | "symlink_current"
  | "symlink_stale"
  | "stale_regular_file"
  | "regular_file_current"
  | "regular_file_unverified"
  | "non_regular_entry";

export interface CliShimEntryReport {
  readonly name: CliShimName;
  readonly shimPath: string;
  readonly bundledPath: string;
  readonly bundledExists: boolean;
  readonly status: CliShimEntryStatus;
  readonly isSymlink: boolean;
  readonly isRegularFile: boolean;
  readonly linkTarget: string | null;
  readonly resolvedTarget: string | null;
  readonly installedVersion: string | null;
  readonly expectedVersion: string | null;
  readonly versionMismatch: boolean;
  readonly guardedByRunningServiceHost: boolean;
  readonly diagnostic: string | null;
}

export interface CliShimReport {
  readonly localBinDir: string;
  readonly bundledBinDir: string;
  readonly entries: readonly CliShimEntryReport[];
  readonly diagnostics: readonly string[];
  readonly hasStaleRegularBinaries: boolean;
  readonly hasVersionMismatch: boolean;
  readonly runningServiceHostGuarded: boolean;
}

export type CliShimSyncAction =
  | "unchanged"
  | "linked"
  | "updated_symlink"
  | "skipped_missing_bundled"
  | "skipped_regular_file"
  | "skipped_running_service_host"
  | "skipped_non_regular_entry"
  | "skipped_other_channel"
  | "skipped_foreign_symlink"
  | "skipped_changed"
  | "skipped_not_linked"
  | "error";

export interface CliShimSyncEntryResult {
  readonly name: CliShimName;
  readonly action: CliShimSyncAction;
  readonly entry: CliShimEntryReport;
  readonly error?: string;
}

export interface CliShimSyncReport {
  readonly report: CliShimReport;
  readonly results: readonly CliShimSyncEntryResult[];
  readonly diagnostics: readonly string[];
  /** True when another GOAT 2 app held the sync lock, so this one changed nothing. */
  readonly busy?: boolean;
}

export interface CliShimInspectOptions {
  /** Directory containing the app's bundled CLI binaries (e.g. `<resourcesPath>/bin`). */
  readonly bundledBinDir: string;
  /** Override `~/.local/bin` (defaults to `join(homeDir ?? homedir(), ".local", "bin")`). */
  readonly localBinDir?: string;
  /** Override user home directory (defaults to `homedir()`). */
  readonly homeDir?: string;
  /** Platform override for testing (defaults to `process.platform`). */
  readonly platform?: NodeJS.Platform;
  /** Expected version of the bundled host/CLI binaries (`goat2-host version`). */
  readonly expectedVersion?: string | null;
  /** Per-binary expected version overrides when binaries report different versions. */
  readonly expectedVersions?: Partial<Record<CliShimName, string | null>>;
  /**
   * True when a service or standalone `goat2-host` outside the app bundle is currently running
   * (prevents touching `goat2-host` and annotates diagnostics).
   */
  readonly runningServiceHost?: boolean;
  /**
   * Executable path of the currently running `goat2-host`, if known (e.g. from host.json / process
   * inspection). When it resolves to `~/.local/bin/goat2-host`, guards that entry from clobbering.
   */
  readonly runningHostExecutable?: string | null;
  /** Custom version reader for deterministic tests. */
  readonly readVersion?: (binaryPath: string, name: CliShimName) => string | null;
}

export interface CliShimSyncOptions extends CliShimInspectOptions {
  /** When true, only inspects without creating or updating symlinks. */
  readonly dryRun?: boolean;
  /**
   * The channel of the app that syncs (desktopChannel.ts). With it, a stale symlink is replaced only when it dangles
   * or points into a GOAT 2 app of the same or a lower channel (Dev < Nightly < Release); a live link into a higher
   * channel's app or outside any GOAT 2 app (a hand build, another install) is left alone. Without it every stale
   * symlink is replaced.
   */
  readonly channel?: DesktopBuildChannel;
  /** The names this sync links (default all). The others are only inspected. */
  readonly linkNames?: readonly CliShimName[];
  /** Age after which a leftover sync lock is taken over (default 2 minutes). */
  readonly lockStaleMs?: number;
  /** Test hook: runs under the lock after inspection, just before an entry is written. */
  readonly beforeWrite?: (entry: CliShimEntryReport) => void;
}

const CHANNEL_RANK: Readonly<Record<DesktopBuildChannel, number>> = { dev: 0, nightly: 1, stable: 2 };
/** App bundle names per channel (desktopChannel.ts displayName + ".app"). */
const APP_BUNDLE_CHANNEL: Readonly<Record<string, DesktopBuildChannel>> = {
  "GOAT 2 (Dev).app": "dev",
  "GOAT 2 (Nightly).app": "nightly",
  "GOAT 2.app": "stable",
};

/** The channel of the GOAT 2 app bundle a path lies in, or null outside any GOAT 2 app. */
export function cliShimTargetChannel(targetPath: string): DesktopBuildChannel | null {
  for (const segment of targetPath.split(/[\\/]/)) {
    if (Object.hasOwn(APP_BUNDLE_CHANNEL, segment)) return APP_BUNDLE_CHANNEL[segment] ?? null;
  }
  return null;
}

/**
 * The channel of the unpacked Linux release a link's target lies in: <app>/resources/bin/goat2 with the app's program in
 * <app> (scripts/release/linux-desktop-launcher.ts). A folder that only looks like one gives null.
 */
function linuxTargetChannel(targetPath: string): DesktopBuildChannel | null {
  if (!targetPath.endsWith(LINUX_CLI_SUFFIX)) return null;
  const app = targetPath.slice(0, -LINUX_CLI_SUFFIX.length);
  if (existsSync(join(app, "goat2-desktop"))) return "stable";
  return existsSync(join(app, "goat2-desktop-nightly")) ? "nightly" : null;
}
const LINUX_CLI_SUFFIX = "/resources/bin/goat2";

/**
 * Whether another account on this computer could put a program of its own at a path in folder, now or once the folder is
 * gone (/tmp: anyone may make a deleted folder again). A link on the PATH must not lead there. A folder its group may
 * write to is fine only for the person's private group, which Linux gives the number of the account.
 */
export function othersCanReplace(folder: string, uid = process.getuid?.(), gid = process.getgid?.()): boolean {
  try {
    for (let path = realpathSync(folder); ; path = dirname(path)) {
      const stat = lstatSync(path);
      if ((stat.uid !== 0 && stat.uid !== uid) || (stat.mode & 0o002) !== 0) return true;
      if ((stat.mode & 0o020) !== 0 && stat.gid !== 0 && (stat.gid !== gid || gid !== uid)) return true;
      if (path === dirname(path)) return false;
    }
  } catch {
    return true;
  }
}

/** Why a channel-aware sync leaves a stale symlink alone, or null when it may replace it. */
function channelSkip(
  entry: CliShimEntryReport,
  channel: DesktopBuildChannel,
  platform: NodeJS.Platform,
): { readonly action: "skipped_other_channel" | "skipped_foreign_symlink"; readonly diagnostic: string } | null {
  if (entry.status !== "symlink_stale") return null;
  // A dangling link (its app was deleted or moved, or an older version folder is gone) is repaired by any channel.
  // On Linux only one that names a desktop app: any other may be a program on a drive that is not there now.
  const linux = platform === "linux";
  if (entry.resolvedTarget === null && !(linux && !entry.linkTarget?.endsWith(LINUX_CLI_SUFFIX))) return null;
  const target = entry.linkTarget === null ? (entry.resolvedTarget ?? "") : resolve(dirname(entry.shimPath), entry.linkTarget);
  const owner = linux
    ? linuxTargetChannel(entry.resolvedTarget ?? target)
    : (cliShimTargetChannel(target) ?? cliShimTargetChannel(entry.resolvedTarget ?? target));
  if (owner === null) {
    return {
      action: "skipped_foreign_symlink",
      diagnostic: `CLI symlink ${entry.shimPath} points to ${target}, outside any GOAT 2 app; GOAT 2 left it untouched.`,
    };
  }
  if (CHANNEL_RANK[owner] > CHANNEL_RANK[channel]) {
    return {
      action: "skipped_other_channel",
      diagnostic: `CLI symlink ${entry.shimPath} points to the ${owner} app; this ${channel} app left it untouched.`,
    };
  }
  return null;
}

function exeName(name: CliShimName, platform: NodeJS.Platform): string {
  return platform === "win32" ? `${name}.exe` : name;
}

function safeRealpath(targetPath: string): string | null {
  try {
    return realpathSync(targetPath);
  } catch {
    return null;
  }
}

function pathsMatch(a: string | null, b: string | null): boolean {
  if (!a || !b) return false;
  const ra = safeRealpath(a) ?? resolve(a);
  const rb = safeRealpath(b) ?? resolve(b);
  return ra === rb;
}

/** Parses JSON `{ "version": "..." }` or a single-line version string from CLI output. */
export function parseCliVersionOutput(stdout: string): string | null {
  const trimmed = stdout.trim();
  if (!trimmed) return null;
  if (trimmed.startsWith("{")) {
    try {
      const parsed = JSON.parse(trimmed) as { version?: unknown };
      if (typeof parsed.version === "string" && parsed.version.trim()) {
        return parsed.version.trim();
      }
    } catch {
      // Fall through to plain-text parsing.
    }
  }
  const firstLine = trimmed.split(/\r?\n/, 1)[0]?.trim() ?? "";
  if (!firstLine) return null;
  const semverMatch = firstLine.match(/\b(\d+\.\d+\.\d+(?:[-+][^\s]+)?)\b/);
  return semverMatch?.[1] ?? firstLine.slice(0, 120);
}

/** Default bounded version probe (`<bin> version`, falling back to `<bin> --version`). */
export function readCliBinaryVersion(binaryPath: string, _name?: CliShimName): string | null {
  for (const args of [["version"], ["--version"]]) {
    try {
      const out = execFileSync(binaryPath, args, {
        encoding: "utf8",
        timeout: 2_000,
        windowsHide: true,
        stdio: ["ignore", "pipe", "ignore"],
      });
      const parsed = parseCliVersionOutput(out);
      if (parsed) return parsed;
    } catch {
      // Try next flag or give up cleanly.
    }
  }
  return null;
}

/** [readCliBinaryVersion] as a child the event loop does not wait on (same flags, timeout and parsing). */
export async function readCliBinaryVersionAsync(binaryPath: string): Promise<string | null> {
  for (const args of [["version"], ["--version"]]) {
    const out = await new Promise<string | null>((done) => {
      const child = execFile(
        binaryPath,
        args,
        { encoding: "utf8", timeout: 2_000, windowsHide: true },
        (error, stdout) => done(error ? null : stdout),
      );
      // As the synchronous probe's ignored stdin: a shim that reads stdin sees EOF instead of waiting for its timeout.
      child.stdin?.end();
    });
    const parsed = out === null ? null : parseCliVersionOutput(out);
    if (parsed) return parsed;
  }
  return null;
}

/**
 * The versions of the regular-file shims in `localBinDir`, read side by side in the background. Only a regular file
 * is ever asked for its version (inspectCliShims), and one is never replaced, so a version read a moment before the
 * locked sync only decides a diagnostic.
 */
async function prefetchRegularShimVersions(localBinDir: string, platform: NodeJS.Platform): Promise<Map<string, string | null>> {
  const paths = CLI_SHIM_NAMES.map((name) => join(localBinDir, exeName(name, platform))).filter((shimPath) => {
    try {
      return lstatSync(shimPath).isFile();
    } catch {
      return false;
    }
  });
  const versions = await Promise.all(paths.map((shimPath) => readCliBinaryVersionAsync(shimPath)));
  return new Map(paths.map((shimPath, index) => [shimPath, versions[index] ?? null]));
}

function formatRegularFileMismatchDiagnostic(args: {
  readonly name: CliShimName;
  readonly shimPath: string;
  readonly installedVersion: string | null;
  readonly expectedVersion: string | null;
  readonly guardedByRunningServiceHost: boolean;
}): string {
  const found = args.installedVersion ?? "unknown";
  const expected = args.expectedVersion ?? "unknown";
  const guardNote = args.guardedByRunningServiceHost
    ? " A running service/standalone host is active here, so GOAT 2 left it untouched."
    : " GOAT 2 will not silently overwrite a regular file in ~/.local/bin.";
  const actionHint =
    args.name === "goat2-host"
      ? ` Stop the standalone/service host (or run \`goat2-host stop\`) and update or remove ${args.shimPath} so GOAT 2's bundled host is used.`
      : ` Remove or replace ${args.shimPath} with a symlink to the bundled binary to resolve the mismatch.`;
  return `Stale regular-file binary at ${args.shimPath} (${args.name} version ${found} != bundled ${expected}).${guardNote}${actionHint}`;
}

/**
 * Inspects `~/.local/bin/{goat2,goat2-host,goat2-pen,goat2-pen-rust}` without mutating disk.
 * Detects stale regular-file binaries, version mismatches, and running-service-host guards.
 */
export function inspectCliShims(options: CliShimInspectOptions): CliShimReport {
  const platform = options.platform ?? process.platform;
  const home = options.homeDir ?? homedir();
  const localBinDir = options.localBinDir ?? join(home, ".local", "bin");
  const readVersion = options.readVersion ?? readCliBinaryVersion;
  const entries: CliShimEntryReport[] = [];
  const diagnostics: string[] = [];

  for (const name of CLI_SHIM_NAMES) {
    const file = exeName(name, platform);
    const shimPath = join(localBinDir, file);
    const bundledPath = join(options.bundledBinDir, file);
    const bundledExists = existsSync(bundledPath);
    const expectedVersion =
      options.expectedVersions && Object.prototype.hasOwnProperty.call(options.expectedVersions, name)
        ? (options.expectedVersions[name] ?? null)
        : (options.expectedVersion ?? null);

    let stat: ReturnType<typeof lstatSync> | null = null;
    try {
      stat = lstatSync(shimPath);
    } catch {
      stat = null;
    }

    const guardedByRunningServiceHost =
      name === "goat2-host" &&
      (options.runningServiceHost === true ||
        (Boolean(options.runningHostExecutable) && pathsMatch(options.runningHostExecutable ?? null, shimPath)));

    if (!stat) {
      entries.push({
        name,
        shimPath,
        bundledPath,
        bundledExists,
        status: "missing",
        isSymlink: false,
        isRegularFile: false,
        linkTarget: null,
        resolvedTarget: null,
        installedVersion: null,
        expectedVersion,
        versionMismatch: false,
        guardedByRunningServiceHost,
        diagnostic: null,
      });
      continue;
    }

    if (stat.isSymbolicLink()) {
      let linkTarget: string | null = null;
      try {
        linkTarget = readlinkSync(shimPath);
      } catch {
        linkTarget = null;
      }
      const resolvedTarget = safeRealpath(shimPath);
      const pointsToBundled = bundledExists && pathsMatch(resolvedTarget, bundledPath);
      const status: CliShimEntryStatus = pointsToBundled ? "symlink_current" : "symlink_stale";
      let diagnostic: string | null = null;
      if (status === "symlink_stale") {
        diagnostic = guardedByRunningServiceHost
          ? `CLI symlink ${shimPath} points to ${linkTarget ?? "unknown"} instead of ${bundledPath}, but a running service/standalone host guards it so GOAT 2 left it untouched.`
          : `CLI symlink ${shimPath} points to ${linkTarget ?? "unknown"} instead of bundled ${bundledPath}.`;
        diagnostics.push(diagnostic);
      }
      entries.push({
        name,
        shimPath,
        bundledPath,
        bundledExists,
        status,
        isSymlink: true,
        isRegularFile: false,
        linkTarget,
        resolvedTarget,
        installedVersion: null,
        expectedVersion,
        versionMismatch: false,
        guardedByRunningServiceHost,
        diagnostic,
      });
      continue;
    }

    if (stat.isFile()) {
      const installedVersion = readVersion(shimPath, name);
      const versionMismatch = expectedVersion !== null && installedVersion !== expectedVersion;
      const status: CliShimEntryStatus =
        expectedVersion === null
          ? "regular_file_unverified"
          : versionMismatch
            ? "stale_regular_file"
            : "regular_file_current";
      let diagnostic: string | null = null;
      if (status === "stale_regular_file") {
        diagnostic = formatRegularFileMismatchDiagnostic({
          name,
          shimPath,
          installedVersion,
          expectedVersion,
          guardedByRunningServiceHost,
        });
        diagnostics.push(diagnostic);
      } else if (guardedByRunningServiceHost && status === "regular_file_unverified") {
        diagnostic = `Regular-file binary at ${shimPath} is currently running as a standalone/service host (version ${installedVersion ?? "unknown"}); GOAT 2 left it untouched.`;
        diagnostics.push(diagnostic);
      }
      entries.push({
        name,
        shimPath,
        bundledPath,
        bundledExists,
        status,
        isSymlink: false,
        isRegularFile: true,
        linkTarget: null,
        resolvedTarget: safeRealpath(shimPath),
        installedVersion,
        expectedVersion,
        versionMismatch,
        guardedByRunningServiceHost,
        diagnostic,
      });
      continue;
    }

    const diagnostic = `Non-regular entry at ${shimPath} prevents CLI shim installation; GOAT 2 left it untouched.`;
    diagnostics.push(diagnostic);
    entries.push({
      name,
      shimPath,
      bundledPath,
      bundledExists,
      status: "non_regular_entry",
      isSymlink: false,
      isRegularFile: false,
      linkTarget: null,
      resolvedTarget: null,
      installedVersion: null,
      expectedVersion,
      versionMismatch: false,
      guardedByRunningServiceHost,
      diagnostic,
    });
  }

  return {
    localBinDir,
    bundledBinDir: options.bundledBinDir,
    entries,
    diagnostics,
    hasStaleRegularBinaries: entries.some((entry) => entry.status === "stale_regular_file"),
    hasVersionMismatch: entries.some((entry) => entry.versionMismatch),
    runningServiceHostGuarded: entries.some((entry) => entry.guardedByRunningServiceHost),
  };
}

/**
 * Safely synchronizes symlink shims in `~/.local/bin/{goat2,goat2-host,goat2-pen,goat2-pen-rust}`.
 *
 * Hard safety invariants:
 * - NEVER overwrites or deletes a regular-file binary in `~/.local/bin` (surfaces diagnostic).
 * - NEVER replaces `goat2-host` while a running service/standalone host guards it.
 * - Holds a lock file in the bin folder from inspection to the last write, so GOAT 2 apps never sync at once.
 * - Creates a missing link without replacing anything that appeared since inspection, and replaces a stale link
 *   (temporary symlink + rename) only while it still points where inspection saw it.
 */
export function syncCliShims(options: CliShimSyncOptions): CliShimSyncReport {
  if (options.dryRun) return syncCliShimsLocked(options);
  // Every GOAT 2 app that syncs holds this lock from inspection to its last write, so two channels starting together
  // never act on each other's stale view (Dev could otherwise replace a link Release had just made).
  const localBinDir = options.localBinDir ?? join(options.homeDir ?? homedir(), ".local", "bin");
  const lock = acquireCliShimLock(localBinDir, options.lockStaleMs ?? CLI_SHIM_LOCK_STALE_MS);
  if (lock.kind !== "held") {
    const report = inspectCliShims(options);
    const diagnostic =
      lock.kind === "busy"
        ? `Another GOAT 2 app is updating the CLI links in ${localBinDir}; this one left them alone.`
        : `Could not lock ${localBinDir} to update the CLI links: ${lock.message}`;
    return { report, results: [], diagnostics: [...report.diagnostics, diagnostic], busy: lock.kind === "busy" };
  }
  try {
    return syncCliShimsLocked(options);
  } finally {
    try {
      unlinkSync(lock.path);
    } catch {
      // Already gone: nothing to release.
    }
  }
}

/** A lock older than this was left by an app that crashed mid-sync; a sync takes well under a second. */
const CLI_SHIM_LOCK_STALE_MS = 120_000;
export const CLI_SHIM_LOCK_NAME = ".goat2-cli-shims.lock";

type CliShimLock =
  | { readonly kind: "held"; readonly path: string }
  | { readonly kind: "busy" }
  | { readonly kind: "error"; readonly message: string };

function acquireCliShimLock(localBinDir: string, staleMs: number): CliShimLock {
  const path = join(localBinDir, CLI_SHIM_LOCK_NAME);
  try {
    mkdirSync(localBinDir, { recursive: true });
  } catch (error) {
    return { kind: "error", message: error instanceof Error ? error.message : String(error) };
  }
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      // O_CREAT | O_EXCL: exactly one app creates it.
      closeSync(openSync(path, "wx"));
      return { kind: "held", path };
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EEXIST") {
        return { kind: "error", message: error instanceof Error ? error.message : String(error) };
      }
    }
    let ageMs: number;
    try {
      ageMs = Date.now() - lstatSync(path).mtimeMs;
    } catch {
      continue; // Released in between: try again.
    }
    if (ageMs < staleMs) return { kind: "busy" };
    try {
      unlinkSync(path);
    } catch {
      // Another app removed the stale lock first; the retry decides.
    }
  }
  return { kind: "busy" };
}

/** The destination is still what inspection saw: missing, or a symlink with the same text. */
function destinationUnchanged(entry: CliShimEntryReport): boolean {
  let stat: ReturnType<typeof lstatSync>;
  try {
    stat = lstatSync(entry.shimPath);
  } catch {
    return entry.status === "missing";
  }
  if (entry.status !== "symlink_stale" || !stat.isSymbolicLink() || entry.linkTarget === null) return false;
  try {
    return readlinkSync(entry.shimPath) === entry.linkTarget;
  } catch {
    return false;
  }
}

/**
 * Writes one link under the lock. A missing destination is created without replacing anything that appeared since
 * inspection (symlink fails with EEXIST); a stale link is replaced only while it still has the text inspection read.
 */
function writeCliShim(entry: CliShimEntryReport): "linked" | "updated_symlink" | "skipped_changed" {
  if (!destinationUnchanged(entry)) return "skipped_changed";
  if (entry.status === "missing") {
    try {
      symlinkSync(entry.bundledPath, entry.shimPath);
      return "linked";
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "EEXIST") return "skipped_changed";
      throw error;
    }
  }
  const tempLink = `${entry.shimPath}.goat2-tmp-${process.pid}-${Date.now()}`;
  symlinkSync(entry.bundledPath, tempLink);
  try {
    if (!destinationUnchanged(entry)) {
      unlinkSync(tempLink);
      return "skipped_changed";
    }
    renameSync(tempLink, entry.shimPath);
    return "updated_symlink";
  } catch (error) {
    try {
      unlinkSync(tempLink);
    } catch {
      // The rename consumed it, or the cleanup above already ran.
    }
    throw error;
  }
}

function syncCliShimsLocked(options: CliShimSyncOptions): CliShimSyncReport {
  const report = inspectCliShims(options);
  const results: CliShimSyncEntryResult[] = [];
  const diagnostics = [...report.diagnostics];

  for (const entry of report.entries) {
    if (entry.status === "symlink_current") {
      results.push({ name: entry.name, action: "unchanged", entry });
      continue;
    }
    if (options.linkNames !== undefined && !options.linkNames.includes(entry.name)) {
      results.push({ name: entry.name, action: "skipped_not_linked", entry });
      continue;
    }
    if (entry.guardedByRunningServiceHost) {
      results.push({ name: entry.name, action: "skipped_running_service_host", entry });
      continue;
    }
    if (entry.isRegularFile) {
      results.push({ name: entry.name, action: "skipped_regular_file", entry });
      continue;
    }
    if (entry.status === "non_regular_entry") {
      results.push({ name: entry.name, action: "skipped_non_regular_entry", entry });
      continue;
    }
    const skip = options.channel === undefined ? null : channelSkip(entry, options.channel, options.platform ?? process.platform);
    if (skip !== null) {
      diagnostics.push(skip.diagnostic);
      results.push({ name: entry.name, action: skip.action, entry });
      continue;
    }
    if (!entry.bundledExists) {
      results.push({ name: entry.name, action: "skipped_missing_bundled", entry });
      continue;
    }
    if (options.dryRun) {
      results.push({
        name: entry.name,
        action: entry.status === "symlink_stale" ? "updated_symlink" : "linked",
        entry,
      });
      continue;
    }

    try {
      options.beforeWrite?.(entry);
      const action = writeCliShim(entry);
      if (action === "skipped_changed") {
        diagnostics.push(`CLI shim ${entry.shimPath} changed while GOAT 2 was updating it; GOAT 2 left it untouched.`);
      }
      results.push({ name: entry.name, action, entry });
    } catch (error) {
      const msg = error instanceof Error ? error.message : String(error);
      diagnostics.push(`Failed to sync CLI shim ${entry.shimPath}: ${msg}`);
      results.push({ name: entry.name, action: "error", entry, error: msg });
    }
  }

  return { report, results, diagnostics };
}

export interface CliShimStartupOptions {
  /** app.isPackaged: an unpackaged (developer) run never touches ~/.local/bin. */
  readonly packaged: boolean;
  readonly platform: NodeJS.Platform;
  readonly channel: DesktopBuildChannel;
  /** process.resourcesPath of the running app; its bin/ holds the bundled binaries. */
  readonly resourcesPath: string;
  readonly homeDir: string;
  readonly expectedVersion: string | null;
  /** A function is read when the sync runs, after the background version reads (a service host may attach meanwhile). */
  readonly runningServiceHost: boolean | (() => boolean);
  readonly log: (line: string) => void;
  readonly readVersion?: (binaryPath: string, name: CliShimName) => string | null;
  /** Test hook for othersCanReplace: a test's folders lie in /tmp. */
  readonly othersCanReplace?: (folder: string) => boolean;
}

export type CliShimStartupOutcome = "skipped" | "inspected" | "synced";

/** Whether goat2 may be linked to this Linux copy; says why not when another account could replace it. */
function linuxReleaseFolder(options: CliShimStartupOptions): boolean {
  const app = dirname(options.resourcesPath);
  // An AppImage is mounted in a new folder at every start.
  if (app.includes("/.mount_") || linuxTargetChannel(app + LINUX_CLI_SUFFIX) === null) return false;
  if (!(options.othersCanReplace ?? othersCanReplace)(join(options.resourcesPath, "bin"))) return true;
  options.log(`cli-shim: goat2 was not linked, because other accounts on this computer can write to its folder or one above it: ${app}`);
  return false;
}

/**
 * Once per app run, after the host is ready: on macOS a packaged app points ~/.local/bin/{goat2,goat2-host,goat2-pen,goat2-pen-rust}
 * at its own bundled binaries (so an upgrade from GOAT 2 (Dev) to GOAT 2 (Nightly) moves the CLI along), under the
 * channel rule of syncCliShims and its regular-file and running-host guards. A copy running from App Translocation is
 * only inspected, since that path vanishes. On Linux an unpacked release folder links goat2 alone: goat2-host or goat2-pen
 * on the PATH would look like an installed server to a computer that connects (goat2-host-service ssh/host_prepare). Any
 * other Linux copy, or one another account could replace, only reports. On Windows setup puts goat2 on the PATH
 * (scripts/release/windows-nsis-path.ts), so Windows and unpackaged runs do nothing.
 * Without a `readVersion` the regular-file shims' versions are read first as background children (P4-A: the sync runs
 * in Electron's main process, and `version` may take 2 s per flag), so the sync itself starts no child.
 */
export async function syncCliShimsAtStartup(options: CliShimStartupOptions): Promise<CliShimStartupOutcome> {
  if (!options.packaged || options.platform === "win32") return "skipped";
  let readVersion = options.readVersion;
  if (!readVersion) {
    const versions = await prefetchRegularShimVersions(join(options.homeDir, ".local", "bin"), options.platform);
    readVersion = (binaryPath) => versions.get(binaryPath) ?? null;
  }
  const runningServiceHost =
    typeof options.runningServiceHost === "function" ? options.runningServiceHost() : options.runningServiceHost;
  const base: CliShimInspectOptions = {
    bundledBinDir: join(options.resourcesPath, "bin"),
    homeDir: options.homeDir,
    platform: options.platform,
    expectedVersion: options.expectedVersion,
    runningServiceHost,
    readVersion,
  };
  const linux = options.platform === "linux";
  const linkable = linux
    ? linuxReleaseFolder(options)
    : options.platform === "darwin" && !options.resourcesPath.includes("/AppTranslocation/");
  if (!linkable) {
    for (const diagnostic of inspectCliShims(base).diagnostics) options.log(`cli-shim: ${diagnostic}`);
    return "inspected";
  }
  const sync = syncCliShims({ ...base, channel: options.channel, ...(linux ? { linkNames: ["goat2"] as const } : {}) });
  for (const result of sync.results) {
    if (result.action === "linked" || result.action === "updated_symlink") {
      const was = result.entry.linkTarget === null ? "" : ` (was ${result.entry.linkTarget})`;
      options.log(`cli-shim: ${result.action} ${result.entry.shimPath} -> ${result.entry.bundledPath}${was}`);
    }
  }
  // Diagnostics of entries it just repaired no longer hold.
  const repaired = new Set(
    sync.results
      .filter((result) => result.action === "linked" || result.action === "updated_symlink")
      .map((result) => result.entry.diagnostic),
  );
  for (const diagnostic of sync.diagnostics) {
    if (!repaired.has(diagnostic)) options.log(`cli-shim: ${diagnostic}`);
  }
  return "synced";
}
