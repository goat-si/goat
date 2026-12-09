import { execFile as nodeExecFile, spawn as nodeSpawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { constants } from "node:fs";
import { access, chmod, copyFile, cp, lstat, mkdir, readdir, readlink, realpath, rename, rm, statfs, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, resolve, sep, win32 } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";
import { claimStagingDir, HELPER_PID_FILENAME, STAGING_PREFIX, sweepStaleStaging, sweepSwapSiblings } from "./updateLeftovers.ts";
import { startIndependentWindowsHelper, startWindowsUpdateInstall } from "./windowsUpdateInstaller.ts";

/**
 * Applies a verified desktop update in place: stage and check the new app while GOAT still runs, then hand a
 * detached helper the swap (wait for this process to exit, rename the old app aside, rename the new one in, roll
 * back on failure) and the relaunch. Nothing quits until staging, identity checks and the helper spawn succeed.
 *
 * Inputs reaching this module were already Ed25519-verified and confined to the updater cache by
 * validateVerifiedArtifactForInstall; the checks here guard the swap itself (wrong app, wrong channel, symlinked or
 * unwritable targets, archive entries escaping the staging folder).
 */

export interface ExecFileResult {
  readonly stdout: string;
  readonly stderr: string;
}

export interface InPlaceUpdateDeps {
  /** Runs a program with an argv array (never a shell). Rejects on a non-zero exit. */
  readonly execFile: (file: string, args: readonly string[]) => Promise<ExecFileResult>;
  /** Starts the detached swap helper; resolves with its pid once the child process exists. */
  readonly spawnDetached: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => Promise<number | undefined>;
  /** Ends a helper that never proved it started (Windows ready marker). */
  readonly killProcess?: (pid: number) => void;
  /** Test seams for staging the update beside the installed app (default: node:fs). */
  readonly rename?: (from: string, to: string) => Promise<void>;
  readonly freeBytes?: (dir: string) => Promise<number>;
  /** Test seam: whether the swap helper can exchange two folders atomically here (default: exchangeAvailable). */
  readonly canExchange?: () => Promise<boolean>;
}

export interface InPlaceUpdateRequest {
  readonly platform: NodeJS.Platform;
  readonly downloadedFile: string;
  readonly updatesDir: string;
  readonly processId: number;
  readonly isPackaged: boolean;
  readonly execPath: string;
  /** Enclosing macOS .app bundle of the running app, when there is one. */
  readonly macAppBundlePath?: string | null;
  /** Channel CFBundleIdentifier this build must keep (macOS). */
  readonly expectedBundleId?: string;
  /** The version the verified feed offered: the staged macOS app must report it (CFBundleShortVersionString). */
  readonly expectedVersion?: string;
  /** The goat2-host this app started (Windows: the helper also waits for it, it holds files in the install folder). */
  readonly hostProcessId?: number | null;
  /** Windows: how long to wait for the helper's ready marker before refusing (default 30 s). */
  readonly helperReadyTimeoutMs?: number;
  readonly env: Readonly<Record<string, string | undefined>>;
  /**
   * Seconds the helper waits for this process to exit before giving up and leaving the app untouched. Default 0:
   * wait as long as this process lives, because only the helper can relaunch once the app has exited (an update
   * quit first stops the host group and closes browser tabs, see main.ts before-quit/will-quit).
   */
  readonly waitSeconds?: number;
  /**
   * Automatic installs: relaunch without activating the app (open -n -g ... --args BACKGROUND_RELAUNCH_FLAG on macOS),
   * so the new app takes no focus (docs/design/os-side-effects.md OS-FOCUS).
   */
  readonly relaunchInBackground?: boolean;
  /**
   * Asked after staging and checks, right before the helper is started (the last reversible point). False leaves the
   * installed app untouched, removes the staging folder and answers "deferred".
   */
  readonly beforeHandoff?: () => boolean | Promise<boolean>;
}

export type InPlaceUpdateResult =
  | {
      readonly kind: "helper-spawned";
      readonly method: InPlaceMethod;
      readonly targetPath: string;
      readonly logPath: string;
      /** The helper that still reads the downloaded file after this app exits (Windows setup.exe). */
      readonly helperPid?: number;
      /** Unix swap helper: writing this file tells the waiting helper the app keeps running (quit cancelled). */
      readonly cancelPath?: string;
    }
  | { readonly kind: "deferred" }
  | { readonly kind: "not-applicable" };

export type InPlaceMethod = "mac-dmg" | "mac-zip" | "linux-appimage" | "linux-tarball" | "windows-installer";

export const SWAP_HELPER_LOG_FILENAME = "install-helper.log";

async function validateLinuxArchive(deps: InPlaceUpdateDeps, archive: string): Promise<void> {
  // GNU tar's -P keeps leading slashes visible; escaped names make line-oriented parsing unambiguous.
  const options = ["-P", "--quoting-style=escape"];
  const names = (await deps.execFile("tar", ["-tzf", archive, ...options])).stdout.trimEnd().split("\n");
  const kinds = (await deps.execFile("tar", ["-tvzf", archive, ...options])).stdout.trimEnd().split("\n");
  const safe = (name: string) => name.length > 0 && !name.startsWith("/") && !name.includes("\\") &&
    !name.split("/").includes("..");
  if (names.length !== kinds.length || names.some((name) => !safe(name))) fail("unsafe update archive entry");
  for (let i = 0; i < names.length; i++) {
    const line = kinds[i]!;
    if (line.startsWith("-") || line.startsWith("d")) continue;
    // Restrict links to downward paths. This also prevents chains of links from escaping staging.
    const marker = `${names[i]} -> `;
    const index = line.indexOf(marker);
    if (!line.startsWith("l") || index < 0 || line.indexOf(marker, index + 1) !== -1 ||
        !safe(line.slice(index + marker.length))) fail("unsafe update archive entry");
  }
}

/** The longest a swap helper waits for the app to quit before it gives up and leaves the app unchanged. */
export const SWAP_HELPER_MAX_WAIT_S = 900;

/**
 * POSIX sh helper. It is a constant: every path reaches it as a positional parameter ($1..$13), so names such as
 * "GOAT 2 (Nightly).app" or paths with shell metacharacters are never parsed as code.
 *   $1 pid  $2 target  $3 staged: the new app, normally already moved beside the target (then equal to $4)
 *   $4 new temp (beside target)  $5 backup (beside target)  $6 staging dir to remove
 *   $7 log file  $8 relaunch kind (open|exec)  $9 relaunch path  $10 wait seconds (0 or less: SWAP_HELPER_MAX_WAIT_S)
 *   $11 backup policy: delete, or keep when the old app holds files the new release does not (renamed visibly)
 *   $12 relaunch activation (open only): foreground, or background (open -g, with BACKGROUND_RELAUNCH_FLAG)
 *   $13 cancel marker: the app writes it when it keeps running after all (the quit was cancelled)
 *
 * The swap is one atomic exchange of the new app and the installed one where the OS has it, so no kill at any point
 * (a logout, a shutdown) can leave the target path empty:
 *   macOS: renameatx_np(AT_FDCWD, new, AT_FDCWD, target, RENAME_SWAP) through /usr/bin/perl's syscall: syscall 488
 *     is renameatx_np (xnu bsd/kern/syscalls.master), AT_FDCWD is -2 (sys/fcntl.h), RENAME_SWAP is 0x2 (sys/stdio.h).
 *   Linux: mv -T --exchange (coreutils 9.5+), else renameat2(AT_FDCWD=-100, ..., RENAME_EXCHANGE=2) through python3.
 * A single file (an AppImage) needs none: one rename(2) replaces it. A folder without an exchange is never swapped
 * with two renames, since a kill between them leaves no app to start: the app refuses such an update before quit
 * (exchangeAvailable), and an exchange that fails at run time leaves the installed app as it is.
 */
export const SWAP_HELPER_SCRIPT = [
  "set -u",
  'PID=$1; TARGET=$2; STAGED=$3; NEWTMP=$4; BACKUP=$5; STAGING=$6; LOG=$7; KIND=$8; RELAUNCH=$9; WAIT=${10}; KEEP=${11}; ACTIVATION=${12:-foreground}; CANCEL=${13:-}',
  "log() { printf '%s goat2-update-helper: %s\\n' \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \"$1\" >>\"$LOG\" 2>/dev/null || true; }",
  'cleanup() { rm -rf -- "$STAGING" 2>/dev/null || true; }',
  // The new app beside the target is the helper's own once staged there; it goes with an update that does not happen.
  'OWNED=0; if [ "$STAGED" = "$NEWTMP" ]; then OWNED=1; fi',
  'discard() { if [ "$OWNED" = 1 ]; then rm -rf -- "$NEWTMP" 2>/dev/null || true; fi; cleanup; }',
  'cancelled() { [ -n "$CANCEL" ] && [ -e "$CANCEL" ]; }',
  "relaunch() {",
  '  case "$KIND" in',
  '    open)',
  '      if [ "$ACTIVATION" = background ]; then open -n -g "$RELAUNCH" --args ' + BACKGROUND_RELAUNCH_FLAG + ' >>"$LOG" 2>&1 || log "relaunch failed"',
  '      else open -n "$RELAUNCH" >>"$LOG" 2>&1 || log "relaunch failed"; fi ;;',
  '    exec) nohup "$RELAUNCH" >/dev/null 2>&1 </dev/null & ;;',
  '    *) log "unknown relaunch kind" ;;',
  "  esac",
  "}",
  "exchange() {",
  '  [ -z "${GOAT2_UPDATE_HELPER_NO_EXCHANGE:-}" ] || return 1',
  '  case "$(uname -s 2>/dev/null)" in',
  "    Darwin) [ -x /usr/bin/perl ] && /usr/bin/perl -e 'exit(syscall(488, -2, $ARGV[0], -2, $ARGV[1], 2) == 0 ? 0 : 1)' -- \"$1\" \"$2\" ;;",
  "    *)",
  '      if mv --help 2>/dev/null | grep -q -e --exchange; then mv -T --exchange -- "$1" "$2"',
  "      elif command -v python3 >/dev/null 2>&1; then python3 -c 'import ctypes, os, sys; f = ctypes.CDLL(None, use_errno=True).renameat2; sys.exit(0 if f(-100, os.fsencode(sys.argv[1]), -100, os.fsencode(sys.argv[2]), 2) == 0 else 1)' \"$1\" \"$2\"",
  "      else return 1; fi ;;",
  "  esac",
  "}",
  // A quit that never comes (cancelled, or an app that hangs) must not keep the helper, and the update it holds, forever.
  // GOAT2_* never reaches a production helper (helperEnvironment); tests shorten the cap with it.
  'if [ "$WAIT" -le 0 ] 2>/dev/null; then WAIT=${GOAT2_UPDATE_HELPER_MAX_WAIT_S:-' + SWAP_HELPER_MAX_WAIT_S + '}; fi',
  'log "waiting for pid $PID to exit"',
  "i=0; limit=$((WAIT * 10))",
  'while kill -0 "$PID" 2>/dev/null; do',
  '  if cancelled; then log "update cancelled: the app kept running; installed app left unchanged"; discard; exit 0; fi',
  "  i=$((i + 1))",
  '  if [ "$i" -gt "$limit" ]; then log "pid $PID did not exit within $WAIT s; installed app left unchanged"; discard; exit 1; fi',
  "  sleep 0.1",
  "done",
  'if cancelled; then log "update cancelled; installed app left unchanged"; discard; exit 0; fi',
  "sleep 1",
  'if [ -L "$TARGET" ] || [ ! -e "$TARGET" ]; then log "installed app is missing or became a symlink; aborting"; discard; exit 1; fi',
  'if [ "$OWNED" = 0 ]; then',
  '  if [ -L "$STAGED" ] || [ ! -e "$STAGED" ]; then log "staged update is missing or a symlink; aborting"; cleanup; relaunch; exit 1; fi',
  '  if [ -e "$NEWTMP" ] || [ -L "$NEWTMP" ]; then log "swap path already exists; aborting"; cleanup; relaunch; exit 1; fi',
  '  if ! mv -- "$STAGED" "$NEWTMP"; then log "could not move the staged update beside the installed app"; rm -rf -- "$NEWTMP" 2>/dev/null; cleanup; relaunch; exit 1; fi',
  "  OWNED=1",
  'elif [ -L "$NEWTMP" ] || [ ! -e "$NEWTMP" ]; then log "staged update is missing or a symlink; aborting"; cleanup; relaunch; exit 1; fi',
  'if [ -e "$BACKUP" ] || [ -L "$BACKUP" ]; then log "swap path already exists; aborting"; discard; relaunch; exit 1; fi',
  'if exchange "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  // The exchange left the previous app where the new one was.
  '  log "update swapped in atomically"',
  '  if [ "$KEEP" = keep ]; then',
  '    if mv -- "$NEWTMP" "$BACKUP"; then log "previous app kept at $BACKUP: it held files that are not part of the new release";',
  '    else log "previous app kept at $NEWTMP"; fi',
  '  else rm -rf -- "$NEWTMP" 2>/dev/null || log "could not remove the previous app"; fi',
  // A single file (an AppImage) is replaced by one rename(2), atomic on its own; -T never moves it into a folder.
  'elif [ -f "$TARGET" ] && [ ! -L "$TARGET" ] && [ -f "$NEWTMP" ] && mv -T -f -- "$NEWTMP" "$TARGET" 2>>"$LOG"; then',
  '  log "update renamed into place"',
  // A folder without an exchange would need two renames, and a kill between them (a logout, a shutdown) leaves no
  // app to start and so nothing that could put it back: the app stays as it is (the app checks this before quit).
  "else",
  '  log "no atomic exchange for this app folder; installed app left unchanged"; discard; relaunch; exit 1',
  "fi",
  'if command -v xattr >/dev/null 2>&1; then xattr -dr com.apple.quarantine "$TARGET" 2>/dev/null || true; fi',
  "cleanup",
  'log "update installed; relaunching"',
  "relaunch",
  "exit 0",
  "",
].join("\n");

/** Host runtime variables the relaunched app must not inherit (AGENTS.md self-hosting isolation). */
const SCRUBBED_ENV_PREFIXES = ["GOAT2_", "GOAT_", "T3CODE_", "T3_ACP_MCP_"];
const SCRUBBED_ENV_KEYS = new Set(["ELECTRON_RUN_AS_NODE", "APPIMAGE", "APPDIR", "OWD", "ARGV0"]);

export function helperEnvironment(env: Readonly<Record<string, string | undefined>>): NodeJS.ProcessEnv {
  const out: NodeJS.ProcessEnv = {};
  for (const [key, value] of Object.entries(env)) {
    if (value === undefined) continue;
    if (SCRUBBED_ENV_KEYS.has(key) || SCRUBBED_ENV_PREFIXES.some((prefix) => key.startsWith(prefix))) continue;
    out[key] = value;
  }
  return out;
}

function fail(detail: string): never {
  throw new UpdateDiagnostic("updateDiagnostic77", { v1: detail });
}

function isInside(child: string, root: string): boolean {
  const prefix = root.endsWith(sep) ? root : root + sep;
  return child.startsWith(prefix);
}

export async function assertUpdateWritable(path: string, probe: typeof access = access): Promise<void> {
  try {
    await probe(path, constants.W_OK);
  } catch (error) {
    if ((error as NodeJS.ErrnoException)?.code === "EROFS") throw new UpdateDiagnostic("updateInstallReadOnlyVolume");
    throw new UpdateDiagnostic("updateInstallNeedsAdmin");
  }
}

/** Every symlink in the staged tree must stay inside it (relative, resolving under the root). */
export async function assertTreeContained(root: string): Promise<void> {
  const pending = [root];
  while (pending.length > 0) {
    const dir = pending.pop() as string;
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isSymbolicLink()) {
        const target = await readlink(full);
        if (isAbsolute(target) || !isInside(resolve(dirname(full), target), root)) {
          fail("the update contains a link that points outside the app");
        }
      } else if (entry.isDirectory()) {
        pending.push(full);
      }
    }
  }
}

