import { createHash, randomBytes } from "node:crypto";
import { constants } from "node:fs";
import { rawFs } from "./rawFs.ts";
import { basename, dirname, isAbsolute, join, win32 } from "node:path";
import { assertLinuxElfArch, resolveAppImageTarget, resolveLinuxTarballTarget, validateLinuxArchive } from "./linuxUpdateArchive.ts";
import { resolveMacTarget, stageMacApp, verifyMacApp } from "./macUpdateApp.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { claimStagingDir, PREPARED_CLAIM_FILENAME, STAGING_PREFIX, sweepStaleStaging, sweepSwapSiblings } from "./updateLeftovers.ts";
import type { StagingSubPhase } from "./updateMachine.ts";
import { assertTreeContained, fail, findSingleTopLevel } from "./updateTree.ts";
import { verifyWindowsInstallerAuthenticode } from "./windowsAuthenticode.ts";
import { assertDefaultInstallFolder, resolveWindowsInstallIdentity } from "./windowsUpdateInstaller.ts";

export { assertTreeContained } from "./updateTree.ts";

// Real files only: the Electron ASAR hook would turn app.asar into a folder (rawFs.ts).
const { access, chmod, copyFile, cp, lstat, mkdir, open, readdir, readlink, rename, rm, statfs, writeFile } = rawFs;

export interface ExecFileResult {
  readonly stdout: string;
  readonly stderr: string;
}

export interface InPlaceUpdateDeps {
  /** Runs a program with an argv array (never a shell). Rejects on a non-zero exit. */
  readonly execFile: (file: string, args: readonly string[], env?: NodeJS.ProcessEnv) => Promise<ExecFileResult>;
  /** Starts the detached swap helper; resolves with its pid once the child process exists. */
  readonly spawnDetached: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => Promise<number | undefined>;
  /** Windows: starts the update helper outside every job GOAT runs in, for a job that would end it with GOAT. */
  readonly spawnOutsideJob?: (file: string, args: readonly string[], env: NodeJS.ProcessEnv) => Promise<number | undefined>;
  /** Ends a helper that never proved it started (Windows ready marker). */
  readonly killProcess?: (pid: number) => void;
  /** Whether a helper this app started still runs. */
  readonly isProcessAlive?: (pid: number) => boolean;
  /** Test seams for staging the update beside the installed app (default: node:fs). */
  readonly rename?: (from: string, to: string) => Promise<void>;
  readonly freeBytes?: (dir: string) => Promise<number>;
  /** Test seam: whether the swap helper can exchange two folders atomically here (default: exchangeAvailable). */
  readonly canExchange?: () => Promise<boolean>;
  /** Test seam: checks whether a given path exists (e.g. bundled goat2-host or systemd-run). */
  readonly pathExists?: (path: string) => Promise<boolean>;
  /** Wait for `$STAGING/helper.ready` to report the authenticated helper PID (true in production & always when using systemd-run). */
  readonly waitForHelperReady?: boolean;
}

export interface InPlaceUpdateRequest {
  readonly platform: NodeJS.Platform;
  readonly arch?: string;
  readonly downloadedFile: string;
  readonly updatesDir: string;
  /** Optional Electron userDataDir (used for verified stray SingletonLock cleanup). */
  readonly userDataDir?: string;
  /** Resolved desktop data root the relaunched app gets back as GOAT2_DATA_DIR (Windows helper and POSIX swap helper). */
  readonly relaunchDataDir?: string;
  readonly processId: number;
  readonly isPackaged: boolean;
  readonly execPath: string;
  /** Enclosing macOS .app bundle of the running app, when there is one. */
  readonly macAppBundlePath?: string | null;
  /** Channel CFBundleIdentifier this build must keep (macOS). */
  readonly expectedBundleId?: string;
  /** Optional strict Team-ID pin (macOS Developer ID, e.g. U9ATA49N28). */
  readonly expectedTeamId?: string;
  /** The version the verified feed offered: the staged macOS app must report it (CFBundleShortVersionString). */
  readonly expectedVersion?: string;
  /** SHA-256 captured when the downloaded artifact was verified. */
  readonly expectedDownloadSha256?: string;
  /** The goat2-host this app started (or an in-bundle owned host) the helper also waits for. */
  readonly hostProcessId?: number | null;
  /** Windows: how long to wait for the helper's ready marker before refusing (default 30 s). */
  readonly helperReadyTimeoutMs?: number;
  readonly env: Readonly<Record<string, string | undefined>>;
  readonly waitSeconds?: number;
  readonly relaunchInBackground?: boolean;
  readonly stayClosed?: boolean;
  readonly beforeHandoff?: () => boolean | Promise<boolean>;
  readonly onStagingPhase?: (phase: StagingSubPhase) => void;
}

