#!/usr/bin/env node
// Packages GOAT 2 Linux (x64/arm64) and Windows (x64/arm64) release artifacts:
//   - Server core archive: goat2-host-linux-<arch>.tar.gz | goat2-host-windows-<arch>.zip: the four binaries plus
//     everything a headless host needs beside them (rt.requiredServerArchiveEntries): the engine, forge and browser
//     helper deploy trees (link-free), the pinned Node they run on and herdr-core hc, from --server-runtime-dir
//     (scripts/release/fetch-server-runtime.ts). --host-only builds just this archive (fleet and dev builds).
//   - Desktop package:     GOAT-2-<channel>-<ver>-<sha12>-linux-<arch>.tar.gz
//                        | GOAT-2-<channel>-<ver>-<sha12>-win-<arch>-setup.exe
import { chmod, copyFile, cp, lstat, mkdir, mkdtemp, readdir, readFile, realpath, rename, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import * as rt from "./release-types.ts";
import type { CommandRunner, CrossArch, CrossPlatform, ReleaseChannel, RuntimeManifest } from "./release-types.ts";
import { assertDesktopFuses, fuseDesktopExecutable } from "./desktop-fuses.ts";
import { inspectElfArch, inspectPeMachine } from "./verify-binary-format.ts";

export interface PackagePlatformReleaseOptions {
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly channel: ReleaseChannel;
  readonly version: string;
  readonly sha: string;
  readonly binDir: string;
  readonly outputDir: string;
  /** fetch-server-runtime.ts output: node/ and, where the target ships it, hc and herdr-core/. */
  readonly serverRuntimeDir: string;
  /** Verified pinned cua-driver directory (defaults to serverRuntimeDir when omitted). */
  readonly cuaDriverDir?: string;
  /** Opt-in Linux CUA bundling toggle (defaults to parseIncludeLinuxCuaEnv(), i.e. false unless GOAT2_BUNDLE_LINUX_CUA=1). */
  readonly includeLinuxCua?: boolean;
  /** Build only the server core archive (no Electron, web or desktop build needed). */
  readonly hostOnly?: boolean;
  readonly publicKeyFile?: string;
  readonly repoRoot?: string;
  readonly electronDist?: string;
  readonly branch?: string;
  readonly builtAt?: string;
}

export interface PackagePlatformReleaseResult {
  readonly platform: CrossPlatform;
  readonly arch: CrossArch;
  readonly shortSha: string;
  readonly hostArchivePath: string;
  readonly desktopPackagePath: string | null;
}

export function expectedBinariesForPlatform(platform: CrossPlatform): readonly string[] {
  return platform === "windows" ? rt.GOAT2_CLI_BINARIES.map((name) => `${name}.exe`) : [...rt.GOAT2_CLI_BINARIES];
}

async function assertRegularFile(filePath: string, label: string): Promise<void> {
  let info;
  try {
    info = await lstat(filePath);
  } catch {
    throw new Error(`Missing required file for ${label}: ${filePath}`);
  }
  if (info.isSymbolicLink() || !info.isFile()) {
    throw new Error(`Expected regular file (not symlink) for ${label}: ${filePath}`);
  }
}

async function assertPlatformBinaryArch(
  filePath: string,
  platform: CrossPlatform,
  arch: CrossArch,
  label: string,
): Promise<void> {
  if (platform === "linux") {
    const res = await inspectElfArch(filePath);
    if (!res.ok) throw new Error(`Invalid ELF binary for ${label}: ${res.error}`);
    if (res.arch !== arch) {
      throw new Error(`ELF architecture mismatch for ${label}: expected ${arch}, got ${res.arch}`);
    }
    return;
  }
  const res = await inspectPeMachine(filePath);
  if (!res.ok) throw new Error(`Invalid PE binary for ${label}: ${res.error}`);
  if (res.machine !== arch) {
    throw new Error(`PE architecture mismatch for ${label}: expected ${arch}, got ${res.machine}`);
  }
}

async function pathExists(targetPath: string): Promise<boolean> {
  try {
    await stat(targetPath);
    return true;
  } catch {
    return false;
  }
}

async function resolveElectronDistDir(repoRoot: string, override?: string): Promise<string> {
  if (override !== undefined) {
    const resolved = resolve(override);
    if (!(await pathExists(resolved))) {
      throw new Error(`Specified --electron-dist directory does not exist: ${resolved}`);
    }
    return resolved;
  }
  const candidates = [
    join(repoRoot, "apps", "desktop", "node_modules", "electron", "dist"),
    join(repoRoot, "node_modules", "electron", "dist"),
  ];
  for (const candidate of candidates) {
    if (await pathExists(candidate)) return candidate;
  }
  throw new Error(`Could not locate Electron dist/ directory under ${repoRoot}`);
}

function isPathInsideBoundary(targetPath: string, boundaryRoot: string): boolean {
  return targetPath === boundaryRoot || targetPath.startsWith(`${boundaryRoot}${sep}`);
}

export async function copyLinkFreeHelperTree(
  srcDir: string,
  destDir: string,
  boundaryRoot: string,
  label: string,
): Promise<void> {
  const canonicalBoundary = await realpath(boundaryRoot);
  const canonicalStart = await realpath(srcDir);
  if (!isPathInsideBoundary(canonicalStart, canonicalBoundary)) {
    throw new Error(`${label}: source directory escapes helper root: ${srcDir}`);
  }
  const walk = async (curSrc: string, curDest: string, inDotBin: boolean): Promise<void> => {
    await mkdir(curDest, { recursive: true });
    const entries = await readdir(curSrc, { withFileTypes: true });
    for (const entry of entries) {
      const srcPath = join(curSrc, entry.name);
      const destPath = join(curDest, entry.name);
      const rel = relative(canonicalBoundary, srcPath);
      if (entry.isSymbolicLink()) {
        let resolved: string;
        try {
          resolved = await realpath(srcPath);
        } catch {
          throw new Error(`${label}: broken symlink in Windows helper tree: ${rel}`);
        }
        if (!isPathInsideBoundary(resolved, canonicalBoundary)) {
          throw new Error(`${label}: symlink escape outside helper root in Windows helper tree: ${rel}`);
        }
        const targetInfo = await stat(resolved);
        // Reject package/directory symlinks (isolated pnpm store layouts) because dereferencing
        // them breaks Node sibling module resolution; helpers must be staged hoisted.
        if (!inDotBin || !targetInfo.isFile()) {
          throw new Error(
            `${label}: helper deploy must be link-free (stage with GOAT2_HELPER_NODE_LINKER=hoisted); found symlink: ${rel}`,
          );
        }
        await copyFile(resolved, destPath);
      } else if (entry.isDirectory()) {
        await walk(srcPath, destPath, inDotBin || entry.name === ".bin");
      } else if (entry.isFile()) {
        await copyFile(srcPath, destPath);
      } else {
        throw new Error(`${label}: unsupported entry type in Windows helper tree: ${rel}`);
      }
    }
  };
  await walk(srcDir, destDir, basename(srcDir) === ".bin");
}

async function copyHelperDeploy(
  srcDir: string,
  destDir: string,
  label: string,
  requireLinkFree: boolean,
): Promise<void> {
  if (!(await pathExists(srcDir))) {
    throw new Error(`Missing staged ${label} directory: ${srcDir}`);
  }
  await mkdir(destDir, { recursive: true });
  await assertRegularFile(join(srcDir, "package.json"), `${label}/package.json`);
  await copyFile(join(srcDir, "package.json"), join(destDir, "package.json"));
  for (const sub of ["dist", "node_modules"] as const) {
    const srcSub = join(srcDir, sub);
    if (!(await pathExists(srcSub))) {
      throw new Error(`Missing ${label}/${sub}: ${srcSub}`);
    }
    if (requireLinkFree) {
      await copyLinkFreeHelperTree(srcSub, join(destDir, sub), srcDir, label);
    } else {
      await cp(srcSub, join(destDir, sub), { recursive: true, verbatimSymlinks: true });
    }
  }
}

function escapeNsisString(value: string): string {
  return value.replaceAll("$", "$$").replaceAll('"', "$\\\"").replaceAll("\r", "").replaceAll("\n", "");
}

export interface WindowsUninstallInventory {
  readonly files: readonly string[];
  readonly dirs: readonly string[];
}

export async function collectWindowsUninstallInventory(stageDir: string): Promise<WindowsUninstallInventory> {
  const root = resolve(stageDir);
  const files: string[] = [];
  const dirs: string[] = [];
  const walk = async (dir: string): Promise<void> => {
    const entries = await readdir(dir, { withFileTypes: true });
    for (const entry of entries) {
      const fullPath = join(dir, entry.name);
      const rel = relative(root, fullPath).split("/").join("\\");
      if (entry.isSymbolicLink()) {
        throw new Error(`Windows staging directory contains unsupported symlink: ${rel}`);
      }
      if (entry.isDirectory()) {
        dirs.push(rel);
        await walk(fullPath);
      } else if (entry.isFile()) {
        files.push(rel);
      }
    }
  };
  await walk(root);
  files.sort((a, b) => a.localeCompare(b));
  // Remove deepest subdirectories first so non-recursive RMDir only deletes empty owned dirs.
  dirs.sort((a, b) => {
    const depthDiff = b.split("\\").length - a.split("\\").length;
    return depthDiff !== 0 ? depthDiff : a.localeCompare(b);
  });
  return { files, dirs };
}

/** Marks a folder beside the install as made by this installer, so a later run may empty it. */
export const WINDOWS_UPDATE_FOLDER_MARKER = ".goat2-update-folder";

export function buildWindowsNsisScript(params: {
  readonly appName: string;
  readonly exeName: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly stageDir: string;
  readonly outputExePath: string;
  readonly uninstallInventory: WindowsUninstallInventory;
}): string {
  const appName = escapeNsisString(params.appName);
  const exeName = escapeNsisString(params.exeName);
  const version = escapeNsisString(params.version);
  const stageDir = escapeNsisString(params.stageDir);
  const outputExePath = escapeNsisString(params.outputExePath);
  const regKey = params.channel === "nightly" ? "GOAT2Nightly" : "GOAT2";
  const deleteFileLines = params.uninstallInventory.files.map(
    (rel) => `  Delete "$INSTDIR\\${escapeNsisString(rel)}"`,
  );
  const removeDirLines = params.uninstallInventory.dirs.map(
    (rel) => `  RMDir "$INSTDIR\\${escapeNsisString(rel)}"`,
  );
  const uninstallKey = `Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${regKey}`;
  const defaultInstallDir = `$LOCALAPPDATA\\Programs\\${appName}`;
  const registryLines = (displayVersion: string): string[] => [
    `  CreateShortcut "$SMPROGRAMS\\${appName}.lnk" "$INSTDIR\\${exeName}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "DisplayName" "${appName}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "DisplayVersion" "${displayVersion}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "Publisher" "GOAT"`,
    `  WriteRegStr HKCU "${uninstallKey}" "InstallLocation" "$INSTDIR"`,
    `  WriteRegStr HKCU "${uninstallKey}" "DisplayIcon" "$INSTDIR\\${exeName}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "UninstallString" "$\\"$INSTDIR\\Uninstall.exe$\\""`,
    `  WriteRegStr HKCU "${uninstallKey}" "QuietUninstallString" "$\\"$INSTDIR\\Uninstall.exe$\\" /S"`,
    `  WriteRegDWORD HKCU "${uninstallKey}" "NoModify" 1`,
    `  WriteRegDWORD HKCU "${uninstallKey}" "NoRepair" 1`,
  ];
  // A folder of GOAT files is emptied by the uninstaller inside it, which deletes exactly the files of the version
  // that wrote it (_?= runs it in place on that folder); files it does not know stay, and so does the folder.
  const removeWithOwnUninstaller = (dir: string, label: string): string[] => [
    `  IfFileExists "${dir}\\Uninstall.exe" 0 goat2_${label}_rmdir`,
    `  ExecWait '"${dir}\\Uninstall.exe" /S _?=${dir}'`,
    `  Delete "${dir}\\Uninstall.exe"`,
    `goat2_${label}_rmdir:`,
    `  Delete "${dir}\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    `  RMDir "${dir}"`,
  ];
  // A folder beside the install is only touched when an earlier run of this installer marked it as its own.
  const removeOwnedLeftover = (dir: string, label: string): string[] => [
    `  IfFileExists "${dir}\\${WINDOWS_UPDATE_FOLDER_MARKER}" 0 goat2_${label}_kept`,
    ...removeWithOwnUninstaller(dir, label),
    `goat2_${label}_kept:`,
  ];
  const markFolder = (dir: string): string[] => [
    `  FileOpen $R8 "${dir}\\${WINDOWS_UPDATE_FOLDER_MARKER}" w`,
    "  FileClose $R8",
  ];
  // Every failure path: an older uninstaller run above may have removed the uninstall entry and shortcut of the
  // install that stays, so they are written again for the version that was installed ($R9), then it exits.
  const failLines = (label: string, code: number, message: string, cleanup: readonly string[]): string[] => [
    `goat2_${label}:`,
    '  SetOutPath "$TEMP"',
    ...cleanup,
    `  StrCmp $R9 "" goat2_${label}_exit`,
    ...registryLines("$R9"),
    `goat2_${label}_exit:`,
    `  MessageBox MB_OK|MB_ICONSTOP "${escapeNsisString(message)}" /SD IDOK`,
    `  SetErrorLevel ${code}`,
    "  Quit",
  ];
  const unchanged = "Your installed version was not changed.";
  return [
    "Unicode True",
    `Name "${appName}"`,
    `OutFile "${outputExePath}"`,
    `InstallDir "${defaultInstallDir}"`,
    // An update (/S, no /D=) goes where the app is installed, never into a second copy.
    `InstallDirRegKey HKCU "${uninstallKey}" "InstallLocation"`,
    "RequestExecutionLevel user",
    // Nightly builds use solid zlib (~45s vs ~8.8m for single-threaded solid lzma on hosted Windows runners);
    // stable releases retain solid lzma for smallest installer size.
    params.channel === "stable" ? "SetCompressor /SOLID lzma" : "SetCompressor /SOLID zlib",
    "",
    // Updates (the desktop updater runs this setup with /S after GOAT quit, apps/desktop/src/updates/
    // windowsUpdateInstaller.ts) replace the default per-user folder as a whole: the new tree is unpacked beside it,
    // the old folder is renamed aside (Windows refuses while any file in it is in use), the new one renamed in, and
    // the old folder is emptied by its own uninstaller. No file of the old version survives, the uninstall list
    // matches what is installed, and every failure leaves the old install as it was. A folder chosen with /D= may
    // hold other files and cannot be swapped, so an update over it is refused. Nothing is ever deleted recursively,
    // and a folder beside the install is only touched when it carries this installer's marker. Exit codes:
    // 3 unpack failed, 4 a file of the install is in use, 5 the swap failed (old install restored), 6 a folder of an
    // earlier update is in the way, 7 the old install could not be moved back (it is registered where it now is),
    // 8 the install is in a custom folder.
    'Section "Install"',
    "  SetRegView 64",
    '  SetOutPath "$TEMP"',
    `  ReadRegStr $R9 HKCU "${uninstallKey}" "DisplayVersion"`,
    `  IfFileExists "$INSTDIR\\${exeName}" 0 goat2_fresh`,
    `  StrCmp "$INSTDIR" "${defaultInstallDir}" goat2_update goat2_custom`,
    "goat2_fresh:",
    '  SetOutPath "$INSTDIR"',
    `  File /r "${stageDir}\\*.*"`,
    '  WriteUninstaller "$INSTDIR\\Uninstall.exe"',
    "  Goto goat2_registry",
    "goat2_update:",
    ...removeOwnedLeftover("$INSTDIR.update-new", "clear_new"),
    ...removeOwnedLeftover("$INSTDIR.update-old", "clear_old"),
    '  IfFileExists "$INSTDIR.update-new\\*.*" goat2_leftover',
    '  IfFileExists "$INSTDIR.update-old\\*.*" goat2_leftover',
    "  ClearErrors",
    '  SetOutPath "$INSTDIR.update-new"',
    // The marker and the uninstaller first, so an interrupted unpack leaves a folder the next run can empty.
    ...markFolder("$INSTDIR.update-new"),
    '  WriteUninstaller "$INSTDIR.update-new\\Uninstall.exe"',
    `  File /r "${stageDir}\\*.*"`,
    "  IfErrors goat2_unpack_failed",
    // The installer's own working folder must not sit inside either folder being renamed.
    '  SetOutPath "$TEMP"',
    // Marks the old folder before it moves aside, so a later run knows it may empty it. Best effort: without the
    // marker a leftover old folder only stops the next update (exit 6).
    ...markFolder("$INSTDIR"),
    "  ClearErrors",
    '  Rename "$INSTDIR" "$INSTDIR.update-old"',
    "  IfErrors goat2_in_use",
    '  Rename "$INSTDIR.update-new" "$INSTDIR"',
    "  IfErrors goat2_swap_failed",
    `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    ...removeWithOwnUninstaller("$INSTDIR.update-old", "drop_old"),
    "  Goto goat2_registry",
    ...failLines(
      "custom",
      8,
      `${params.appName} is installed in a custom folder that an update cannot replace safely. Uninstall it and run this installer again. ${unchanged}`,
      [],
    ),
    ...failLines(
      "leftover",
      6,
      `A folder named "${params.appName}.update-new" or "${params.appName}.update-old" is next to the install folder. Move it away and run this installer again. ${unchanged}`,
      [],
    ),
    ...failLines(
      "unpack_failed",
      3,
      `Could not unpack ${params.appName}. ${unchanged}`,
      removeWithOwnUninstaller("$INSTDIR.update-new", "unpack_failed_new"),
    ),
    ...failLines("in_use", 4, `${params.appName} is still running. Close it and run this installer again. ${unchanged}`, [
      `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
      ...removeWithOwnUninstaller("$INSTDIR.update-new", "in_use_new"),
    ]),
    "goat2_swap_failed:",
    "  ClearErrors",
    '  Rename "$INSTDIR.update-old" "$INSTDIR"',
    "  IfErrors goat2_restore_failed",
    ...failLines("swap_restored", 5, `Could not replace ${params.appName}. ${unchanged}`, [
      `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
      ...removeWithOwnUninstaller("$INSTDIR.update-new", "swap_failed_new"),
    ]),
    // The old app is complete but stuck beside its folder: register it where it is, so the updater (which starts the
    // app found through InstallLocation) and the Start menu still reach it. The new version stays unpacked beside it.
    "goat2_restore_failed:",
    '  StrCpy $INSTDIR "$INSTDIR.update-old"',
    // It is the registered install now: never a leftover a later run may empty.
    `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    ...failLines(
      "restore_failed_exit",
      7,
      `Could not move ${params.appName} back into its folder. It still works from the folder "${params.appName}.update-old"; reinstall it to move it back.`,
      [],
    ),
    "goat2_registry:",
    '  SetOutPath "$INSTDIR"',
    ...registryLines(version),
    "SectionEnd",
    "",
    'Section "Uninstall"',
    "  SetRegView 64",
    // Only the registered install owns the uninstall entry and the shortcut: the updater runs this uninstaller on
    // a folder beside the install (_?=) and must leave both to the install that stays.
    `  ReadRegStr $0 HKCU "${uninstallKey}" "InstallLocation"`,
    '  StrCmp $0 "" goat2_un_owner 0',
    "  StrCmp $0 $INSTDIR goat2_un_owner goat2_un_files",
    "goat2_un_owner:",
    `  Delete "$SMPROGRAMS\\${appName}.lnk"`,
    `  DeleteRegKey HKCU "${uninstallKey}"`,
    "goat2_un_files:",
    '  Delete "$INSTDIR\\Uninstall.exe"',
    `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    ...deleteFileLines,
    ...removeDirLines,
    '  RMDir "$INSTDIR"',
    "SectionEnd",
    "",
  ].join("\n");
}

export function linuxDesktopWrapperName(channel: ReleaseChannel): string {
  return channel === "nightly" ? "goat2-desktop-nightly.sh" : "goat2-desktop.sh";
}

export function buildLinuxDesktopWrapper(exeName: string): string {
  return [
    "#!/usr/bin/env sh",
    'script="$0"',
    'while [ -L "$script" ]; do',
    '  dir=$(CDPATH= cd "$(dirname "$script")" && pwd)',
    '  target=$(readlink "$script")',
    '  case "$target" in /*) script="$target" ;; *) script="$dir/$target" ;; esac',
    "done",
    'dir=$(CDPATH= cd "$(dirname "$script")" && pwd) || exit 1',
    'helper="$dir/chrome-sandbox"',
    // Match GOAT 1's helper check. Probe as the invoking user because sysctls alone miss per-process restrictions.
    'if ! { [ -f "$helper" ] && [ -x "$helper" ] && [ "$(stat -Lc %u:%a -- "$helper" 2>/dev/null)" = 0:4755 ]; }; then',
    '  if command -v unshare >/dev/null && ! unshare --user --map-root-user /bin/true 2>/dev/null; then',
    '    echo "GOAT 2: chrome-sandbox is not configured and user namespaces are restricted. Starting Electron with --no-sandbox." >&2',
    '    set -- --no-sandbox "$@"',
    '  fi',
    'fi',
    `exec "$dir/${exeName}" "$@"`,
    "",
  ].join("\n");
}

export function buildLinuxDesktopEntry(params: {
  readonly appName: string;
  readonly exeName: string;
  readonly channel: ReleaseChannel;
}): string {
  const wrapperName = linuxDesktopWrapperName(params.channel);
  return [
    `# Extract the tarball and add its directory to PATH, or replace Exec=/TryExec= with the full path to ${wrapperName}.`,
    "[Desktop Entry]",
    "Type=Application",
    `Name=${params.appName}`,
    "Comment=GOAT 2 Desktop",
    `Exec=${wrapperName} %U`,
    `TryExec=${wrapperName}`,
    "Icon=icon",
    "Terminal=false",
    "Categories=Development;Utility;",
    `StartupWMClass=${params.appName}`,
    `X-GOAT2-Binary=${params.exeName}`,
    `X-GOAT2-Channel=${params.channel}`,
    "",
  ].join("\n");
}

async function assertNoSymlinks(root: string, label: string): Promise<void> {
  const walk = async (dir: string): Promise<void> => {
    for (const entry of await readdir(dir, { withFileTypes: true })) {
      const full = join(dir, entry.name);
      if (entry.isSymbolicLink()) throw new Error(`${label} contains a symlink: ${relative(root, full)}`);
      if (entry.isDirectory()) await walk(full);
    }
  };
  await walk(root);
}

/** Stages verified pinned cua-driver binaries and companions into `destDir` (server root or desktop resources/bin). */
async function stageCuaDriverPieces(
  destDir: string,
  options: {
    readonly platform: CrossPlatform;
    readonly arch: CrossArch;
    readonly cuaDriverDir: string;
    readonly labelPrefix: string;
    readonly includeLinuxCua?: boolean;
  },
): Promise<void> {
  const cuaOptions = { includeLinuxCua: options.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv() };
  const entries = rt.serverCuaDriverEntries(options.platform, cuaOptions);
  if (entries.length === 0) return; // not a CUA_DRIVER_BUNDLE_PLATFORMS target (server-archive-layout.ts)
  const srcRoot = resolve(options.cuaDriverDir);
  if (!(await pathExists(srcRoot))) throw new Error(`Missing --cua-driver-dir: ${srcRoot}`);
  const binaries = new Set(rt.serverCuaDriverBinaries(options.platform, cuaOptions));
  for (const rel of entries) {
    const src = join(srcRoot, rel);
    await assertRegularFile(src, `${options.labelPrefix} ${rel}`);
    const dest = join(destDir, rel);
    await mkdir(dirname(dest), { recursive: true });
    await copyFile(src, dest);
    if (binaries.has(rel)) {
      await assertPlatformBinaryArch(dest, options.platform, options.arch, `${options.labelPrefix} ${rel}`);
      if (options.platform === "linux") await chmod(dest, 0o755);
    } else if (options.platform === "linux" && rel === "wayland-helper/install.sh") {
      await chmod(dest, 0o755);
    }
  }
}

/** Copies the helpers and the runtime into the server archive stage and checks every required entry is there. */
async function stageServerPieces(
  stageDir: string,
  options: {
    readonly platform: CrossPlatform;
    readonly arch: CrossArch;
    readonly repoRoot: string;
    readonly serverRuntimeDir: string;
    readonly cuaDriverDir?: string;
    readonly includeLinuxCua?: boolean;
  },
): Promise<void> {
  for (const helper of rt.serverHelpersForTarget(options.platform, options.arch)) {
    await copyHelperDeploy(join(options.repoRoot, "build", `${helper}-deploy`), join(stageDir, helper), helper, true);
  }
  const runtimeDir = resolve(options.serverRuntimeDir);
  if (!(await pathExists(runtimeDir))) throw new Error(`Missing --server-runtime-dir: ${runtimeDir}`);
  await copyLinkFreeHelperTree(join(runtimeDir, "node"), join(stageDir, "node"), runtimeDir, "server runtime node");
  const nodeRel = rt.serverNodeRelPath(options.platform);
  await assertPlatformBinaryArch(join(stageDir, nodeRel), options.platform, options.arch, `server runtime ${nodeRel}`);
  if (options.platform === "linux") await chmod(join(stageDir, nodeRel), 0o755);

  const ortRel = rt.serverOrtRelPath(options.platform);
  if (ortRel !== null) {
    const ortSrc = join(runtimeDir, ortRel);
    await assertRegularFile(ortSrc, `ONNX Runtime ${ortRel}`);
    const ortDest = join(stageDir, ortRel);
    await copyFile(ortSrc, ortDest);
    await assertPlatformBinaryArch(ortDest, options.platform, options.arch, `server runtime ${ortRel}`);
    if (options.platform === "linux") await chmod(ortDest, 0o755);
  }

  const hcRel = rt.serverHcRelPath(options.platform);
  const hcSrc = join(runtimeDir, hcRel);
  await assertRegularFile(hcSrc, `herdr-core ${hcRel}`);
  const hcDest = join(stageDir, hcRel);
  await copyFile(hcSrc, hcDest);
  // Windows herdr-core 0.1.22 ships x64 only (runs natively on win-x64 and via Windows 11 ARM64 emulation).
  const hcExpectedArch: CrossArch = options.platform === "windows" ? "x64" : options.arch;
  await assertPlatformBinaryArch(hcDest, options.platform, hcExpectedArch, `server runtime ${hcRel}`);
  if (options.platform === "linux") await chmod(hcDest, 0o755);
  await copyLinkFreeHelperTree(join(runtimeDir, "herdr-core"), join(stageDir, "herdr-core"), runtimeDir, "server runtime herdr-core");
  if (options.platform === "windows") {
    await copyLinkFreeHelperTree(join(runtimeDir, "conpty"), join(stageDir, "conpty"), runtimeDir, "server runtime conpty");
  }
  const cuaOptions = { includeLinuxCua: options.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv() };
  await stageCuaDriverPieces(stageDir, {
    platform: options.platform,
    arch: options.arch,
    cuaDriverDir: options.cuaDriverDir ?? options.serverRuntimeDir,
    labelPrefix: "server runtime cua-driver",
    includeLinuxCua: cuaOptions.includeLinuxCua,
  });
  for (const rel of rt.requiredServerArchiveEntries(options.platform, options.arch, cuaOptions)) {
    let info;
    try {
      info = await lstat(join(stageDir, rel));
    } catch {
      throw new Error(`server archive is missing ${rel}`);
    }
    if (info.isSymbolicLink() || (rel.endsWith("/") ? !info.isDirectory() : !info.isFile())) {
      throw new Error(`server archive entry ${rel} has the wrong type`);
    }
  }
  await assertNoSymlinks(stageDir, "server archive");
}

async function buildPlatformHostArchive(
  options: {
    readonly platform: CrossPlatform;
    readonly arch: CrossArch;
    readonly channel: ReleaseChannel;
    readonly version: string;
    readonly sha: string;
    readonly binDir: string;
    readonly repoRoot: string;
    readonly outputDir: string;
    readonly serverRuntimeDir: string;
    readonly cuaDriverDir?: string;
    readonly includeLinuxCua?: boolean;
    /** Normalized Ed25519 release public key (the desktop bundle's), shipped beside goat2-host. */
    readonly releasePublicKeyPem: string | undefined;
  },
  runner: CommandRunner,
): Promise<string> {
  const stem = rt.cliArchiveStem(options.platform, options.arch);
  const archiveName = rt.cliArchiveFileName(options.platform, options.arch);
  const archivePath = join(options.outputDir, archiveName);
  const expectedBins = expectedBinariesForPlatform(options.platform);

  const tempParent = await mkdtemp(join(tmpdir(), `goat2-${options.platform}-host-`));
  try {
    const stageDir = join(tempParent, stem);
    await mkdir(stageDir, { recursive: true });

    for (const binaryName of expectedBins) {
      const srcPath = join(options.binDir, binaryName);
      await assertRegularFile(srcPath, `host binary ${binaryName}`);
      await assertPlatformBinaryArch(srcPath, options.platform, options.arch, `host binary ${binaryName}`);
      const destPath = join(stageDir, binaryName);
      await copyFile(srcPath, destPath);
      if (options.platform === "linux") {
        await chmod(destPath, 0o755);
      }
    }
    // The Pen 2 node (scripts/release/build-pen.sh writes it into --bin-dir beside the Rust binaries); goat2-host finds
    // it beside itself before PATH, so a server install runs the node this release was built with.
    const penRel = rt.serverPenRelPath(options.platform);
    const penSrc = join(options.binDir, penRel);
    await assertRegularFile(penSrc, `Pen 2 node ${penRel} (build it with scripts/release/build-pen.sh)`);
    await assertPlatformBinaryArch(penSrc, options.platform, options.arch, `Pen 2 node ${penRel}`);
    await copyFile(penSrc, join(stageDir, penRel));
    if (options.platform === "linux") await chmod(join(stageDir, penRel), 0o755);

    for (const legalFile of ["LICENSE", "NOTICE"] as const) {
      const srcLegal = join(options.repoRoot, legalFile);
      await assertRegularFile(srcLegal, legalFile);
      await copyFile(srcLegal, join(stageDir, legalFile));
    }

    const runtimeManifest: RuntimeManifest = {
      schemaVersion: 1,
      version: options.version,
      channel: options.channel,
      commit: options.sha,
      platform: options.platform,
      arch: options.arch,
      binaries: [...expectedBins, penRel],
    };
    await writeFile(
      join(stageDir, "runtime-manifest.json"),
      `${JSON.stringify(runtimeManifest, null, 2)}\n`,
      "utf8",
    );
    // The host's updater checks SHA256SUMS.sig with this key (the desktop app ships the same one in resources/).
    if (options.releasePublicKeyPem === undefined) {
      throw new Error(
        "The server archive needs the release public key: pass --public-key-file (or add apps/desktop/resources/release-public-key.pem).",
      );
    }
    await writeFile(join(stageDir, "release-public-key.pem"), `${options.releasePublicKeyPem}\n`, "utf8");

    await stageServerPieces(stageDir, options);

    const dsyms = await rt.findDsymEntries(stageDir);
    if (dsyms.length > 0) {
      throw new Error(`Host staging directory contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
    }

    await mkdir(options.outputDir, { recursive: true });
    await rm(archivePath, { force: true });
    if (options.platform === "linux") {
      await rt.requireCommand(runner, "tar", ["-czf", archivePath, "-C", tempParent, stem], {
        env: { COPYFILE_DISABLE: "1" },
      });
    } else {
      await rt.requireCommand(
        runner,
        "pwsh",
        [
          "-NoProfile",
          "-NonInteractive",
          "-Command",
          "Compress-Archive -LiteralPath $env:GOAT2_ZIP_SRC -DestinationPath $env:GOAT2_ZIP_DST -Force",
        ],
        { env: { GOAT2_ZIP_SRC: stageDir, GOAT2_ZIP_DST: archivePath } },
      );
    }
    return archivePath;
  } finally {
    await rm(tempParent, { recursive: true, force: true });
  }
}

export async function packagePlatformRelease(
  options: PackagePlatformReleaseOptions,
  runner: CommandRunner = rt.defaultCommandRunner,
): Promise<PackagePlatformReleaseResult> {
  const platform = rt.validateCrossPlatform(options.platform);
  const arch = rt.validateCrossArch(options.arch);
  const version = rt.validateVersionForChannel(options.version, options.channel);
  const sha = rt.validateFullSha(options.sha);
  const shortSha = rt.shortShaOf(sha);

  const binDir = resolve(options.binDir);
  const outputDir = resolve(options.outputDir);
  const defaultRepoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
  const repoRoot = resolve(options.repoRoot ?? defaultRepoRoot);
  const builtAt = options.builtAt ?? new Date().toISOString();
  const branch = options.branch ?? "goat2";

  const defaultPubKey = join(repoRoot, "apps", "desktop", "resources", "release-public-key.pem");
  const pubKeySrc =
    options.publicKeyFile !== undefined
      ? resolve(options.publicKeyFile)
      : (await pathExists(defaultPubKey))
        ? defaultPubKey
        : undefined;
  const releasePublicKeyPem =
    pubKeySrc === undefined ? undefined : rt.normalizeEd25519PublicKeyPem(await readFile(pubKeySrc, "utf8"));

  const includeLinuxCua = options.includeLinuxCua ?? rt.parseIncludeLinuxCuaEnv();
  const hostArchivePath = await buildPlatformHostArchive(
    {
      platform, arch, channel: options.channel, version, sha, binDir, repoRoot, outputDir,
      serverRuntimeDir: options.serverRuntimeDir,
      ...(options.cuaDriverDir !== undefined ? { cuaDriverDir: options.cuaDriverDir } : {}),
      includeLinuxCua,
      releasePublicKeyPem,
    },
    runner,
  );
  if (options.hostOnly === true) return { platform, arch, shortSha, hostArchivePath, desktopPackagePath: null };

  const electronDistDir = await resolveElectronDistDir(repoRoot, options.electronDist);
  const desktopFileName = rt.desktopPackageFileName(options.channel, version, shortSha, platform, arch);
  const desktopPackagePath = join(outputDir, desktopFileName);
  const appName = options.channel === "nightly" ? "GOAT 2 (Nightly)" : "GOAT 2";
  const expectedBins = expectedBinariesForPlatform(platform);

  const workDir = await mkdtemp(join(tmpdir(), `goat2-${platform}-desktop-`));
  try {
    const desktopStem = basename(desktopFileName, ".tar.gz");
    // Windows: NSIS copies the folder's contents, so its name never ships. Keep it short: makensis cannot open
    // paths over MAX_PATH (260) and helper node_modules files sit ~120 characters below it.
    const appDir = join(workDir, "stage", platform === "windows" ? "app" : desktopStem);
    await mkdir(dirname(appDir), { recursive: true });
    await cp(electronDistDir, appDir, { recursive: true, verbatimSymlinks: true });

    const resourcesDir = join(appDir, "resources");
    await mkdir(resourcesDir, { recursive: true });
    await rm(join(resourcesDir, "default_app.asar"), { force: true });

    // Stage app.asar contents matching apps/desktop layout.
    const asarStage = join(workDir, "app-stage");
    await mkdir(asarStage, { recursive: true });
    const iconSrc = join(repoRoot, "assets", "goat2", "goat2-512.png");
    if (await pathExists(iconSrc)) {
      await copyFile(iconSrc, join(asarStage, "icon.png"));
    }
    const desktopDist = join(repoRoot, "apps", "desktop", "dist");
    const webDist = join(repoRoot, "apps", "web", "dist");
    if (!(await pathExists(desktopDist))) throw new Error(`Missing apps/desktop/dist: ${desktopDist}`);
    if (!(await pathExists(webDist))) throw new Error(`Missing apps/web/dist: ${webDist}`);
    await cp(desktopDist, join(asarStage, "dist"), { recursive: true });
    await cp(webDist, join(asarStage, "web"), { recursive: true });

    await writeFile(
      join(asarStage, "package.json"),
      `${JSON.stringify({ name: `goat2-${options.channel}`, productName: appName, version, type: "module", main: "dist/main.js" }, null, 2)}\n`,
      "utf8",
    );
    await writeFile(
      join(asarStage, "build-info.json"),
      `${JSON.stringify({ commit: shortSha, sha, branch, dirty: false, builtAt, inspect: false, channel: options.channel }, null, 2)}\n`,
      "utf8",
    );

    const packAsarScript = join(repoRoot, "apps", "desktop", "scripts", "pack-app-asar.ts");
    await rt.requireCommand(runner, process.execPath, [packAsarScript, asarStage, join(resourcesDir, "app.asar")]);

    const resBinDir = join(resourcesDir, "bin");
    await mkdir(resBinDir, { recursive: true });
    for (const binaryName of expectedBins) {
      const srcBin = join(binDir, binaryName);
      await assertRegularFile(srcBin, `desktop resource binary ${binaryName}`);
      const destBin = join(resBinDir, binaryName);
      await copyFile(srcBin, destBin);
      if (platform === "linux") await chmod(destBin, 0o755);
    }

    const runtimeDir = resolve(options.serverRuntimeDir);
    const ortRel = rt.serverOrtRelPath(platform);
    if (ortRel !== null) {
      const ortSrc = join(runtimeDir, ortRel);
      await assertRegularFile(ortSrc, `desktop resource ${ortRel}`);
      const ortDest = join(resBinDir, ortRel);
      await copyFile(ortSrc, ortDest);
      await assertPlatformBinaryArch(ortDest, platform, arch, `desktop resource ${ortRel}`);
      if (platform === "linux") await chmod(ortDest, 0o755);
    }
    const hcRel = rt.serverHcRelPath(platform);
    const hcSrc = join(runtimeDir, hcRel);
    await assertRegularFile(hcSrc, `desktop resource ${hcRel}`);
    const hcDest = join(resBinDir, hcRel);
    await copyFile(hcSrc, hcDest);
    await assertPlatformBinaryArch(hcDest, platform, platform === "windows" ? "x64" : arch, `desktop resource ${hcRel}`);
    if (platform === "linux") await chmod(hcDest, 0o755);
    // The Pen 2 node, in the folder of the goat2-host the app launches (apps/desktop/src/main.ts resolves
    // <resources>/bin/goat2-host), where goat2-host looks for it first. scripts/release/build-pen.sh writes it into
    // --bin-dir beside the Rust binaries. The NSIS uninstall list is built from this staged tree, so it is removed too.
    const penName = `${rt.GOAT2_PEN_BINARY}${platform === "windows" ? ".exe" : ""}`;
    const penSrc = join(binDir, penName);
    await assertRegularFile(penSrc, `desktop resource ${penName}`);
    const penDest = join(resBinDir, penName);
    await copyFile(penSrc, penDest);
    await assertPlatformBinaryArch(penDest, platform, arch, `desktop resource ${penName}`);
    if (platform === "linux") await chmod(penDest, 0o755);
    await copyLinkFreeHelperTree(join(runtimeDir, "herdr-core"), join(resourcesDir, "herdr-core"), runtimeDir, "desktop herdr-core");
    if (platform === "windows") {
      await copyLinkFreeHelperTree(join(runtimeDir, "conpty"), join(resBinDir, "conpty"), runtimeDir, "desktop conpty");
    }
    await stageCuaDriverPieces(resBinDir, {
      platform,
      arch,
      cuaDriverDir: options.cuaDriverDir ?? options.serverRuntimeDir,
      labelPrefix: "desktop resource cua-driver",
      includeLinuxCua,
    });

    for (const helper of rt.serverHelpersForTarget(platform, arch)) {
      await copyHelperDeploy(
        join(repoRoot, "build", `${helper}-deploy`),
        join(resourcesDir, helper),
        helper,
        true,
      );
    }

    if (releasePublicKeyPem !== undefined) {
      await writeFile(join(resourcesDir, "release-public-key.pem"), `${releasePublicKeyPem}\n`, "utf8");
    }

    const dsyms = await rt.findDsymEntries(appDir);
    if (dsyms.length > 0) {
      throw new Error(`Desktop staging directory contains forbidden .dSYM entries: ${dsyms.join(", ")}`);
    }

    await mkdir(outputDir, { recursive: true });
    await rm(desktopPackagePath, { force: true });

    if (platform === "linux") {
      const linuxExe = options.channel === "nightly" ? "goat2-desktop-nightly" : "goat2-desktop";
      const electronBin = join(appDir, "electron");
      await assertRegularFile(electronBin, "Electron Linux executable");
      await assertPlatformBinaryArch(electronBin, "linux", arch, "Electron Linux executable");
      await rename(electronBin, join(appDir, linuxExe));
      await chmod(join(appDir, linuxExe), 0o755);
      // Same fuse policy as the macOS app (scripts/build-dev-app.sh), flipped and read back before archiving.
      await fuseDesktopExecutable(platform, appDir, join(appDir, linuxExe));
      await assertDesktopFuses(platform, appDir, join(appDir, linuxExe), desktopFileName);
      const wrapperName = linuxDesktopWrapperName(options.channel);
      const wrapperPath = join(appDir, wrapperName);
      await writeFile(wrapperPath, buildLinuxDesktopWrapper(linuxExe), "utf8");
      await chmod(wrapperPath, 0o755);
      if (await pathExists(iconSrc)) await copyFile(iconSrc, join(appDir, "icon.png"));
      await writeFile(
        join(appDir, `${linuxExe}.desktop`),
        buildLinuxDesktopEntry({ appName, exeName: linuxExe, channel: options.channel }),
        "utf8",
      );
      await rt.requireCommand(runner, "tar", ["-czf", desktopPackagePath, "-C", join(workDir, "stage"), desktopStem], {
        env: { COPYFILE_DISABLE: "1" },
      });
    } else {
      const winExe = `${appName}.exe`;
      const electronExe = join(appDir, "electron.exe");
      await assertRegularFile(electronExe, "Electron Windows executable");
      await assertPlatformBinaryArch(electronExe, "windows", arch, "Electron Windows executable");
      await rename(electronExe, join(appDir, winExe));
      // Integrity resource + the macOS fuse policy, read back before NSIS packs the folder (its payload is compressed,
      // so verify-release-artifacts checks the installed folder again).
      await fuseDesktopExecutable(platform, appDir, join(appDir, winExe));
      await assertDesktopFuses(platform, appDir, join(appDir, winExe), desktopFileName);
      const uninstallInventory = await collectWindowsUninstallInventory(appDir);
      const nsiPath = join(workDir, "installer.nsi");
      await writeFile(
        nsiPath,
        buildWindowsNsisScript({
          appName,
          exeName: winExe,
          version,
          channel: options.channel,
          stageDir: appDir,
          outputExePath: desktopPackagePath,
          uninstallInventory,
        }),
        "utf8",
      );
      await rt.requireCommand(runner, "makensis", [nsiPath]);
    }

    return { platform, arch, shortSha, hostArchivePath, desktopPackagePath };
  } finally {
    await rm(workDir, { recursive: true, force: true });
  }
}

function readRequiredArg(argv: readonly string[], index: number, flag: string): string {
  const value = argv[index];
  if (value === undefined || value.startsWith("--")) throw new Error(`${flag} requires a value.`);
  return value;
}

export function parsePackagePlatformArgs(argv: readonly string[]): PackagePlatformReleaseOptions {
  let platform: CrossPlatform | "" = "";
  let arch: CrossArch | "" = "";
  let channel: ReleaseChannel | "" = "";
  let version = "";
  let sha = "";
  let binDir = "";
  let outputDir = "";
  let serverRuntimeDir = "";
  let cuaDriverDir: string | undefined;
  let hostOnly = false;
  let publicKeyFile: string | undefined;
  let repoRoot: string | undefined;
  let electronDist: string | undefined;
  let branch: string | undefined;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--platform") platform = rt.validateCrossPlatform(readRequiredArg(argv, ++i, "--platform"));
    else if (arg === "--arch") arch = rt.validateCrossArch(readRequiredArg(argv, ++i, "--arch"));
    else if (arg === "--channel") {
      const val = readRequiredArg(argv, ++i, "--channel");
      if (val !== "nightly" && val !== "stable") throw new Error(`--channel must be nightly or stable, got: ${val}`);
      channel = val;
    } else if (arg === "--version") version = readRequiredArg(argv, ++i, "--version");
    else if (arg === "--sha") sha = readRequiredArg(argv, ++i, "--sha");
    else if (arg === "--bin-dir") binDir = readRequiredArg(argv, ++i, "--bin-dir");
    else if (arg === "--output-dir") outputDir = readRequiredArg(argv, ++i, "--output-dir");
    else if (arg === "--server-runtime-dir") serverRuntimeDir = readRequiredArg(argv, ++i, "--server-runtime-dir");
    else if (arg === "--cua-driver-dir") cuaDriverDir = readRequiredArg(argv, ++i, "--cua-driver-dir");
    else if (arg === "--host-only") hostOnly = true;
    else if (arg === "--public-key-file") publicKeyFile = readRequiredArg(argv, ++i, "--public-key-file");
    else if (arg === "--repo-root") repoRoot = readRequiredArg(argv, ++i, "--repo-root");
    else if (arg === "--electron-dist") electronDist = readRequiredArg(argv, ++i, "--electron-dist");
    else if (arg === "--branch") branch = readRequiredArg(argv, ++i, "--branch");
    else throw new Error(`Unknown option: ${String(arg)}`);
  }

  if (!platform) throw new Error("Missing required flag: --platform");
  if (!arch) throw new Error("Missing required flag: --arch");
  if (!channel) throw new Error("Missing required flag: --channel");
  if (!version) throw new Error("Missing required flag: --version");
  if (!sha) throw new Error("Missing required flag: --sha");
  if (!binDir) throw new Error("Missing required flag: --bin-dir");
  if (!outputDir) throw new Error("Missing required flag: --output-dir");
  if (!serverRuntimeDir) throw new Error("Missing required flag: --server-runtime-dir");

  return {
    platform,
    arch,
    channel,
    version,
    sha,
    binDir,
    outputDir,
    serverRuntimeDir,
    ...(cuaDriverDir !== undefined ? { cuaDriverDir } : {}),
    ...(hostOnly ? { hostOnly } : {}),
    ...(publicKeyFile !== undefined ? { publicKeyFile } : {}),
    ...(repoRoot !== undefined ? { repoRoot } : {}),
    ...(electronDist !== undefined ? { electronDist } : {}),
    ...(branch !== undefined ? { branch } : {}),
  };
}

if (rt.isMainModule(import.meta.url)) {
  try {
    const options = parsePackagePlatformArgs(process.argv.slice(2));
    const result = await packagePlatformRelease(options);
    process.stdout.write(
      `Packaged GOAT 2 ${result.platform}-${result.arch} release (${result.shortSha}):\n` +
        (result.desktopPackagePath !== null ? `  Desktop: ${result.desktopPackagePath}\n` : "") +
        `  Host:    ${result.hostArchivePath}\n`,
    );
  } catch (error) {
    process.stderr.write(
      `package-platform-release: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exit(1);
  }
}