/** The one top-level entry with the wanted shape; rejects none, several, or a symlink. */
async function findSingleTopLevel(root: string, accept: (name: string) => boolean, what: string): Promise<string> {
  const matches = (await readdir(root)).filter(accept);
  if (matches.length !== 1) fail("expected exactly one " + what + " in the update, found " + matches.length);
  const found = join(root, matches[0] as string);
  const info = await lstat(found);
  if (info.isSymbolicLink() || !info.isDirectory()) fail("the " + what + " in the update is not a plain folder");
  const real = await realpath(found);
  if (!isInside(real, await realpath(root))) fail("the " + what + " in the update escapes its folder");
  return found;
}

/** Relative paths of a tree with their kind; symlinks are not followed. */
async function listTree(root: string): Promise<Map<string, "dir" | "file" | "link" | "other">> {
  const out = new Map<string, "dir" | "file" | "link" | "other">();
  const pending = [""];
  while (pending.length > 0) {
    const rel = pending.pop() as string;
    for (const entry of await readdir(join(root, rel), { withFileTypes: true })) {
      const childRel = rel === "" ? entry.name : rel + "/" + entry.name;
      const kind = entry.isSymbolicLink() ? "link" : entry.isDirectory() ? "dir" : entry.isFile() ? "file" : "other";
      out.set(childRel, kind);
      if (kind === "dir") pending.push(childRel);
    }
  }
  return out;
}