export type InPlaceMethod = "mac-dmg" | "mac-zip" | "linux-appimage" | "linux-tarball" | "windows-installer";

export type InPlaceUpdateResult =
  | {
      readonly kind: "helper-spawned";
      readonly method: InPlaceMethod;
      readonly targetPath: string;
      readonly logPath: string;
      readonly helperPid?: number;
      readonly cancelPath?: string;
      readonly swapGeneration?: string;
    }
  | { readonly kind: "deferred" }
  | { readonly kind: "not-applicable" };

export interface PreparedUpdateHandle {
  readonly version: string;
  readonly downloadedFile: string;
  readonly method: InPlaceMethod;
  readonly targetPath: string;
  readonly targetDevIno: { readonly dev: number; readonly ino: number };
  readonly stagedPath: string;
  readonly stagedDevIno: { readonly dev: number; readonly ino: number };
  readonly stagingDir: string;
  readonly backupPath: string;
  readonly keepBackup: boolean;
  readonly relaunchKind: "open" | "exec";
  readonly relaunchPath: string;
  readonly oldRelaunchPath: string;
  readonly expectedSealSha256: string;
  readonly expectedTreeManifestSha256: string;
  readonly expectedCdHash?: string;
  readonly preStaged: boolean;
  readonly swapExchangeBin?: string;
  readonly preparedAtMs: number;
  readonly releaseStagingClaim: () => void;
}

export type PrepareUpdateOutcome =
  | { readonly kind: "prepared"; readonly handle: PreparedUpdateHandle }
  | { readonly kind: "not-applicable" };

export const SWAP_HELPER_LOG_FILENAME = "install-helper.log";
const PRE_EXTRACT_BUFFER_BYTES = 256 * 1024 * 1024; // 256 MiB
const PRE_EXTRACT_UNPACK_MULTIPLIER = 2.5;
const PRE_EXTRACT_SAFETY_MULTIPLIER = 1.2;

export class UpdateDiskSpaceError extends UpdateDiagnostic {
  readonly code = "ENOSPC";
  readonly requiredBytes: number;
  readonly availableBytes: number;
  constructor(requiredBytes: number, availableBytes: number, targetName: string) {
    super("updateDiagnostic77", {
      v1: `not enough free space next to ${targetName} (need ${Math.ceil(requiredBytes / (1024 * 1024))} MiB, have ${Math.floor(availableBytes / (1024 * 1024))} MiB)`,
    });
    this.requiredBytes = requiredBytes;
    this.availableBytes = availableBytes;
  }
}

/**
 * Clears group/other write bits on every directory and regular file under `root`, root included.
 * `tar --no-same-permissions` applies the process umask, and the Debian/Ubuntu default of 0002
 * yields a group-writable tree that every swap verifier (Rust, Python, Perl) refuses on purpose.
 * Symlinks are skipped (chmod would follow them). The tree sits inside the 0700 staging dir, so
 * no other user can swap entries during the walk.
 */
