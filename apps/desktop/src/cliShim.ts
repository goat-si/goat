/**
 * C-REPL: Safe inspection and symlink synchronization for `~/.local/bin/{goat2,goat2-host,goat2-pen}`.
 *
 * Never silently clobbers regular-file binaries or an active running service/standalone host.
 * Instead detects stale regular-file binaries and surfaces clear version-mismatch diagnostics.
 */
import { execFileSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readlinkSync,
  realpathSync,
  renameSync,
  symlinkSync,
  unlinkSync,
} from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";

import type { DesktopBuildChannel } from "./app/desktopChannel.ts";

export const CLI_SHIM_NAMES = ["goat2", "goat2-host", "goat2-pen"] as const;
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

/** Why a channel-aware sync leaves a stale symlink alone, or null when it may replace it. */
function channelSkip(
  entry: CliShimEntryReport,
  channel: DesktopBuildChannel,
): { readonly action: "skipped_other_channel" | "skipped_foreign_symlink"; readonly diagnostic: string } | null {
  if (entry.status !== "symlink_stale") return null;
  // A dangling link (its app was deleted or moved, or an older version folder is gone) is repaired by any channel.
  if (entry.resolvedTarget === null) return null;
  const target = entry.linkTarget === null ? entry.resolvedTarget : resolve(dirname(entry.shimPath), entry.linkTarget);
  const owner = cliShimTargetChannel(target) ?? cliShimTargetChannel(entry.resolvedTarget);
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
 * Inspects `~/.local/bin/{goat2,goat2-host,goat2-pen}` without mutating disk.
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
 * Safely synchronizes symlink shims in `~/.local/bin/{goat2,goat2-host,goat2-pen}`.
 *
 * Hard safety invariants:
 * - NEVER overwrites or deletes a regular-file binary in `~/.local/bin` (surfaces diagnostic).
 * - NEVER replaces `goat2-host` while a running service/standalone host guards it.
 * - Uses atomic temporary symlink + rename when creating or updating a symlink.
 */
export function syncCliShims(options: CliShimSyncOptions): CliShimSyncReport {
  const report = inspectCliShims(options);
  const results: CliShimSyncEntryResult[] = [];
  const diagnostics = [...report.diagnostics];

  for (const entry of report.entries) {
    if (entry.status === "symlink_current") {
      results.push({ name: entry.name, action: "unchanged", entry });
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
    const skip = options.channel === undefined ? null : channelSkip(entry, options.channel);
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
      mkdirSync(dirname(entry.shimPath), { recursive: true });
      const tempLink = `${entry.shimPath}.goat2-tmp-${process.pid}-${Date.now()}`;
      try {
        unlinkSync(tempLink);
      } catch {
        // Ignore if absent.
      }
      symlinkSync(entry.bundledPath, tempLink);
      renameSync(tempLink, entry.shimPath);
      results.push({
        name: entry.name,
        action: entry.status === "symlink_stale" ? "updated_symlink" : "linked",
        entry,
      });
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
  readonly runningServiceHost: boolean;
  readonly log: (line: string) => void;
  readonly readVersion?: (binaryPath: string, name: CliShimName) => string | null;
}

export type CliShimStartupOutcome = "skipped" | "inspected" | "synced";

/**
 * Once per app run, after the host is ready: on macOS a packaged app points ~/.local/bin/{goat2,goat2-host,goat2-pen}
 * at its own bundled binaries (so an upgrade from GOAT 2 (Dev) to GOAT 2 (Nightly) moves the CLI along), under the
 * channel rule of syncCliShims and its regular-file and running-host guards. A copy running from App Translocation is
 * only inspected, since that path vanishes. Linux only reports; Windows and unpackaged runs do nothing.
 */
export function syncCliShimsAtStartup(options: CliShimStartupOptions): CliShimStartupOutcome {
  if (!options.packaged || options.platform === "win32") return "skipped";
  const base: CliShimInspectOptions = {
    bundledBinDir: join(options.resourcesPath, "bin"),
    homeDir: options.homeDir,
    platform: options.platform,
    expectedVersion: options.expectedVersion,
    runningServiceHost: options.runningServiceHost,
    ...(options.readVersion ? { readVersion: options.readVersion } : {}),
  };
  if (options.platform !== "darwin" || options.resourcesPath.includes("/AppTranslocation/")) {
    for (const diagnostic of inspectCliShims(base).diagnostics) options.log(`cli-shim: ${diagnostic}`);
    return "inspected";
  }
  const sync = syncCliShims({ ...base, channel: options.channel });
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
