// The Windows NSIS installer script (the per-user setup.exe the release ships and the desktop updater runs with /S),
// split out of package-platform-release.ts, which re-exports it.
import { readdir } from "node:fs/promises";
import { join, relative, resolve } from "node:path";
import { desktopChannelIdentity } from "../../apps/desktop/src/app/desktopChannel.ts";
import { desktopAppUserModelId, desktopToastActivatorClsid } from "../../apps/desktop/src/notifications/desktopPlatformIdentity.ts";
import type { CrossArch, ReleaseChannel } from "./release-types.ts";
import {
  deleteFunction,
  namesOwnProgramFunction,
  setupLockFunction,
  shortcutTargetFunction,
  waitFreeFunction,
  WINDOWS_HELD_FILE_TRIES,
  windowsHeldFileAccess,
} from "./windows-nsis-functions.ts";
import { WINDOWS_CLI_DIR } from "./windows-cli-launcher.ts";
import { pathAddFunctions, pathRemoveFunctions } from "./windows-nsis-path.ts";

export { buildWindowsUninstallCloseScript } from "./windows-uninstall-close-script.ts";

/** A path makensis opens while it builds (File, OutFile): it takes a dollar sign as it is and would not find $$. */
function escapeNsisBuildPath(value: string): string {
  return value.replaceAll('"', () => '$\\"').replaceAll("\r", "").replaceAll("\n", "");
}

/** Text the installer reads at run time, where $$ is a dollar sign. */
function escapeNsisString(value: string): string {
  return escapeNsisBuildPath(value.replaceAll("$", () => "$$"));
}

export interface WindowsUninstallInventory {
  readonly files: readonly string[];
  readonly dirs: readonly string[];
}


export const WINDOWS_UNINSTALL_CLOSE_SCRIPT = "resources\\goat2-uninstall-close.ps1";

export const WINDOWS_INSTALL_PREFIX_BUDGET = 90;
export const WINDOWS_MAX_PATH_BUDGET = 260;