export async function clearGroupOtherWrite(root: string): Promise<void> {
  const pending = [root];
  while (pending.length > 0) {
    const path = pending.pop() as string;
    const info = await lstat(path);
    if (info.isSymbolicLink() || !(info.isDirectory() || info.isFile())) continue;
    if ((info.mode & 0o022) !== 0) await chmod(path, info.mode & 0o7755);
    if (info.isDirectory()) {
      for (const name of await readdir(path)) pending.push(join(path, name));
    }
  }
}

async function hashFileSha256(filePath: string): Promise<string> {
  const hash = createHash("sha256");
  const handle = await open(filePath, "r");
  const buf = Buffer.allocUnsafe(65_536);
  try {
    for (;;) {
      const { bytesRead } = await handle.read(buf, 0, buf.length, null);
      if (bytesRead === 0) break;
      hash.update(buf.subarray(0, bytesRead));
    }
  } finally {
    await handle.close();
  }
  return hash.digest("hex");
}

/**
 * Computes a complete deterministic recursive SHA-256 manifest over every file, directory, and symlink
 * inside `root` (matching the exact format verified by `SWAP_HELPER_SCRIPT` `verify_staged_integrity`).
 */
export async function computeTreeManifestSha256(root: string): Promise<string> {
  const rootInfo = await lstat(root);
  const lines: string[] = [];
  if (rootInfo.isFile()) {
    const digest = await hashFileSha256(root);
    lines.push(`F\t.\t${rootInfo.size}\t${digest}\n`);
  } else {
    const walk = async (dir: string, rel: string): Promise<void> => {
      const names = (await readdir(dir)).sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
      for (const name of names) {
        const full = join(dir, name);
        const childRel = rel === "" ? name : `${rel}/${name}`;
        const st = await lstat(full);
        if (st.isSymbolicLink()) {
          const target = await readlink(full);
          lines.push(`L\t${childRel}\t${target}\n`);
        } else if (st.isDirectory()) {
          lines.push(`D\t${childRel}\n`);
          await walk(full, childRel);
        } else if (st.isFile()) {
          const digest = await hashFileSha256(full);
          lines.push(`F\t${childRel}\t${st.size}\t${digest}\n`);
        } else {
          fail("the update contains an unsupported file type");
        }
      }
    };
    await walk(root, "");
  }
  const overall = createHash("sha256");
  for (const line of lines) overall.update(line, "utf8");
  return overall.digest("hex");
}

async function computeQuickSealSha256(root: string, method: InPlaceMethod): Promise<string> {
  const hash = createHash("sha256");
  if (method === "mac-dmg" || method === "mac-zip") {
    const plist = join(root, "Contents", "Info.plist");
    hash.update("plist:" + (await hashFileSha256(plist)) + "\n");
    const macosDir = join(root, "Contents", "MacOS");
    const bins = (await readdir(macosDir).catch(() => [])).sort();
    for (const bin of bins) {
      const p = join(macosDir, bin);
      const st = await lstat(p).catch(() => null);
      if (st?.isFile() && !st.isSymbolicLink()) {
        hash.update(`bin:${bin}:${await hashFileSha256(p)}\n`);
      }
    }
    return hash.digest("hex");
  }
  const st = await lstat(root);
  if (st.isFile()) return hashFileSha256(root);
  return computeTreeManifestSha256(root);
}

async function freeBytesOn(dir: string): Promise<number> {
  const info = await statfs(dir);
  return Number(info.bavail) * Number(info.bsize);
}