/** True when every path of the old tree exists, with the same kind, in the new release. */
export async function treeCoveredBy(oldRoot: string, newRoot: string): Promise<boolean> {
  const fresh = await listTree(newRoot);
  for (const [rel, kind] of await listTree(oldRoot)) {
    if (fresh.get(rel) !== kind) return false;
  }
  return true;
}

/**
 * A fresh staging folder, claimed before it exists so no sweep (startup or another attempt's) touches it while it
 * is filled; the caller releases the claim once the folder is removed or a helper owns it (helper.pid).
 */
async function makeStagingDir(
  updatesDir: string,
  deps: InPlaceUpdateDeps,
  platform: NodeJS.Platform,
): Promise<{ readonly dir: string; readonly release: () => void }> {
  await mkdir(updatesDir, { recursive: true, mode: 0o700 });
  // Leftovers of attempts that ended over an hour ago; a disk image still mounted inside one is detached first.
  await sweepStaleStaging(updatesDir, deps, { platform });
  const dir = join(updatesDir, STAGING_PREFIX + randomBytes(6).toString("hex"));
  const release = await claimStagingDir(dir);
  try {
    await mkdir(dir, { mode: 0o700 });
    await chmod(dir, 0o700);
  } catch (error) {
    release();
    throw error;
  }
  return { dir, release };
}

