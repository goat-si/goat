import { execFile as nodeExecFile, spawn as nodeSpawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { constants } from "node:fs";
import { access, chmod, copyFile, lstat, mkdir, readdir, readlink, realpath, rm, writeFile } from "node:fs/promises";
import { basename, dirname, isAbsolute, join, resolve, sep, win32 } from "node:path";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { BACKGROUND_RELAUNCH_FLAG } from "./updatePresence.ts";
import { claimStagingDir, HELPER_PID_FILENAME, STAGING_PREFIX, sweepStaleStaging } from "./updateLeftovers.ts";
import { resolveWindowsPowerShell, startWindowsUpdateInstall } from "./windowsUpdateInstaller.ts";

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
    }
  | { readonly kind: "deferred" }
  | { readonly kind: "not-applicable" };

export type InPlaceMethod = "mac-dmg" | "mac-zip" | "linux-appimage" | "linux-tarball" | "windows-installer";

export const SWAP_HELPER_LOG_FILENAME = "install-helper.log";

/**
 * POSIX sh helper. It is a constant: every path reaches it as a positional parameter ($1..$10), so names such as
 * "GOAT 2 (Nightly).app" or paths with shell metacharacters are never parsed as code.
 *   $1 pid  $2 target  $3 staged  $4 new temp (beside target)  $5 backup (beside target)  $6 staging dir to remove
 *   $7 log file  $8 relaunch kind (open|exec)  $9 relaunch path  $10 wait seconds (0: as long as the pid lives)
 *   $11 backup policy: delete, or keep when the old app holds files the new release does not (renamed visibly)
 *   $12 relaunch activation (open only): foreground, or background (open -g, with BACKGROUND_RELAUNCH_FLAG)
 */