/** M8 / L1: Pre-extract disk space check BEFORE mounting DMG or unpacking archive. */
async function assertPreExtractDiskSpace(
  downloadedFile: string,
  updatesDir: string,
  targetPath: string,
  deps: InPlaceUpdateDeps,
): Promise<void> {
  const st = await lstat(downloadedFile);
  const estimatedUnpacked = Math.ceil(st.size * PRE_EXTRACT_UNPACK_MULTIPLIER);
  const required = Math.ceil(estimatedUnpacked * PRE_EXTRACT_SAFETY_MULTIPLIER) + PRE_EXTRACT_BUFFER_BYTES;
  const checkFree = deps.freeBytes ?? freeBytesOn;
  const freeUpdates = await checkFree(updatesDir);
  if (freeUpdates < required) {
    throw new UpdateDiskSpaceError(required, freeUpdates, basename(targetPath));
  }
  const targetParent = dirname(targetPath);
  const updatesDev = (await lstat(updatesDir).catch(() => null))?.dev;
  const targetDev = (await lstat(targetParent).catch(() => null))?.dev;
  if (updatesDev === undefined || targetDev === undefined || updatesDev !== targetDev) {
    const freeTarget = await checkFree(targetParent);
    if (freeTarget < required) {
      throw new UpdateDiskSpaceError(required, freeTarget, basename(targetPath));
    }
  }
}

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

export async function treeCoveredBy(oldRoot: string, newRoot: string): Promise<boolean> {
  const fresh = await listTree(newRoot);
  for (const [rel, kind] of await listTree(oldRoot)) {
    if (fresh.get(rel) !== kind) return false;
  }
  return true;
}

async function makeStagingDir(
  updatesDir: string,
  deps: InPlaceUpdateDeps,
  platform: NodeJS.Platform,
): Promise<{ readonly dir: string; readonly release: () => void }> {
  await mkdir(updatesDir, { recursive: true, mode: 0o700 });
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
    backup: keepBackup ? join(parent, name + ".previous-" + tag) : join(parent, "." + name + ".goat2-update-old-" + tag),
  };
}

export async function treeBytes(root: string): Promise<number> {
  const info = await lstat(root);
  if (!info.isDirectory()) return info.size;
  let total = 0;
  for (const entry of await readdir(root)) total += await treeBytes(join(root, entry));
  return total;
}

function stagingError(error: unknown, targetPath: string): unknown {
  if (error instanceof UpdateDiskSpaceError) return error;
  const code = (error as NodeJS.ErrnoException)?.code;
  if (code === "EROFS") return new UpdateDiagnostic("updateInstallReadOnlyVolume");
  if (code === "EACCES" || code === "EPERM") return new UpdateDiagnostic("updateInstallNeedsAdmin");
  if (code === "ENOSPC" || code === "EDQUOT") {
    return new UpdateDiagnostic("updateDiagnostic77", { v1: "not enough free space next to " + basename(targetPath) + " for the update" });
  }
  return error;
}

/**
 * Moves the verified update next to the installed app while GOAT still runs.
 * M3: Tries O(1) rename first; on EXDEV tries APFS clonefile (`cp -cRp`) on macOS before byte-copy;
 * strips `com.apple.quarantine` once pre-swap.
 */
export async function stageBesideTarget(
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
      const required = needed + Math.max(Math.ceil(needed / 10), 64 * 1024 * 1024);
      if (free < required) {
        throw new UpdateDiskSpaceError(required, free, basename(targetPath));
      }
      let cloned = false;
      if (platform === "darwin") {
        cloned = await deps.execFile("cp", ["-cRp", staged, newTmp]).then(() => true, () => false);
      }
      if (!cloned) {
        await cp(staged, newTmp, { recursive: true, verbatimSymlinks: true, preserveTimestamps: true, errorOnExist: true, force: false });
      }
      await rm(staged, { recursive: true, force: true });
    }
    if (platform === "darwin") {
      await deps.execFile("xattr", ["-dr", "com.apple.quarantine", newTmp]).catch(() => undefined);
    }
  } catch (error) {
    await rm(newTmp, { recursive: true, force: true }).catch(() => undefined);
    throw stagingError(error, targetPath);
  }
}