function swapSidePaths(
  targetPath: string,
  keepBackup: boolean,
): { readonly tag: string; readonly newTmp: string; readonly backup: string } {
  const tag = randomBytes(6).toString("hex");
  const parent = dirname(targetPath);
  const name = basename(targetPath);
  return {
    tag,
    newTmp: join(parent, "." + name + ".goat2-update-new-" + tag),
    // A kept backup holds the user's files, so it gets a visible name.
    backup: keepBackup ? join(parent, name + ".previous-" + tag) : join(parent, "." + name + ".goat2-update-old-" + tag),
  };
}

/** Bytes a tree takes (files and links as lstat reports them), for the free-space check before a copy. */
async function treeBytes(root: string): Promise<number> {
  const info = await lstat(root);
  if (!info.isDirectory()) return info.size;
  let total = 0;
  for (const entry of await readdir(root)) total += await treeBytes(join(root, entry));
  return total;
}

/** An errno while staging beside the installed app, as the diagnostic the person can act on. */
function stagingError(error: unknown, targetPath: string): unknown {
  const code = (error as NodeJS.ErrnoException)?.code;
  if (code === "EROFS") return new UpdateDiagnostic("updateInstallReadOnlyVolume");
  if (code === "EACCES" || code === "EPERM") return new UpdateDiagnostic("updateInstallNeedsAdmin");
  if (code === "ENOSPC" || code === "EDQUOT") {
    return new UpdateDiagnostic("updateDiagnostic77", { v1: "not enough free space next to " + basename(targetPath) + " for the update" });
  }
  return error;
}