export const SWAP_HELPER_SCRIPT = [
  "set -u",
  'PID=$1; TARGET=$2; STAGED=$3; NEWTMP=$4; BACKUP=$5; STAGING=$6; LOG=$7; KIND=$8; RELAUNCH=$9; WAIT=${10}; KEEP=${11}; ACTIVATION=${12:-foreground}',
  "log() { printf '%s goat2-update-helper: %s\\n' \"$(date -u +%Y-%m-%dT%H:%M:%SZ)\" \"$1\" >>\"$LOG\" 2>/dev/null || true; }",
  'cleanup() { rm -rf -- "$STAGING" 2>/dev/null || true; }',
  "relaunch() {",
  '  case "$KIND" in',
  '    open)',
  '      if [ "$ACTIVATION" = background ]; then open -n -g "$RELAUNCH" --args ' + BACKGROUND_RELAUNCH_FLAG + ' >>"$LOG" 2>&1 || log "relaunch failed"',
  '      else open -n "$RELAUNCH" >>"$LOG" 2>&1 || log "relaunch failed"; fi ;;',
  '    exec) nohup "$RELAUNCH" >/dev/null 2>&1 </dev/null & ;;',
  '    *) log "unknown relaunch kind" ;;',
  "  esac",
  "}",
  'log "waiting for pid $PID to exit"',
  "i=0; limit=$((WAIT * 10))",
  'while kill -0 "$PID" 2>/dev/null; do',
  "  i=$((i + 1))",
  '  if [ "$WAIT" -gt 0 ] && [ "$i" -gt "$limit" ]; then log "pid $PID did not exit within $WAIT s; installed app left unchanged"; cleanup; exit 1; fi',
  "  sleep 0.1",
  "done",
  "sleep 1",
  'if [ -L "$TARGET" ] || [ ! -e "$TARGET" ]; then log "installed app is missing or became a symlink; aborting"; cleanup; exit 1; fi',
  'if [ -L "$STAGED" ] || [ ! -e "$STAGED" ]; then log "staged update is missing or a symlink; aborting"; cleanup; relaunch; exit 1; fi',
  'if [ -e "$NEWTMP" ] || [ -L "$NEWTMP" ] || [ -e "$BACKUP" ] || [ -L "$BACKUP" ]; then log "swap path already exists; aborting"; cleanup; relaunch; exit 1; fi',
  'if ! mv -- "$STAGED" "$NEWTMP"; then log "could not move the staged update beside the installed app"; rm -rf -- "$NEWTMP" 2>/dev/null; cleanup; relaunch; exit 1; fi',
  'if ! mv -- "$TARGET" "$BACKUP"; then log "could not move the installed app aside"; rm -rf -- "$NEWTMP" 2>/dev/null; cleanup; relaunch; exit 1; fi',
  'if ! mv -- "$NEWTMP" "$TARGET"; then',
  '  log "swap failed; restoring the previous app"',
  '  if mv -- "$BACKUP" "$TARGET"; then log "previous app restored"; else log "restore failed; previous app kept at $BACKUP"; fi',
  '  rm -rf -- "$NEWTMP" 2>/dev/null; cleanup; relaunch; exit 1',
  "fi",
  'if command -v xattr >/dev/null 2>&1; then xattr -dr com.apple.quarantine "$TARGET" 2>/dev/null || true; fi',
  // A folder created at the target path between the renames would make mv nest the update inside it.
  'if [ -e "$TARGET/${NEWTMP##*/}" ] || [ -L "$TARGET/${NEWTMP##*/}" ]; then log "the update landed inside an unexpected folder; previous app kept at $BACKUP"; cleanup; exit 1; fi',
  'if [ "$KEEP" = keep ]; then log "previous app kept at $BACKUP: it held files that are not part of the new release";',
  'else rm -rf -- "$BACKUP" 2>/dev/null || log "could not remove the previous app backup"; fi',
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

async function isWritable(path: string): Promise<boolean> {
  try {
    await access(path, constants.W_OK);
    return true;
  } catch {
    return false;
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

function swapSidePaths(targetPath: string, keepBackup: boolean): { readonly newTmp: string; readonly backup: string } {
  const tag = randomBytes(6).toString("hex");
  const parent = dirname(targetPath);
  const name = basename(targetPath);
  return {
    newTmp: join(parent, "." + name + ".goat2-update-new-" + tag),
    // A kept backup holds the user's files, so it gets a visible name.
    backup: keepBackup ? join(parent, name + ".previous-" + tag) : join(parent, "." + name + ".goat2-update-old-" + tag),
  };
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
  if (!(await isWritable(dirname(target))) || !(await isWritable(target))) {
    throw new UpdateDiagnostic("updateInstallNeedsAdmin");
  }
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
  if (!(await isWritable(dirname(targetDir))) || !(await isWritable(targetDir))) {
    throw new UpdateDiagnostic("updateInstallNeedsAdmin");
  }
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
  if (!(await isWritable(dirname(appImage))) || !(await isWritable(appImage))) {
    throw new UpdateDiagnostic("updateInstallNeedsAdmin");
  }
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
export async function applyVerifiedUpdateInPlace(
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

  const { dir: stagingDir, release: releaseStaging } = await makeStagingDir(request.updatesDir, deps, request.platform);
  let keepBackup = false;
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
        await deps.execFile("tar", ["-xzf", request.downloadedFile, "-C", extractDir]);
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

    const { newTmp, backup } = swapSidePaths(targetPath, keepBackup);
    if (request.beforeHandoff !== undefined && !(await request.beforeHandoff())) {
      await rm(stagingDir, { recursive: true, force: true }).catch(() => undefined);
      return { kind: "deferred" };
    }
    const logPath = join(request.updatesDir, SWAP_HELPER_LOG_FILENAME);
    const waitSeconds = Math.max(0, Math.floor(request.waitSeconds ?? 0));
    const args = [
      "-c",
      SWAP_HELPER_SCRIPT,
      "goat2-update-helper",
      String(request.processId),
      targetPath,
      staged,
      newTmp,
      backup,
      stagingDir,
      logPath,
      relaunchKind,
      relaunchPath,
      String(waitSeconds),
      keepBackup ? "keep" : "delete",
      request.relaunchInBackground === true ? "background" : "foreground",
    ];
    let helperPid: number | undefined;
    try {
      helperPid = await deps.spawnDetached("/bin/sh", args, helperEnvironment(request.env));
    } catch (error) {
      fail("could not start the update helper: " + (error instanceof Error ? error.message : String(error)));
    }
    if (helperPid !== undefined) {
      // Marks the staging folder as owned while the helper waits; the helper removes the folder when done.
      await writeFile(join(stagingDir, HELPER_PID_FILENAME), String(helperPid), { flag: "wx" }).catch(() => undefined);
    }
    return { kind: "helper-spawned", method, targetPath, logPath };
  } catch (error) {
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

// A non-detached libuv child gets a hidden console, then starts the long-lived helper outside
// libuv's kill-on-close job. Return the helper PID used by the installer's ready-file check.
function startIndependentWindowsHelper(file: string, args: readonly string[], env: NodeJS.ProcessEnv): Promise<number> {
  // ProcessStartInfo.Arguments uses Windows argv quoting. Keep data out of PowerShell source.
  const argv = args.map((arg) => '"' + arg.replace(/(\\*)"/gu, '$1$1\\"').replace(/(\\+)$/u, "$1$1") + '"').join(" ");
  const script = [
    "$ErrorActionPreference='Stop'",
    "$p=New-Object Diagnostics.ProcessStartInfo",
    "$p.FileName=$env:GOAT_UPDATE_PROGRAM",
    "$p.Arguments=$env:GOAT_UPDATE_ARGUMENTS",
    "Remove-Item Env:GOAT_UPDATE_PROGRAM,Env:GOAT_UPDATE_ARGUMENTS",
    "$p.UseShellExecute=$false",
    "$p.CreateNoWindow=$true",
    "$p.RedirectStandardInput=$true",
    "$p.RedirectStandardOutput=$true",
    "$p.RedirectStandardError=$true",
    "$child=[Diagnostics.Process]::Start($p)",
    "$child.StandardInput.Close()",
    "[Console]::WriteLine($child.Id)",
  ].join("\n");
  return new Promise((resolvePid, reject) => {
    const launcher = nodeSpawn(resolveWindowsPowerShell(env), ["-NoProfile", "-NonInteractive", "-Command", script], {
      windowsHide: true, timeout: 15_000, stdio: ["ignore", "pipe", "ignore"],
      env: { ...env, GOAT_UPDATE_PROGRAM: file, GOAT_UPDATE_ARGUMENTS: argv },
    });
    let output = "";
    launcher.stdout.setEncoding("utf8").on("data", (chunk: string) => {
      output += chunk;
      if (!output.includes("\n")) return;
      const pid = Number(output.trim());
      if (!Number.isSafeInteger(pid) || pid < 1) reject(new UpdateDiagnostic("updateDiagnostic77", { v1: "invalid update helper PID" }));
      else resolvePid(pid);
      launcher.stdout.destroy();
    });
    launcher.once("error", reject);
    launcher.once("close", () => {
      reject(new UpdateDiagnostic("updateDiagnostic77", { v1: "the Windows launcher exited without reporting an update helper PID" }));
    });
  });
}