export async function resolveBundledSwapBin(
  platform: NodeJS.Platform,
  execPath: string,
  targetPath: string | undefined,
  deps: Pick<InPlaceUpdateDeps, "pathExists">,
): Promise<string | null> {
  const candidates =
    platform === "darwin"
      ? [
          ...(targetPath ? [join(targetPath, "Contents", "Resources", "bin", "goat2-host")] : []),
          join(dirname(execPath), "..", "Resources", "bin", "goat2-host"),
          join(dirname(execPath), "goat2-host"),
        ]
      : [
          join(dirname(execPath), "resources", "bin", "goat2-host"),
          join(dirname(execPath), "goat2-host"),
        ];
  const exists = deps.pathExists ?? ((p: string) => access(p, constants.X_OK).then(() => true, () => false));
  for (const candidate of candidates) {
    if (await exists(candidate)) return candidate;
  }
  return null;
}

/** Copies the bundled goat2-host into the staging folder, where the swap helper runs it. */
async function stageSwapExchangeBin(
  platform: "darwin" | "linux",
  execPath: string,
  targetPath: string,
  stagingDir: string,
  deps: InPlaceUpdateDeps,
): Promise<string | undefined> {
  const hostBin = await resolveBundledSwapBin(platform, execPath, targetPath, deps);
  if (hostBin === null) return undefined;
  const copied = join(stagingDir, "goat2-swap-exchange");
  await copyFile(hostBin, copied);
  await chmod(copied, 0o700);
  return copied;
}

export async function exchangeAvailable(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
  deps: Pick<InPlaceUpdateDeps, "execFile" | "pathExists">,
  execPath?: string,
  targetPath?: string,
): Promise<boolean> {
  const executable = (path: string) => access(path, constants.X_OK).then(() => true, () => false);
  if (execPath !== undefined && (await resolveBundledSwapBin(platform, execPath, targetPath, deps)) !== null) {
    return true;
  }
  if (platform === "darwin") return executable("/usr/bin/perl");
  for (const dir of (env["PATH"] ?? "/usr/bin:/bin").split(":")) {
    if (dir.length > 0 && isAbsolute(dir) && (await executable(join(dir, "python3")))) return true;
  }
  const help = await deps.execFile("mv", ["--help"]).catch(() => null);
  if (help !== null && help.stdout.includes("--exchange")) return true;
  return false;
}

export function selectInPlaceMethod(platform: NodeJS.Platform, downloadedFile: string): InPlaceMethod | null {
  const name = basename(downloadedFile).toLowerCase();
  if (platform === "darwin") {
    if (name.endsWith(".dmg")) return "mac-dmg";
    if (name.endsWith(".zip")) return "mac-zip";
    return null;
  }
  if (platform === "linux") {
    if (name.endsWith(".appimage")) return "linux-appimage";
    if (name.endsWith(".tar.gz")) return "linux-tarball";
    return null;
  }
  if (platform === "win32") {
    if (name.endsWith(".exe")) return "windows-installer";
    return null;
  }
  return null;
}

/**
 * Phase 1 — Background Pre-Staging (`prepareInPlaceUpdate`).
 * Runs mount/extract/verify/pre-place (or Windows pre-quit Authenticode verification) while the app
 * remains interactive, returning a sealed `PreparedUpdateHandle`.
 */
export async function prepareInPlaceUpdate(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
): Promise<PrepareUpdateOutcome> {
  try {
    return await prepareInPlaceUpdateInner(request, deps);
  } catch (error) {
    if ((error as NodeJS.ErrnoException)?.code === "EROFS") throw new UpdateDiagnostic("updateInstallReadOnlyVolume");
    throw error;
  }
}