/**
 * Moves the verified update next to the installed app while GOAT still runs, so the helper's swap after quit is a
 * rename on one volume: a copy across volumes (EXDEV), a full disk or a read-only volume fail here, before anything
 * quits, and leave nothing beside the app. macOS: the quarantine flag goes before the swap, too.
 */
async function stageBesideTarget(
  staged: string,
  newTmp: string,
  targetPath: string,
  platform: NodeJS.Platform,
  deps: InPlaceUpdateDeps,
): Promise<void> {
  try {
    try {
      await (deps.rename ?? rename)(staged, newTmp);
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code !== "EXDEV") throw error;
      const needed = await treeBytes(staged);
      const free = await (deps.freeBytes ?? freeBytesOn)(dirname(newTmp));
      // A tenth more, at least 64 MiB, for metadata and whatever else is writing to that volume meanwhile.
      if (free < needed + Math.max(needed / 10, 64 * 1024 * 1024)) {
        // Mapped to the person's diagnostic by stagingError below.
        throw Object.assign(new Error(), { code: "ENOSPC" });
      }
      await cp(staged, newTmp, { recursive: true, verbatimSymlinks: true, preserveTimestamps: true, errorOnExist: true, force: false });
      await rm(staged, { recursive: true, force: true });
    }
    if (platform === "darwin") await deps.execFile("xattr", ["-dr", "com.apple.quarantine", newTmp]).catch(() => undefined);
  } catch (error) {
    await rm(newTmp, { recursive: true, force: true }).catch(() => undefined);
    throw stagingError(error, targetPath);
  }
}

async function freeBytesOn(dir: string): Promise<number> {
  const info = await statfs(dir);
  return Number(info.bavail) * Number(info.bsize);
}

/**
 * Whether SWAP_HELPER_SCRIPT's exchange() has a primitive here: /usr/bin/perl on macOS (renameatx_np), python3 on
 * the helper's PATH (renameat2) or an mv with --exchange on Linux.
 */
export async function exchangeAvailable(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
  deps: Pick<InPlaceUpdateDeps, "execFile">,
): Promise<boolean> {
  const executable = (path: string) => access(path, constants.X_OK).then(() => true, () => false);
  if (platform === "darwin") return executable("/usr/bin/perl");
  for (const dir of (env["PATH"] ?? "/usr/bin:/bin").split(":")) {
    if (dir.length > 0 && isAbsolute(dir) && (await executable(join(dir, "python3")))) return true;
  }
  const help = await deps.execFile("mv", ["--help"]).catch(() => null);
  return help !== null && help.stdout.includes("--exchange");
}

async function readBundleId(deps: InPlaceUpdateDeps, appPath: string): Promise<string> {
  let out: ExecFileResult;
  try {
    out = await deps.execFile("plutil", ["-extract", "CFBundleIdentifier", "raw", "-o", "-", join(appPath, "Contents", "Info.plist")]);
  } catch {
    return fail("could not read the bundle identifier of " + basename(appPath));
  }
  const id = out.stdout.trim();
  if (id.length === 0) fail("the bundle identifier of " + basename(appPath) + " is empty");
  return id;
}

async function readTeamId(deps: InPlaceUpdateDeps, appPath: string): Promise<string | null> {
  try {
    const out = await deps.execFile("codesign", ["-d", "--verbose=2", appPath]);
    const match = /^TeamIdentifier=(.+)$/mu.exec(out.stderr + "\n" + out.stdout);
    const team = match?.[1]?.trim();
    return team === undefined || team.length === 0 || team === "not set" ? null : team;
  } catch {
    return null;
  }
}

async function readShortVersion(deps: InPlaceUpdateDeps, appPath: string): Promise<string> {
  let out: ExecFileResult;
  try {
    out = await deps.execFile("plutil", ["-extract", "CFBundleShortVersionString", "raw", "-o", "-", join(appPath, "Contents", "Info.plist")]);
  } catch {
    return fail("could not read the version of " + basename(appPath));
  }
  return out.stdout.trim();
}

/** The running app's designated requirement as codesign prints it (`designated => ...`), or null. */
async function readDesignatedRequirement(deps: InPlaceUpdateDeps, appPath: string): Promise<string | null> {
  try {
    const out = await deps.execFile("codesign", ["-d", "-r-", appPath]);
    const requirement = /^designated => (.+)$/mu.exec(out.stderr + "\n" + out.stdout)?.[1]?.trim();
    return requirement === undefined || requirement.length === 0 ? null : requirement;
  } catch {
    return null;
  }
}