export async function collectWindowsUninstallInventory(stageDir: string): Promise<WindowsUninstallInventory> {
  const root = resolve(stageDir);
  const files: string[] = [];
  const dirs: string[] = [];
  let maxRelPathLen = 0;
  let longestRelPath = "";
  const walk = async (dir: string): Promise<void> => {
    const entries = await readdir(dir, { withFileTypes: true });
    for (const entry of entries) {
      const fullPath = join(dir, entry.name);
      const rel = relative(root, fullPath).split("/").join("\\");
      if (rel.length > maxRelPathLen) {
        maxRelPathLen = rel.length;
        longestRelPath = rel;
      }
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
  if (maxRelPathLen + WINDOWS_INSTALL_PREFIX_BUDGET > WINDOWS_MAX_PATH_BUDGET) {
    throw new Error(
      `Windows uninstall inventory exceeds MAX_PATH budget (${maxRelPathLen} + ${WINDOWS_INSTALL_PREFIX_BUDGET} > ${WINDOWS_MAX_PATH_BUDGET}): ${longestRelPath}`,
    );
  }
  files.sort((a, b) => a.localeCompare(b));
  // Remove deepest subdirectories first so non-recursive RMDir only deletes empty owned dirs.
  dirs.sort((a, b) => {
    const depthDiff = b.split("\\").length - a.split("\\").length;
    return depthDiff !== 0 ? depthDiff : a.localeCompare(b);
  });
  return { files, dirs };
}

/** The programs in the package, relative to the install folder: what setup and the uninstaller may close. */
export function windowsInstalledPrograms(inventory: WindowsUninstallInventory): readonly string[] {
  return inventory.files.filter((rel) => /\.exe$/iu.test(rel));
}

/** Electron's floor, and the first Windows 10 build. */
export const WINDOWS_MIN_BUILD = 10240;
/** Windows 10 on Arm runs no x64 programs; Windows 11 (22000) does. */
export const WINDOWS_ARM64_X64_EMULATION_BUILD = 22000;
/** A silent setup or uninstall waits this long for another one of the channel (the updater gives setup 240 s). */
export const WINDOWS_SETUP_LOCK_WAIT_MS = 60_000;

/** Marks a folder beside the install as made by this installer, so a later run may remove it. */
export const WINDOWS_UPDATE_FOLDER_MARKER = ".goat2-update-folder";
/**
 * What the marker file holds. A run treats a folder beside the install as its own only when the marker reads exactly
 * this, or is empty: the first swap installer (4646cd9d9) wrote an empty marker, and a run stopped between creating
 * the marker and writing it leaves one too. A file of that name with any other text is not ours.
 */
export const WINDOWS_UPDATE_FOLDER_MARKER_TEXT = "goat2-update-folder/1";
/**
 * #4764: a swap rename is tried this many times, WINDOWS_RENAME_RETRY_MS apart (~10 s), before its failure path runs.
 * Real-time antivirus scans (Windows Defender) briefly hold files a fresh unpack just wrote, and one failed Rename used
 * to end the update (exit 4/5) or strand the old install beside its folder (exit 7).
 */
export const WINDOWS_RENAME_ATTEMPTS = 20;
export const WINDOWS_RENAME_RETRY_MS = 500;

export function buildWindowsNsisScript(params: {
  readonly appName: string;
  readonly exeName: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly arch: CrossArch;
  readonly stageDir: string;
  readonly outputExePath: string;
  readonly uninstallInventory: WindowsUninstallInventory;
}): string {
  const appName = escapeNsisString(params.appName);
  const exeName = escapeNsisString(params.exeName);
  const version = escapeNsisString(params.version);
  const stageDir = escapeNsisBuildPath(params.stageDir);
  const outputExePath = escapeNsisBuildPath(params.outputExePath);
  const regKey = params.channel === "nightly" ? "GOAT2Nightly" : "GOAT2";
  const identity = desktopChannelIdentity(params.channel);
  const aumid = desktopAppUserModelId(identity);
  const programs = windowsInstalledPrograms(params.uninstallInventory);
  // Uninstall: nothing is deleted until every installed file is free, so a program still running never costs half the app.
  const waitFileLines = params.uninstallInventory.files.flatMap((rel) => [
    `  StrCpy $R0 "$INSTDIR\\${escapeNsisString(rel)}"`,
    `  StrCpy $R3 "${windowsHeldFileAccess(rel)}"`,
    "  Call un.goat2_wait_free",
    '  StrCmp $R4 "" 0 goat2_un_process_failed',
  ]);
  const deleteFileLines = params.uninstallInventory.files.flatMap((rel) => [
    `  StrCpy $R0 "$INSTDIR\\${escapeNsisString(rel)}"`,
    "  Call un.goat2_delete",
    '  StrCmp $R4 "" 0 goat2_un_delete_failed',
  ]);
  const removeDirLines = params.uninstallInventory.dirs.flatMap((rel) => [
    `  StrCpy $R0 "$INSTDIR\\${escapeNsisString(rel)}"`,
    "  Call un.goat2_remove_dir",
    '  StrCmp $R4 "" 0 goat2_un_delete_failed',
  ]);
  const uninstallKey = `Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${regKey}`;
  const aumidKey = `Software\\Classes\\AppUserModelId\\${aumid}`;
  const scheme = params.channel === "nightly" ? "goat2-nightly" : "goat2";
  // $PLUGINSDIR is a new folder for each run, and NSIS removes it at the end.
  const scanProof = "$PLUGINSDIR\\goat2-running";
  const uninstallerBackup = "$PLUGINSDIR\\Uninstall.exe";
  const closeHelper = "$PLUGINSDIR\\goat2-uninstall-close.ps1";
  // Setup and uninstaller are 32-bit NSIS processes. On x64 Windows plain powershell.exe resolves through SysWOW64, whose
  // 32-bit process objects cannot read the executable path of the 64-bit app/host; SysNative names the native one.
  const findPowerShell = (label: string): string[] => [
    '  StrCpy $1 "$WINDIR\\SysNative\\WindowsPowerShell\\v1.0\\powershell.exe"',
    `  IfFileExists "$1" ${label}`,
    '  StrCpy $1 "powershell.exe"',
    `${label}:`,
  ];
  const helperCommand = (mode: "scan" | "close"): string =>
    `  nsExec::ExecToStack /TIMEOUT=60000 '"$1" -NoProfile -ExecutionPolicy Bypass -File "${closeHelper}" "$INSTDIR" ${mode} "${scanProof}"'`;
  const defaultInstallDir = `$LOCALAPPDATA\\Programs\\${appName}`;
  const protocolKey = `Software\\Classes\\${scheme}`;
  const registryLines = (displayVersion: string): string[] => [
    "  Call goat2_start_menu_shortcut",
    `  WriteRegStr HKCU "${uninstallKey}" "DisplayName" "${appName}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "DisplayVersion" "${displayVersion}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "Publisher" "GOAT"`,
    `  WriteRegStr HKCU "${uninstallKey}" "InstallLocation" "$INSTDIR"`,
    `  WriteRegStr HKCU "${uninstallKey}" "DisplayIcon" "$INSTDIR\\${exeName}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "UninstallString" "$\\"$INSTDIR\\Uninstall.exe$\\""`,
    `  WriteRegStr HKCU "${uninstallKey}" "QuietUninstallString" "$\\"$INSTDIR\\Uninstall.exe$\\" /S"`,
    `  WriteRegDWORD HKCU "${uninstallKey}" "NoModify" 1`,
    `  WriteRegDWORD HKCU "${uninstallKey}" "NoRepair" 1`,
    `  WriteRegStr HKCU "${protocolKey}" "" "URL:${appName}"`,
    `  WriteRegStr HKCU "${protocolKey}" "URL Protocol" ""`,
    `  WriteRegStr HKCU "${protocolKey}\\shell\\open\\command" "" "$\\"$INSTDIR\\${exeName}$\\" -- $\\"%1$\\""`,
    `  WriteRegStr HKCU "${aumidKey}" "DisplayName" "${appName}"`,
    `  WriteRegStr HKCU "${aumidKey}" "IconUri" "$INSTDIR\\${exeName}"`,
  ];
  const markFolder = (dir: string): string[] => [
    `  FileOpen $R8 "${dir}\\${WINDOWS_UPDATE_FOLDER_MARKER}" w`,
    `  FileWrite $R8 "${WINDOWS_UPDATE_FOLDER_MARKER_TEXT}"`,
    "  FileClose $R8",
  ];
  // Removes a folder of this installer's: everything in it (goat2_remove_tree), the marker last. Whatever stays (a
  // file in use) keeps the folder marked, so the next run removes it; an unmarked folder only ever stops updates
  // (#4262: the old uninstaller deleted the marker and the files it knew, and files an earlier in-place install had
  // left behind kept the folder, unmarked, so every later update exited 6). The first RMDir takes the folder when it
  // is a link (junction or symbolic link) or empty, before anything looks inside.
  const removeOwnFolder = (dir: string, label: string): string[] => [
    `  RMDir "${dir}"`,
    `  IfFileExists "${dir}\\*.*" 0 goat2_${label}_gone`,
    // Still there and a link (or unreadable): nothing is done through it, not even to its marker.
    `  System::Call 'kernel32::GetFileAttributesW(w "${dir}") i .R4'`,
    "  IntOp $R5 $R4 & 0x400",
    `  IntCmp $R5 0 0 goat2_${label}_gone goat2_${label}_gone`,
    `  StrCpy $R0 "${dir}"`,
    "  StrCpy $R3 $R0",
    "  Call goat2_remove_tree",
    // The marker goes only once nothing else is left: a run stopped here, or a file still in use, leaves the folder
    // marked for the next run.
    `  FindFirst $R1 $R2 "${dir}\\*.*"`,
    `goat2_${label}_scan:`,
    `  StrCmp $R2 "" goat2_${label}_empty`,
    `  StrCmp $R2 "." goat2_${label}_scan_next`,
    `  StrCmp $R2 ".." goat2_${label}_scan_next`,
    `  StrCmpS $R2 "${WINDOWS_UPDATE_FOLDER_MARKER}" goat2_${label}_scan_next`,
    "  FindClose $R1",
    `  Goto goat2_${label}_gone`,
    `goat2_${label}_scan_next:`,
    "  FindNext $R1 $R2",
    `  Goto goat2_${label}_scan`,
    `goat2_${label}_empty:`,
    "  FindClose $R1",
    `  Delete "${dir}\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    `  RMDir "${dir}"`,
    // Still there (something appeared, or the folder is held open): it stays ours.
    `  IfFileExists "${dir}\\*.*" 0 goat2_${label}_gone`,
    ...markFolder(dir),
    `goat2_${label}_gone:`,
  ];
  // A folder beside the install is only touched when its marker says an earlier run of this installer made it
  // (StrCmpS: case-sensitive).
  const removeOwnedLeftover = (dir: string, label: string): string[] => [
    "  ClearErrors",
    `  FileOpen $R8 "${dir}\\${WINDOWS_UPDATE_FOLDER_MARKER}" r`,
    `  IfErrors goat2_${label}_kept`,
    "  FileRead $R8 $R7",
    "  FileClose $R8",
    `  StrCmpS $R7 "" goat2_${label}_owned`,
    `  StrCmpS $R7 "${WINDOWS_UPDATE_FOLDER_MARKER_TEXT}" goat2_${label}_owned goat2_${label}_kept`,
    `goat2_${label}_owned:`,
    ...removeOwnFolder(dir, label),
    `goat2_${label}_kept:`,
  ];
  // Every failure path writes the uninstall entry and shortcut of the install that stays (at $INSTDIR, which exit 7
  // moves) for the version that was installed ($R9), then it exits.
  // message is NSIS text (escapeNsisString), so it may name a folder through $INSTDIR.
  const failLines = (label: string, code: number, message: string, cleanup: readonly string[]): string[] => [
    `goat2_${label}:`,
    '  SetOutPath "$TEMP"',
    ...cleanup,
    `  StrCmp $R9 "" goat2_${label}_exit`,
    ...registryLines("$R9"),
    `goat2_${label}_exit:`,
    `  MessageBox MB_OK|MB_ICONSTOP "${message}" /SD IDOK`,
    `  SetErrorLevel ${code}`,
    "  Quit",
  ];
  const activatorKey = `Software\\Classes\\CLSID\\${desktopToastActivatorClsid(identity)}`;
  const runKey = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
  // The entries an uninstall takes away only when they name this install, each with the register that remembers it: they
  // are judged before the files are deleted and removed after. The URL scheme needs a command that names GOAT; the others
  // are GOAT's alone, so one that names no program at all goes too.
  const ownEntries = [
    { flag: "$5", label: "scheme", key: `${protocolKey}\\shell\\open\\command`, name: "", emptyIsOwn: false, remove: [`  DeleteRegKey HKCU "${protocolKey}"`] },
    { flag: "$6", label: "aumid", key: aumidKey, name: "IconUri", emptyIsOwn: true, remove: [`  DeleteRegKey HKCU "${aumidKey}"`] },
    // Written by Electron for notification clicks (windows_toast_activator.cc EnsureCLSIDRegistry).
    { flag: "$7", label: "activator", key: `${activatorKey}\\LocalServer32`, name: "", emptyIsOwn: true, remove: [`  DeleteRegKey HKCU "${activatorKey}"`] },
    {
      flag: "$8", label: "login", key: runKey, name: aumid, emptyIsOwn: true,
      remove: [
        `  DeleteRegValue HKCU "${runKey}" "${aumid}"`,
        `  DeleteRegValue HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run" "${aumid}"`,
      ],
    },
  ] as const;
  const judgeEntryLines = ownEntries.flatMap(({ flag, label, key, name, emptyIsOwn }) => [
    `  StrCpy ${flag} "${emptyIsOwn ? "own" : ""}"`,
    `  ReadRegStr $R0 HKCU "${key}" "${name}"`,
    `  StrCmp $R0 "" goat2_un_${label}_judged`,
    "  Call un.goat2_names_own_program",
    `  StrCpy ${flag} "$R1"`,
    `goat2_un_${label}_judged:`,
  ]);
  const removeEntryLines = ownEntries.flatMap(({ flag, label, remove }) => [
    `  StrCmp ${flag} "own" 0 goat2_un_${label}_kept`,
    ...remove,
    `goat2_un_${label}_kept:`,
  ]);
  const kept = "Your conversations, workspaces, and settings are kept.";
  const unchanged = "Your installed version was not changed.";
  const text = escapeNsisString;
  const leftoverMessage = (dir: string): string =>
    `${text("A folder of an earlier update is in the way: ")}${dir}${text(`. Move it somewhere else and run this installer again. ${unchanged}`)}`;
  // Rename with retries; falls through once it worked, jumps to fail after the last attempt. $R6 counts attempts.
  const renameWithRetry = (from: string, to: string, label: string, fail: string): string[] => [
    "  StrCpy $R6 0",
    `goat2_${label}_try:`,
    "  ClearErrors",
    `  Rename "${from}" "${to}"`,
    `  IfErrors 0 goat2_${label}_done`,
    "  IntOp $R6 $R6 + 1",
    `  IntCmp $R6 ${WINDOWS_RENAME_ATTEMPTS} ${fail} 0 ${fail}`,
    `  Sleep ${WINDOWS_RENAME_RETRY_MS}`,
    `  Goto goat2_${label}_try`,
    `goat2_${label}_done:`,
  ];
  // Stops before anything changed: a message, then the exit code.
  const stopLines = (label: string, code: number, message: string): string[] => [
    `goat2_${label}:`,
    `  MessageBox MB_OK|MB_ICONSTOP "${message}" /SD IDOK`,
    `  SetErrorLevel ${code}`,
    "  Quit",
  ];
  // IsWow64Process2 names the processor itself: 0xAA64 is Arm64, 0x8664 x64. Setup is a 32-bit program and starts on every
  // one of them. A value that cannot be read never stops an install.
  const supportedSystemLines = [
    '  ReadRegStr $R0 HKLM "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion" "CurrentBuildNumber"',
    '  StrCmp $R0 "" goat2_system_ready',
    `  IntCmp $R0 ${WINDOWS_MIN_BUILD} 0 goat2_old_windows 0`,
    "  System::Call 'kernel32::IsWow64Process2(p -1, *i .R1, *i .R2) i .R3'",
    '  StrCmp $R3 "1" 0 goat2_system_ready',
    "  IntOp $R2 $R2 & 0xFFFF",
    ...(params.arch === "arm64"
      ? ["  IntCmp $R2 0xAA64 goat2_system_ready goat2_wrong_processor goat2_wrong_processor"]
      : [
          "  IntCmp $R2 0x8664 goat2_system_ready",
          "  IntCmp $R2 0xAA64 0 goat2_wrong_processor goat2_wrong_processor",
          `  IntCmp $R0 ${WINDOWS_ARM64_X64_EMULATION_BUILD} 0 goat2_wrong_processor 0`,
        ]),
    "goat2_system_ready:",
  ];
  const strandedMessage = text(
    `Could not move ${params.appName} back into its folder. It still works from the folder "${params.appName}.update-old"; run this installer again to move it back.`,
  );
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
    // the old folder is removed. No file of the old version survives, the uninstall list matches what is installed,
    // and every failure leaves the old install as it was. A folder chosen with /D= may hold other files and cannot be
    // swapped, so an update over it is refused. Only folders beside the install that carry this installer's marker
    // (written before anything else goes into them, deleted last) are ever removed, never through a link, and the
    // install folder itself is never deleted from. Exit codes:
    // 3 unpack failed, 4 a file of the install is in use, 5 the swap failed (old install restored), 6 a folder of an
    // earlier update is in the way, 7 the old install could not be moved back (it is registered where it now is),
    // 8 the install is in a custom folder, 10 the person chose Cancel, 11 another setup or uninstall of this channel runs
    // or changed the install while this one waited, 12 this Windows or processor is not supported. The desktop updater
    // reports each one (windowsUpdateInstaller.ts).
    // A file that cannot be written sets the error flag, which every unpack below checks. The default would ask, and the
    // answer Abort would end the section before it takes back what it wrote.
    "SetOverwrite try",
    'Section "Install"',
    "  SetRegView 64",
    '  SetOutPath "$TEMP"',
    ...supportedSystemLines,
    `  ReadRegStr $R9 HKCU "${uninstallKey}" "DisplayVersion"`,
    `  ReadRegStr $R1 HKCU "${uninstallKey}" "InstallLocation"`,
    // One setup or uninstall at a time. A silent run (the updater's) waits for the other one and stops when that one
    // removed or replaced GOAT, so an update never brings back what a person just uninstalled.
    "  StrCpy $R2 0",
    "  IfSilent 0 goat2_lock",
    `  StrCpy $R2 ${WINDOWS_SETUP_LOCK_WAIT_MS}`,
    "goat2_lock:",
    "  Call goat2_setup_lock",
    '  StrCmp $R4 "" 0 goat2_busy',
    '  StrCpy $R0 "$R9"',
    `  ReadRegStr $R9 HKCU "${uninstallKey}" "DisplayVersion"`,
    '  StrCmp $R0 "$R9" 0 goat2_busy',
    // $INSTDIR was read at the start too; the other run may have left GOAT in its update folder (exit 7).
    `  ReadRegStr $R0 HKCU "${uninstallKey}" "InstallLocation"`,
    '  StrCmp $R0 "$R1" 0 goat2_busy',
    // With a window: ask before closing a GOAT that runs from the folder this run replaces (or moves back first). A
    // silent run never closes it; the updater started it after GOAT quit, and the rename below refuses a folder in use.
    "  IfSilent goat2_locate",
    `  StrCmp "$INSTDIR" "${defaultInstallDir}" goat2_find_running`,
    `  StrCmp "$INSTDIR" "${defaultInstallDir}.update-old" 0 goat2_locate`,
    "goat2_find_running:",
    `  StrCpy $R6 ${WINDOWS_HELD_FILE_TRIES}`,
    ...programs.flatMap((rel) => [
      `  StrCpy $R0 "$INSTDIR\\${escapeNsisString(rel)}"`,
      `  StrCpy $R3 "${windowsHeldFileAccess(rel)}"`,
      "  Call goat2_wait_free",
      '  StrCmp $R4 "" 0 goat2_running',
    ]),
    "  Goto goat2_locate",
    "goat2_running:",
    `  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "${appName} is running. Setup will close it and its local host, which stops the tasks they run. ${kept} Select OK to continue." /SD IDOK IDCANCEL goat2_cancel`,
    "  InitPluginsDir",
    `  File "/oname=${closeHelper}" "${stageDir}\\${WINDOWS_UNINSTALL_CLOSE_SCRIPT}"`,
    ...findPowerShell("goat2_powershell_ready"),
    helperCommand("close"),
    "goat2_locate:",
    // #4764: exit 7 left the old app registered in "<default>.update-old" with the default folder gone. Move it back,
    // register the default folder, then update as usual; the update removes the marked ".update-new" that run left.
    // Never when the default folder exists too: that is exit 8. A recovery killed between the move and the registry
    // leaves the app in the default folder and none in the registered one: the next run only registers it.
    `  StrCmp "$INSTDIR" "${defaultInstallDir}.update-old" 0 goat2_check`,
    `  IfFileExists "$INSTDIR\\${exeName}" goat2_recover_move`,
    `  IfFileExists "${defaultInstallDir}\\${exeName}" goat2_recover_adopt goat2_check`,
    "goat2_recover_move:",
    `  IfFileExists "${defaultInstallDir}\\*.*" goat2_check`,
    `  IfFileExists "${defaultInstallDir}" goat2_check`,
    ...renameWithRetry("$INSTDIR", defaultInstallDir, "recover", "goat2_recover_failed"),
    "goat2_recover_adopt:",
    `  StrCpy $INSTDIR "${defaultInstallDir}"`,
    `  WriteRegStr HKCU "${uninstallKey}" "InstallLocation" "$INSTDIR"`,
    "goat2_check:",
    `  IfFileExists "$INSTDIR\\${exeName}" 0 goat2_fresh`,
    `  StrCmp "$INSTDIR" "${defaultInstallDir}" goat2_update goat2_custom`,
    "goat2_fresh:",
    "  ClearErrors",
    '  SetOutPath "$INSTDIR"',
    `  File /r "${stageDir}\\*.*"`,
    '  WriteUninstaller "$INSTDIR\\Uninstall.exe"',
    "  IfErrors goat2_fresh_failed",
    "  Goto goat2_registry",
    // Only what this package holds is taken back: the folder may be one the person chose, with files of their own.
    "goat2_fresh_failed:",
    '  SetOutPath "$TEMP"',
    '  Delete "$INSTDIR\\Uninstall.exe"',
    ...params.uninstallInventory.files.map((rel) => `  Delete "$INSTDIR\\${escapeNsisString(rel)}"`),
    ...params.uninstallInventory.dirs.map((rel) => `  RMDir "$INSTDIR\\${escapeNsisString(rel)}"`),
    '  RMDir "$INSTDIR"',
    ...stopLines(
      "fresh_stop",
      3,
      text(`Could not unpack ${params.appName}, so it was not installed. Check the free disk space and that you can write to the folder, then run this installer again.`),
    ),
    ...stopLines("old_windows", 12, text(`${params.appName} needs Windows 10 or newer. Nothing was changed.`)),
    ...stopLines(
      "wrong_processor",
      12,
      text(
        params.arch === "arm64"
          ? `This installer is for computers with an Arm processor. Download the x64 installer of ${params.appName}. Nothing was changed.`
          : `This installer does not run on this computer. On Windows on Arm, download the Arm64 installer of ${params.appName}. Nothing was changed.`,
      ),
    ),
    ...stopLines(
      "busy",
      11,
      text(`Another setup or uninstall of ${params.appName} is running or has just finished. Wait for it, then run this installer again if you still need it. Nothing was changed.`),
    ),
    "goat2_cancel:",
    "  SetErrorLevel 10",
    "  Quit",
    "goat2_update:",
    ...removeOwnedLeftover("$INSTDIR.update-new", "clear_new"),
    ...removeOwnedLeftover("$INSTDIR.update-old", "clear_old"),
    '  IfFileExists "$INSTDIR.update-new\\*.*" goat2_leftover_new',
    '  IfFileExists "$INSTDIR.update-old\\*.*" goat2_leftover_old',
    "  ClearErrors",
    '  SetOutPath "$INSTDIR.update-new"',
    // The marker first, so an interrupted unpack leaves a folder the next run removes.
    ...markFolder("$INSTDIR.update-new"),
    '  WriteUninstaller "$INSTDIR.update-new\\Uninstall.exe"',
    `  File /r "${stageDir}\\*.*"`,
    "  IfErrors goat2_unpack_failed",
    // The installer's own working folder must not sit inside either folder being renamed.
    '  SetOutPath "$TEMP"',
    // Marks the old folder before it moves aside, so a later run knows it may remove it. Best effort: without the
    // marker a leftover old folder only stops the next update (exit 6).
    ...markFolder("$INSTDIR"),
    ...renameWithRetry("$INSTDIR", "$INSTDIR.update-old", "aside", "goat2_in_use"),
    ...renameWithRetry("$INSTDIR.update-new", "$INSTDIR", "swap", "goat2_swap_failed"),
    `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    ...removeOwnFolder("$INSTDIR.update-old", "drop_old"),
    "  Goto goat2_registry",
    ...failLines(
      "custom",
      8,
      text(`${params.appName} is installed in a custom folder that an update cannot replace safely. Uninstall it and run this installer again. ${unchanged}`),
      [],
    ),
    ...failLines("leftover_new", 6, leftoverMessage("$INSTDIR.update-new"), []),
    ...failLines("leftover_old", 6, leftoverMessage("$INSTDIR.update-old"), []),
    ...failLines(
      "unpack_failed",
      3,
      text(`Could not unpack ${params.appName}. ${unchanged}`),
      removeOwnFolder("$INSTDIR.update-new", "unpack_failed_new"),
    ),
    ...failLines("in_use", 4, text(`${params.appName} is still running. Close it and run this installer again. ${unchanged}`), [
      `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
      ...removeOwnFolder("$INSTDIR.update-new", "in_use_new"),
    ]),
    "goat2_swap_failed:",
    ...renameWithRetry("$INSTDIR.update-old", "$INSTDIR", "restore", "goat2_restore_failed"),
    ...failLines("swap_restored", 5, text(`Could not replace ${params.appName}. ${unchanged}`), [
      `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
      ...removeOwnFolder("$INSTDIR.update-new", "swap_failed_new"),
    ]),
    // The old app is complete but stuck beside its folder: register it where it is, so the updater (which starts the
    // app found through InstallLocation) and the Start menu still reach it. The new version stays unpacked beside it.
    "goat2_restore_failed:",
    '  StrCpy $INSTDIR "$INSTDIR.update-old"',
    // It is the registered install now: never a leftover a later run may empty.
    `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    ...failLines("restore_failed_exit", 7, strandedMessage, []),
    // A recovery run could not move it back either: it stays registered where it is ($INSTDIR is still that folder).
    ...failLines("recover_failed", 7, strandedMessage, []),
    "goat2_registry:",
    '  SetOutPath "$INSTDIR"',
    `  ReadRegStr $R9 HKCU "${uninstallKey}" "InstallLocation"`,
    ...registryLines(version),
    // Only a finished install gets its goat2 command onto the user PATH. It comes before the one of a folder GOAT was
    // installed in before and, for Release, before Nightly's (the order macOS and Linux have, apps/desktop/src/cliShim.ts).
    '  StrCpy $R1 ""',
    '  StrCmp $R9 "" goat2_path_no_other',
    '  StrCmp $R9 "$INSTDIR" goat2_path_no_other',
    `  StrCpy $R1 "$R9\\${WINDOWS_CLI_DIR}"`,
    "goat2_path_no_other:",
    '  StrCpy $R2 ""',
    ...(params.channel === "stable"
      ? [
          '  ReadRegStr $R9 HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GOAT2Nightly" "InstallLocation"',
          '  StrCmp $R9 "" goat2_path_ready',
          `  StrCpy $R2 "$R9\\${WINDOWS_CLI_DIR}"`,
          "goat2_path_ready:",
        ]
      : []),
    `  StrCpy $R0 "$INSTDIR\\${WINDOWS_CLI_DIR}"`,
    "  Call goat2_path_add",
    "SectionEnd",
    "",
    // Removes what is inside the folder $R0, then the folder; the marker directly in the top folder ($R3) stays for the
    // caller to delete last. Nothing a link points to is ever deleted (NSIS's own RMDir /r follows junctions): every
    // path is first asked for its attributes, and a reparse point (junction, mount point, symbolic link), or a path
    // whose attributes cannot be read (-1 has every bit set), is only ever removed as a link (RMDir, Delete), never
    // opened, whether or not that removal works. Only a plain folder is opened. $R1 and $R2 are kept across the
    // recursion on the stack; $R0 is restored by the caller; $R4 and $R5 are scratch.
    "Function goat2_remove_tree",
    "  Push $R1",
    "  Push $R2",
    "  System::Call 'kernel32::GetFileAttributesW(w \"$R0\") i .R4'",
    "  IntOp $R5 $R4 & 0x400",
    "  IntCmp $R5 0 goat2_tree_open",
    '  RMDir "$R0"',
    "  Goto goat2_tree_end",
    "goat2_tree_open:",
    "  ClearErrors",
    '  FindFirst $R1 $R2 "$R0\\*.*"',
    "goat2_tree_entry:",
    '  StrCmp $R2 "" goat2_tree_done',
    '  StrCmp $R2 "." goat2_tree_next',
    '  StrCmp $R2 ".." goat2_tree_next',
    `  StrCmpS $R2 "${WINDOWS_UPDATE_FOLDER_MARKER}" 0 goat2_tree_remove`,
    "  StrCmp $R0 $R3 goat2_tree_next",
    "goat2_tree_remove:",
    "  System::Call 'kernel32::GetFileAttributesW(w \"$R0\\$R2\") i .R4'",
    "  IntOp $R5 $R4 & 0x400",
    "  IntCmp $R5 0 goat2_tree_plain",
    '  RMDir "$R0\\$R2"',
    '  Delete "$R0\\$R2"',
    "  Goto goat2_tree_next",
    "goat2_tree_plain:",
    // FILE_ATTRIBUTE_DIRECTORY: a plain folder is opened; anything else is a file.
    "  IntOp $R5 $R4 & 0x10",
    "  IntCmp $R5 0 goat2_tree_file",
    "  Push $R0",
    '  StrCpy $R0 "$R0\\$R2"',
    "  Call goat2_remove_tree",
    "  Pop $R0",
    "  Goto goat2_tree_next",
    "goat2_tree_file:",
    // W3: 3x250ms retry backoff on Delete to ride out brief Windows Defender file-handle scans.
    "  StrCpy $R6 0",
    "goat2_tree_file_try:",
    "  ClearErrors",
    '  Delete "$R0\\$R2"',
    "  IfErrors 0 goat2_tree_next",
    "  IntOp $R6 $R6 + 1",
    "  IntCmp $R6 3 goat2_tree_next 0 goat2_tree_next",
    "  Sleep 250",
    "  Goto goat2_tree_file_try",
    "goat2_tree_next:",
    "  FindNext $R1 $R2",
    "  Goto goat2_tree_entry",
    "goat2_tree_done:",
    "  FindClose $R1",
    '  RMDir "$R0"',
    "goat2_tree_end:",
    "  Pop $R2",
    "  Pop $R1",
    "FunctionEnd",
    "",
    // A healthy shortcut stays as it is: writing it again would drop the app ID and notification activator the app stored in
    // it, and with them the person's Start pin. $INSTDIR is the working folder of a new one.
    "Function goat2_start_menu_shortcut",
    `  StrCpy $R0 "$SMPROGRAMS\\${appName}.lnk"`,
    "  Call goat2_shortcut_target",
    `  StrCmp $R1 "$INSTDIR\\${exeName}" goat2_shortcut_ready`,
    '  SetOutPath "$INSTDIR"',
    `  CreateShortcut "$SMPROGRAMS\\${appName}.lnk" "$INSTDIR\\${exeName}"`,
    "goat2_shortcut_ready:",
    "FunctionEnd",
    "",
    ...shortcutTargetFunction(""),
    ...waitFreeFunction(""),
    ...setupLockFunction("", aumid),
    ...pathAddFunctions(),
    ...shortcutTargetFunction("un."),
    ...waitFreeFunction("un."),
    ...setupLockFunction("un.", aumid),
    ...deleteFunction("goat2_delete"),
    ...deleteFunction("goat2_remove_dir"),
    ...namesOwnProgramFunction(),
    ...pathRemoveFunctions(),
    'Section "Uninstall"',
    "  SetRegView 64",
    "  StrCpy $R2 0",
    "  IfSilent 0 goat2_un_lock",
    `  StrCpy $R2 ${WINDOWS_SETUP_LOCK_WAIT_MS}`,
    "goat2_un_lock:",
    "  Call un.goat2_setup_lock",
    '  StrCmp $R4 "" 0 goat2_un_busy',
    // _?=$INSTDIR runs Uninstall.exe in place (no %TEMP% copy): $EXEDIR is $INSTDIR and Windows locks the
    // image, so Delete of it and RMDir of $INSTDIR fail. Tolerate only that pair ($3 = locked). A normal
    // uninstall is the %TEMP% copy and both stay fail-closed (exit 9). $EXEDIR has no trailing backslash
    // except a drive root; strip one trailing backslash on $INSTDIR unless that would leave "C:".
    '  StrCpy $4 "$INSTDIR" "" -1',
    '  StrCmp $4 "\\" 0 goat2_un_instdir_ready',
    '  StrCpy $4 "$INSTDIR" -1',
    '  StrCpy $5 "$4" "" -1',
    '  StrCmp $5 ":" goat2_un_instdir_ready',
    '  StrCpy $INSTDIR "$4"',
    "goat2_un_instdir_ready:",
    '  StrCpy $3 ""',
    '  StrCmp "$EXEDIR" "$INSTDIR" 0 goat2_un_exe_copied',
    '  StrCpy $3 "locked"',
    "goat2_un_exe_copied:",
    // Only the registered install owns the uninstall entry, shortcut and scheme: the swap installers built before #4262
    // was fixed run this uninstaller on a folder beside the install (_?=), which must leave all three to the install that stays.
    '  StrCpy $2 "owner"',
    `  ReadRegStr $0 HKCU "${uninstallKey}" "InstallLocation"`,
    '  StrCmp $0 "" goat2_un_ownercheck_done 0',
    "  StrCmp $0 $INSTDIR goat2_un_ownercheck_done 0",
    '  StrCpy $2 "guest"',
    "goat2_un_ownercheck_done:",
    "  InitPluginsDir",
    '  IfFileExists "$INSTDIR\\Uninstall.exe" 0 goat2_un_backup_failed',
    "  ClearErrors",
    `  CopyFiles "$INSTDIR\\Uninstall.exe" "${uninstallerBackup}"`,
    "  IfErrors goat2_un_backup_failed",
    `  IfFileExists "$INSTDIR\\${WINDOWS_UNINSTALL_CLOSE_SCRIPT}" 0 goat2_un_backup_failed`,
    "  ClearErrors",
    `  CopyFiles "$INSTDIR\\${WINDOWS_UNINSTALL_CLOSE_SCRIPT}" "${closeHelper}"`,
    "  IfErrors goat2_un_backup_failed",
    ...findPowerShell("goat2_un_powershell_ready"),
    helperCommand("scan"),
    `  IfFileExists "${scanProof}" 0 goat2_un_close`,
    "  IfSilent goat2_un_close",
    `  MessageBox MB_OKCANCEL|MB_ICONINFORMATION "${appName} is running. Uninstall will close it and its local host. ${kept} Select OK to continue." /SD IDOK IDCANCEL goat2_un_cancel`,
    "goat2_un_close:",
    helperCommand("close"),
    // The files decide, not the helper: PowerShell may be blocked by policy, or a process hidden from it.
    "  StrCpy $R6 0",
    "  StrCpy $R7 0",
    ...waitFileLines,
    '  StrCmp $3 "locked" goat2_un_all_free',
    '  StrCpy $R0 "$INSTDIR\\Uninstall.exe"',
    `  StrCpy $R3 "${windowsHeldFileAccess("Uninstall.exe")}"`,
    "  Call un.goat2_wait_free",
    '  StrCmp $R4 "" 0 goat2_un_process_failed',
    "goat2_un_all_free:",
    // Every file is free now, so the uninstall goes through, and the folder still exists to compare its short name.
    `  StrCpy $R0 "$INSTDIR\\${WINDOWS_CLI_DIR}"`,
    "  Call un.goat2_path_remove",
    // Exit 7 left the install in its update folder: the entry still names the folder it could not go back to.
    `  StrCmp "$INSTDIR" "${defaultInstallDir}.update-old" 0 goat2_un_path_done`,
    `  IfFileExists "${defaultInstallDir}\\*.*" goat2_un_path_done`,
    `  StrCpy $R0 "${defaultInstallDir}\\${WINDOWS_CLI_DIR}"`,
    "  Call un.goat2_path_remove",
    "goat2_un_path_done:",
    ...judgeEntryLines,
    `  IfFileExists "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}" 0 goat2_un_marker_done`,
    "  ClearErrors",
    `  Delete "$INSTDIR\\${WINDOWS_UPDATE_FOLDER_MARKER}"`,
    "  IfErrors goat2_un_delete_failed",
    "goat2_un_marker_done:",
    ...deleteFileLines,
    ...removeDirLines,
    '  IfFileExists "$INSTDIR\\Uninstall.exe" 0 goat2_un_uninstaller_done',
    '  StrCmp $3 "locked" goat2_un_uninstaller_locked',
    '  StrCpy $R0 "$INSTDIR\\Uninstall.exe"',
    "  Call un.goat2_delete",
    '  StrCmp $R4 "" goat2_un_uninstaller_done goat2_un_delete_failed',
    "goat2_un_uninstaller_locked:",
    '  Delete "$INSTDIR\\Uninstall.exe"',
    '  IfFileExists "$INSTDIR\\Uninstall.exe" goat2_un_root_done',
    "goat2_un_uninstaller_done:",
    '  StrCpy $R0 "$INSTDIR"',
    "  Call un.goat2_remove_dir",
    '  StrCmp $R4 "" 0 goat2_un_delete_failed',
    "goat2_un_root_done:",
    "  ClearErrors",
    '  StrCmp $2 "owner" goat2_un_owner goat2_un_done',
    "goat2_un_owner:",
    // This install's program is gone by now, so a shortcut to a program that still exists belongs to another copy of GOAT.
    `  StrCpy $R0 "$SMPROGRAMS\\${appName}.lnk"`,
    "  Call un.goat2_shortcut_target",
    '  StrCmp $R1 "" goat2_un_shortcut_delete',
    '  IfFileExists "$R1" goat2_un_shortcut_done',
    "goat2_un_shortcut_delete:",
    `  Delete "$SMPROGRAMS\\${appName}.lnk"`,
    "goat2_un_shortcut_done:",
    // #7235: left by a build whose exe was still named Electron, when the app never started again to remove it.
    '  StrCpy $R0 "$SMPROGRAMS\\Electron.lnk"',
    "  Call un.goat2_shortcut_target",
    `  StrCmp $R1 "$INSTDIR\\${exeName}" 0 goat2_un_electron_done`,
    '  Delete "$SMPROGRAMS\\Electron.lnk"',
    "goat2_un_electron_done:",
    `  DeleteRegKey HKCU "${uninstallKey}"`,
    ...removeEntryLines,
    "goat2_un_done:",
    `  MessageBox MB_OK|MB_ICONINFORMATION "${appName} was removed. Your conversations, workspaces, settings, and any separately installed GOAT server were kept." /SD IDOK`,
    "  Goto goat2_un_end",
    "goat2_un_process_failed:",
    `  MessageBox MB_OK|MB_ICONSTOP "A program still uses the files of ${appName}, so nothing was removed. Close ${appName} and every program using its install folder, then uninstall again. ${kept}" /SD IDOK`,
    "  SetErrorLevel 9",
    "  Quit",
    "goat2_un_delete_failed:",
    `  IfFileExists "${uninstallerBackup}" 0 goat2_un_restore_helper`,
    `  CopyFiles "${uninstallerBackup}" "$INSTDIR\\Uninstall.exe"`,
    "goat2_un_restore_helper:",
    `  IfFileExists "${closeHelper}" 0 goat2_un_restore_done`,
    '  CreateDirectory "$INSTDIR\\resources"',
    `  CopyFiles "${closeHelper}" "$INSTDIR\\${WINDOWS_UNINSTALL_CLOSE_SCRIPT}"`,
    "goat2_un_restore_done:",
    `  MessageBox MB_OK|MB_ICONSTOP "Could not remove every ${appName} file. Close every program using its install folder and uninstall again. Your conversations, workspaces, and settings are kept." /SD IDOK`,
    "  SetErrorLevel 9",
    "  Quit",
    ...stopLines(
      "un_busy",
      11,
      text(`Another setup or uninstall of ${params.appName} is running. Wait for it, then uninstall again. Nothing was changed.`),
    ),
    "goat2_un_backup_failed:",
    `  MessageBox MB_OK|MB_ICONSTOP "Could not prepare ${appName} for uninstall. Close every program using its install folder and uninstall again. Your conversations, workspaces, and settings are kept." /SD IDOK`,
    "  SetErrorLevel 9",
    "  Quit",
    "goat2_un_cancel:",
    "  SetErrorLevel 10",
    "  Quit",
    "goat2_un_end:",
    "SectionEnd",
    "",
  ].join("\n");
}