async function prepareInPlaceUpdateInner(
  request: InPlaceUpdateRequest,
  deps: InPlaceUpdateDeps,
): Promise<PrepareUpdateOutcome> {
  const method = selectInPlaceMethod(request.platform, request.downloadedFile);
  if (method === null) return { kind: "not-applicable" };

  if (method === "windows-installer") {
    request.onStagingPhase?.("verifying_signature");
    const identity = resolveWindowsInstallIdentity(request.expectedBundleId, request.execPath);
    assertDefaultInstallFolder(request.execPath, identity, request.env);
    await verifyWindowsInstallerAuthenticode(request.execPath, request.downloadedFile, request.env, deps);
    const setupStat = await lstat(request.downloadedFile);
    const targetStat = await lstat(request.execPath).catch(() => setupStat);
    const seal = await hashFileSha256(request.downloadedFile);
    const treeManifest = await computeTreeManifestSha256(request.downloadedFile);
    return {
      kind: "prepared",
      handle: {
        version: request.expectedVersion ?? "unknown",
        downloadedFile: request.downloadedFile,
        method,
        targetPath: win32.dirname(request.execPath),
        targetDevIno: { dev: targetStat.dev, ino: targetStat.ino },
        stagedPath: request.downloadedFile,
        stagedDevIno: { dev: setupStat.dev, ino: setupStat.ino },
        stagingDir: "",
        backupPath: "",
        keepBackup: false,
        relaunchKind: "exec",
        relaunchPath: request.execPath,
        oldRelaunchPath: request.execPath,
        expectedSealSha256: seal,
        expectedTreeManifestSha256: treeManifest,
        preStaged: true,
        preparedAtMs: Date.now(),
        releaseStagingClaim: () => undefined,
      },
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
    targetPath = await resolveAppImageTarget(request.env["APPIMAGE"], request.env["APPDIR"]);
    relaunchKind = "exec";
    relaunchPath = targetPath;
  } else {
    linuxTarball = await resolveLinuxTarballTarget(request.execPath);
    targetPath = linuxTarball.targetDir;
    relaunchKind = "exec";
    relaunchPath = join(targetPath, linuxTarball.exeName);
  }

  let oldRelaunchPath = relaunchPath;
  if (linuxTarball !== null) {
    const oldWrapper = join(targetPath, linuxTarball.exeName + ".sh");
    const info = await lstat(oldWrapper).catch(() => null);
    if (info !== null && info.isFile() && !info.isSymbolicLink() && (info.mode & 0o100) !== 0) oldRelaunchPath = oldWrapper;
  }

  await sweepSwapSiblings(targetPath, request.updatesDir);
  await mkdir(request.updatesDir, { recursive: true, mode: 0o700 });
  // M8 / L1: Pre-extract free-space check BEFORE mounting or unpacking!
  await assertPreExtractDiskSpace(request.downloadedFile, request.updatesDir, targetPath, deps);

  const { dir: stagingDir, release: releaseStaging } = await makeStagingDir(request.updatesDir, deps, request.platform);
  let keepBackup = false;
  let besideTarget: string | null = null;
  let expectedCdHash: string | undefined;
  let swapExchangeBin: string | undefined;
  try {
    let staged: string;
    if (method === "mac-dmg" || method === "mac-zip") {
      staged = await stageMacApp(request, deps, stagingDir, method);
      // Clear any group/other write bits (0o022) before codesign verify so swap verifiers never reject umask 0002 entries.
      await clearGroupOtherWrite(staged);
      const verified = await verifyMacApp(request, deps, targetPath, staged);
      expectedCdHash = verified.cdHash;
      // Copy bundled goat2-host into $STAGING so macOS swap verification uses dirfd + openat + fstat + renameatx_np natively.
      swapExchangeBin = await stageSwapExchangeBin("darwin", request.execPath, targetPath, stagingDir, deps);
    } else if (method === "linux-appimage") {
      request.onStagingPhase?.("extracting");
      staged = join(stagingDir, basename(targetPath));
      await copyFile(request.downloadedFile, staged);
      await chmod(staged, 0o755);
      await assertLinuxElfArch(staged, request.arch ?? process.arch);
    } else {
      request.onStagingPhase?.("extracting");
      const extractDir = join(stagingDir, "x");
      await mkdir(extractDir, { mode: 0o700 });
      try {
        await validateLinuxArchive(deps, request.downloadedFile);
        await deps.execFile("tar", ["-xzf", request.downloadedFile, "--no-same-owner", "--no-same-permissions", "-C", extractDir]);
      } catch {
        fail("could not unpack the update archive");
      }
      staged = await findSingleTopLevel(extractDir, (name) => !name.startsWith("."), "app folder");
      request.onStagingPhase?.("verifying_signature");
      await assertTreeContained(staged);
      await clearGroupOtherWrite(staged);
      const exeName = (linuxTarball as { readonly exeName: string }).exeName;
      const exePath = join(staged, exeName);
      const exeInfo = await lstat(exePath).catch(() => null);
      if (exeInfo === null || exeInfo.isSymbolicLink() || !exeInfo.isFile() || (exeInfo.mode & 0o100) === 0) {
        fail("the update does not contain " + exeName + " (wrong channel or platform)");
      }
      await assertLinuxElfArch(exePath, request.arch ?? process.arch);
      keepBackup = !(await treeCoveredBy(targetPath, staged));
      const wrapper = join(staged, exeName + ".sh");
      const wrapperInfo = await lstat(wrapper).catch(() => null);
      if (wrapperInfo !== null && wrapperInfo.isFile() && !wrapperInfo.isSymbolicLink() && (wrapperInfo.mode & 0o100) !== 0) {
        relaunchPath = join(targetPath, exeName + ".sh");
      }
      // L2: Copy bundled goat2-host into $STAGING so minimal distros without python3/mv --exchange can still atomic-swap.
      swapExchangeBin = await stageSwapExchangeBin("linux", request.execPath, targetPath, stagingDir, deps);
    }

    if (
      method !== "linux-appimage" &&
      !(await (deps.canExchange ?? (() => exchangeAvailable(request.platform, request.env, deps, request.execPath, targetPath)))())
    ) {
      fail("this system cannot replace the app folder atomically (macOS needs /usr/bin/perl, Linux python3, coreutils 9.5, or bundled goat2-host); install the update by hand");
    }

    request.onStagingPhase?.("preplacing");
    const { newTmp, backup } = swapSidePaths(targetPath, keepBackup);
    await stageBesideTarget(staged, newTmp, targetPath, request.platform, deps);
    besideTarget = newTmp;

    const targetStat = await lstat(targetPath);
    const stagedStat = await lstat(newTmp);
    const expectedSealSha256 = await computeQuickSealSha256(newTmp, method);
    const expectedTreeManifestSha256 = await computeTreeManifestSha256(newTmp);

    // Durable prepared claim inside stagingDir so sweepSwapSiblings respects this live handle.
    await writeFile(
      join(stagingDir, PREPARED_CLAIM_FILENAME),
      JSON.stringify({ ownerPid: request.processId, version: request.expectedVersion ?? "unknown", stagedPath: newTmp }) + "\n",
      { mode: 0o600 },
    );

    request.onStagingPhase?.("cleaning");
    return {
      kind: "prepared",
      handle: {
        version: request.expectedVersion ?? "unknown",
        downloadedFile: request.downloadedFile,
        method,
        targetPath,
        targetDevIno: { dev: targetStat.dev, ino: targetStat.ino },
        stagedPath: newTmp,
        stagedDevIno: { dev: stagedStat.dev, ino: stagedStat.ino },
        stagingDir,
        backupPath: backup,
        keepBackup,
        relaunchKind,
        relaunchPath,
        oldRelaunchPath,
        expectedSealSha256,
        expectedTreeManifestSha256,
        ...(expectedCdHash !== undefined ? { expectedCdHash } : {}),
        preStaged: true,
        ...(swapExchangeBin !== undefined ? { swapExchangeBin } : {}),
        preparedAtMs: Date.now(),
        releaseStagingClaim: releaseStaging,
      },
    };
  } catch (error) {
    if (besideTarget !== null) await rm(besideTarget, { recursive: true, force: true }).catch(() => undefined);
    await rm(stagingDir, { recursive: true, force: true }).catch(() => undefined);
    releaseStaging();
    throw error;
  }
}