async function resolveMacTarget(bundlePath: string | null | undefined): Promise<string> {
  if (typeof bundlePath !== "string" || !bundlePath.endsWith(".app")) {
    fail("GOAT is not running from an .app bundle, so it cannot replace itself");
  }
  if (bundlePath.includes("/AppTranslocation/")) throw new UpdateDiagnostic("updateInstallTranslocated");
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(bundlePath);
  } catch {
    return fail("the installed app was not found");
  }
  if (info.isSymbolicLink() || !info.isDirectory()) fail("the installed app is a symlink or not a folder");
  const target = await realpath(bundlePath);
  if (!target.endsWith(".app")) fail("the installed app resolves outside an .app bundle");
  await assertUpdateWritable(dirname(target));
  await assertUpdateWritable(target);
  return target;
}

async function stageMacApp(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
  stagingDir: string,
  method: "mac-dmg" | "mac-zip",
): Promise<string> {
  const isAppName = (name: string) => name.endsWith(".app") && !name.startsWith(".");
  if (method === "mac-zip") {
    const extractDir = join(stagingDir, "x");
    await mkdir(extractDir, { mode: 0o700 });
    try {
      await deps.execFile("ditto", ["-xk", request.downloadedFile, extractDir]);
    } catch {
      fail("could not unpack the update archive");
    }
    return findSingleTopLevel(extractDir, isAppName, ".app bundle");
  }
  const mountDir = join(stagingDir, "mnt");
  const copyDir = join(stagingDir, "x");
  await mkdir(mountDir, { mode: 0o700 });
  await mkdir(copyDir, { mode: 0o700 });
  try {
    await deps.execFile("hdiutil", ["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountpoint", mountDir, request.downloadedFile]);
  } catch {
    fail("could not open the update disk image");
  }
  try {
    const mountedApp = await findSingleTopLevel(mountDir, isAppName, ".app bundle");
    const staged = join(copyDir, basename(mountedApp));
    try {
      await deps.execFile("ditto", [mountedApp, staged]);
    } catch {
      fail("could not copy the app out of the update disk image");
    }
    return staged;
  } finally {
    let detached = true;
    try {
      await deps.execFile("hdiutil", ["detach", mountDir]);
    } catch {
      detached = await deps.execFile("hdiutil", ["detach", "-force", mountDir]).then(() => true, () => false);
    }
    // Never stage, quit or clean up over a disk image that is still mounted inside the staging folder.
    if (!detached) fail("could not eject the update disk image");
  }
}

async function verifyMacApp(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
  targetPath: string,
  stagedApp: string,
): Promise<void> {
  await assertTreeContained(stagedApp);
  const stagedId = await readBundleId(deps, stagedApp);
  const currentId = await readBundleId(deps, targetPath);
  if (stagedId !== currentId || (request.expectedBundleId !== undefined && stagedId !== request.expectedBundleId)) {
    fail("the update is for " + stagedId + ", but this app is " + currentId);
  }
  // The app inside the verified artifact must be the version the signed feed offered (issue #4762).
  if (request.expectedVersion !== undefined) {
    const stagedVersion = await readShortVersion(deps, stagedApp);
    if (stagedVersion !== request.expectedVersion) {
      fail("the update reports version " + stagedVersion + ", but " + request.expectedVersion + " was offered");
    }
  }
  if (!request.isPackaged) return;
  try {
    await deps.execFile("codesign", ["--verify", "--deep", "--strict", stagedApp]);
  } catch {
    fail("the code signature of the update is not valid");
  }
  // A packaged app is Developer ID signed: without its team there is nothing to hold the update to, so refuse
  // (an ad-hoc signed update reports no team either). Then the update must meet the running app's designated
  // requirement, the rule macOS keeps privacy grants under (issue #4762).
  const currentTeam = await readTeamId(deps, targetPath);
  if (currentTeam === null) fail("this app has no signing team, so an update cannot be checked against it");
  if ((await readTeamId(deps, stagedApp)) !== currentTeam) {
    fail("the update is signed by a different developer than this app");
  }
  const requirement = await readDesignatedRequirement(deps, targetPath);
  if (requirement === null) fail("could not read the designated requirement of this app");
  try {
    await deps.execFile("codesign", ["--verify", "--deep", "--strict", "-R=" + requirement, stagedApp]);
  } catch {
    fail("the update does not meet the designated requirement of this app");
  }
}

async function resolveLinuxTarballTarget(execPath: string): Promise<{ readonly targetDir: string; readonly exeName: string }> {
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(execPath);
  } catch {
    return fail("the running executable was not found");
  }
  if (info.isSymbolicLink() || !info.isFile()) fail("the running executable is a symlink or not a file");
  const real = await realpath(execPath);
  const exeName = basename(real);
  if (exeName !== "goat2-desktop" && exeName !== "goat2-desktop-nightly") {
    fail("GOAT is not running from an unpacked release folder, so it cannot replace itself");
  }
  const targetDir = dirname(real);
  const dirInfo = await lstat(targetDir);
  if (dirInfo.isSymbolicLink() || !dirInfo.isDirectory()) fail("the app folder is a symlink");
  await assertUpdateWritable(dirname(targetDir));
  await assertUpdateWritable(targetDir);
  return { targetDir, exeName };
}

async function resolveAppImageTarget(appImage: string | undefined): Promise<string> {
  if (typeof appImage !== "string" || !isAbsolute(appImage)) {
    fail("GOAT is not running as an AppImage, so it cannot replace itself");
  }
  let info: Awaited<ReturnType<typeof lstat>>;
  try {
    info = await lstat(appImage);
  } catch {
    return fail("the running AppImage was not found");
  }
  if (info.isSymbolicLink() || !info.isFile()) fail("the running AppImage is a symlink or not a file");
  await assertUpdateWritable(dirname(appImage));
  await assertUpdateWritable(appImage);
  return appImage;
}

function selectMethod(request: InPlaceUpdateRequest): InPlaceMethod | null {
  const name = basename(request.downloadedFile).toLowerCase();
  if (request.platform === "darwin") {
    if (name.endsWith(".dmg")) return "mac-dmg";
    if (name.endsWith(".zip")) return "mac-zip";
    return null;
  }
  if (request.platform === "linux") {
    if (name.endsWith(".appimage")) return "linux-appimage";
    if (name.endsWith(".tar.gz")) return "linux-tarball";
    return null;
  }
  if (request.platform === "win32") {
    // The NSIS setup.exe release (package-platform-release.ts); .msi/.msix are left to the OS.
    if (name.endsWith(".exe")) return "windows-installer";
    return null;
  }
  return null;
}

/**
 * Stages, checks and hands off an in-place update. Returns "not-applicable" for artifacts that are real
 * installers (Windows .exe/.msi/.msix, macOS .pkg, Linux .deb/.rpm); throws, without starting anything, when an
 * in-place update applies but cannot be done safely.
 */
export async function applyVerifiedUpdateInPlace(request: InPlaceUpdateRequest, deps: InPlaceUpdateDeps) {
  try {
    return await applyVerifiedUpdateInPlaceInner(request, deps);
  } catch (error) {
    if ((error as NodeJS.ErrnoException)?.code === "EROFS") throw new UpdateDiagnostic("updateInstallReadOnlyVolume");
    throw error;
  }
}

async function applyVerifiedUpdateInPlaceInner(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
): Promise<InPlaceUpdateResult> {
  const method = selectMethod(request);
  if (method === null) return { kind: "not-applicable" };

  if (method === "windows-installer") {
    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) return { kind: "deferred" };
    // Windows cannot rename a running app's folder: a detached helper waits for GOAT to exit, runs the NSIS
    // installer silently (it swaps the install folder itself) and starts the new version (windowsUpdateInstaller.ts).
    const started = await startWindowsUpdateInstall(
      {
        setupPath: request.downloadedFile,
        updatesDir: request.updatesDir,
        processId: request.processId,
        ...(request.hostProcessId !== undefined ? { hostProcessId: request.hostProcessId } : {}),
        execPath: request.execPath,
        ...(request.expectedBundleId !== undefined ? { bundleId: request.expectedBundleId } : {}),
        env: helperEnvironment(request.env),
        ...(request.waitSeconds !== undefined ? { waitSeconds: request.waitSeconds } : {}),
        ...(request.helperReadyTimeoutMs !== undefined ? { readyTimeoutMs: request.helperReadyTimeoutMs } : {}),
        ...(request.relaunchInBackground === true ? { relaunchInBackground: true } : {}),
      },
      deps,
    );
    // Readiness can take up to helperReadyTimeoutMs: ask again right before the caller quits. The helper is only
    // waiting for this app to exit, so ending it now leaves the installed app untouched (its lock is a file-share
    // lock the OS releases with the process).
    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) {
      if (started.helperPid !== undefined) {
        try {
          deps.killProcess?.(started.helperPid);
        } catch {
          // Already gone.
        }
      }
      return { kind: "deferred" };
    }
    return {
      kind: "helper-spawned",
      method,
      targetPath: win32.dirname(request.execPath),
      logPath: started.logPath,
      ...(started.helperPid !== undefined ? { helperPid: started.helperPid } : {}),
    };
  }

  let targetPath: string;
  let relaunchKind: "open" | "exec";
  let relaunchPath: string;
  let linuxTarball: { readonly targetDir: string; readonly exeName: string } | null = null;
  if (method === "mac-dmg" || method === "mac-zip") {
    targetPath = await resolveMacTarget(request.macAppBundlePath);
    relaunchKind = "open";
    relaunchPath = targetPath;
  } else if (method === "linux-appimage") {
    targetPath = await resolveAppImageTarget(request.env["APPIMAGE"]);
    relaunchKind = "exec";
    relaunchPath = targetPath;
  } else {
    linuxTarball = await resolveLinuxTarballTarget(request.execPath);
    targetPath = linuxTarball.targetDir;
    relaunchKind = "exec";
    relaunchPath = join(targetPath, linuxTarball.exeName);
  }

  await sweepSwapSiblings(targetPath, request.updatesDir);
  const { dir: stagingDir, release: releaseStaging } = await makeStagingDir(request.updatesDir, deps, request.platform);
  let keepBackup = false;
  // The update once moved beside the installed app: removed again unless a helper took it over.
  let besideTarget: string | null = null;
  try {
    let staged: string;
    if (method === "mac-dmg" || method === "mac-zip") {
      staged = await stageMacApp(request, deps, stagingDir, method);
      await verifyMacApp(request, deps, targetPath, staged);
    } else if (method === "linux-appimage") {
      staged = join(stagingDir, basename(targetPath));
      await copyFile(request.downloadedFile, staged);
      await chmod(staged, 0o755);
    } else {
      const extractDir = join(stagingDir, "x");
      await mkdir(extractDir, { mode: 0o700 });
      try {
        await validateLinuxArchive(deps, request.downloadedFile);
        await deps.execFile("tar", ["-xzf", request.downloadedFile, "--no-same-owner", "--no-same-permissions", "-C", extractDir]);
      } catch {
        fail("could not unpack the update archive");
      }
      staged = await findSingleTopLevel(extractDir, (name) => !name.startsWith("."), "app folder");
      await assertTreeContained(staged);
      const exeName = (linuxTarball as { readonly exeName: string }).exeName;
      const exeInfo = await lstat(join(staged, exeName)).catch(() => null);
      if (exeInfo === null || exeInfo.isSymbolicLink() || !exeInfo.isFile() || (exeInfo.mode & 0o100) === 0) {
        fail("the update does not contain " + exeName + " (wrong channel or platform)");
      }
      // The old folder is deleted only when the new release has every path it holds (same kind): anything else,
      // such as a release unpacked into ~/Downloads or a file the user put inside it, may be the user's, so the
      // old folder is kept beside the new one under a visible name.
      keepBackup = !(await treeCoveredBy(targetPath, staged));
      const wrapper = join(staged, exeName + ".sh");
      const wrapperInfo = await lstat(wrapper).catch(() => null);
      if (wrapperInfo !== null && wrapperInfo.isFile() && !wrapperInfo.isSymbolicLink() && (wrapperInfo.mode & 0o100) !== 0) {
        relaunchPath = join(targetPath, exeName + ".sh");
      }
    }

    // A folder is only ever swapped by an atomic exchange (SWAP_HELPER_SCRIPT): without one, refuse while the app
    // still runs, so the person is told and the installed app is never at risk.
    if (method !== "linux-appimage" && !(await (deps.canExchange ?? (() => exchangeAvailable(request.platform, request.env, deps)))())) {
      fail("this system cannot replace the app folder atomically (macOS needs /usr/bin/perl, Linux python3 or coreutils 9.5); install the update by hand");
    }
    const { newTmp, backup } = swapSidePaths(targetPath, keepBackup);
    await stageBesideTarget(staged, newTmp, targetPath, request.platform, deps);
    besideTarget = newTmp;
    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) {
      await rm(newTmp, { recursive: true, force: true }).catch(() => undefined);
      await rm(stagingDir, { recursive: true, force: true }).catch(() => undefined);
      return { kind: "deferred" };
    }
    const logPath = join(request.updatesDir, SWAP_HELPER_LOG_FILENAME);
    const waitSeconds = Math.max(0, Math.floor(request.waitSeconds ?? 0));
    const cancelPath = join(stagingDir, "cancel");
    const args = [
      "-c",
      SWAP_HELPER_SCRIPT,
      "goat2-update-helper",
      String(request.processId),
      targetPath,
      // Already beside the target: the helper only swaps.
      newTmp,
      newTmp,
      backup,
      stagingDir,
      logPath,
      relaunchKind,
      relaunchPath,
      String(waitSeconds),
      keepBackup ? "keep" : "delete",
      request.relaunchInBackground === true ? "background" : "foreground",
      cancelPath,
    ];
    let helperPid: number | undefined;
    try {
      helperPid = await deps.spawnDetached("/bin/sh", args, helperEnvironment(request.env));
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code === "EROFS") throw error;
      fail("could not start the update helper: " + (error instanceof Error ? error.message : String(error)));
    }
    if (helperPid !== undefined) {
      // Marks the staging folder as owned while the helper waits; the helper removes the folder when done.
      await writeFile(join(stagingDir, HELPER_PID_FILENAME), String(helperPid), { flag: "wx" }).catch(() => undefined);
    }
    besideTarget = null;
    return { kind: "helper-spawned", method, targetPath, logPath, cancelPath };
  } catch (error) {
    if (besideTarget !== null) await rm(besideTarget, { recursive: true, force: true }).catch(() => undefined);
    await rm(stagingDir, { recursive: true, force: true }).catch(() => undefined);
    throw error;
  } finally {
    releaseStaging();
  }
}

/** Production dependencies: argv-only execFile and a detached, unreferenced helper. */
export function createNodeInPlaceUpdateDeps(): InPlaceUpdateDeps {
  return {
    execFile: (file, args) =>
      new Promise((resolvePromise, reject) => {
        nodeExecFile(file, [...args], { maxBuffer: 16 * 1024 * 1024, timeout: 15 * 60 * 1000, windowsHide: true }, (error, stdout, stderr) => {
          if (error) reject(error);
          else resolvePromise({ stdout: String(stdout), stderr: String(stderr) });
        });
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
    killProcess: (pid) => {
      process.kill(pid);
    },
  };
}
