// NSIS functions the Windows installer and its uninstaller share (windows-nsis-script.ts). NSIS keeps the two apart: an
// uninstaller may only call functions whose name starts with "un.", so each one is written once per side it is used on.
// They take and return $R registers, named at each function. windows-nsis-real.test.ts runs them under Wine.

export type NsisSide = "" | "un.";

/** A wait for a held file is counted in $R6 for the whole run: 40 tries, 250 ms apart, so ten seconds in all. */
export const WINDOWS_HELD_FILE_TRIES = 40;
const HELD_FILE_RETRY_MS = 250;
/** Failed deletes are tried again this many times for the whole uninstall, counted in $R7. */
const DELETE_TRIES = 40;

const block = (side: NsisSide, name: string, lines: readonly string[]): string[] => ["Function " + side + name, ...lines, "FunctionEnd", ""];

/**
 * What opening an installed file asks for: DELETE for every file, and GENERIC_WRITE too for a program or library, which
 * Windows refuses while one runs from it.
 */
export function windowsHeldFileAccess(rel: string): string {
  return /\.(?:exe|dll|node)$/iu.test(rel) ? "0x40010000" : "0x00010000";
}

/**
 * $R0 path, $R3 access (windowsHeldFileAccess). Sets $R4 to "locked" when another program still holds the file after the
 * wait, else "". Only a sharing or lock violation (32, 33) counts: a read-only or missing file is not in use.
 */
export function waitFreeFunction(side: NsisSide): string[] {
  return block(side, "goat2_wait_free", [
    "goat2_free_try:",
    "  System::Call 'kernel32::CreateFileW(w R0, i R3, i 7, p 0, i 3, i 0, p 0) p .R5 ?e'",
    "  Pop $R4",
    '  StrCmp $R5 "-1" goat2_free_refused',
    "  System::Call 'kernel32::CloseHandle(p R5)'",
    "  Goto goat2_free_yes",
    "goat2_free_refused:",
    '  StrCmp $R4 "32" goat2_free_held',
    '  StrCmp $R4 "33" goat2_free_held',
    "goat2_free_yes:",
    '  StrCpy $R4 ""',
    "  Goto goat2_free_end",
    "goat2_free_held:",
    "  IntCmp $R6 " + WINDOWS_HELD_FILE_TRIES + " goat2_free_locked 0 goat2_free_locked",
    "  IntOp $R6 $R6 + 1",
    "  Sleep " + HELD_FILE_RETRY_MS,
    "  Goto goat2_free_try",
    "goat2_free_locked:",
    '  StrCpy $R4 "locked"',
    "goat2_free_end:",
  ]);
}

/** $R0 path. Deletes the file (instruction Delete) or the empty folder (RMDir); $R4 is "failed" when it stays. */
export function deleteFunction(name: "goat2_delete" | "goat2_remove_dir"): string[] {
  const instruction = name === "goat2_delete" ? "Delete" : "RMDir";
  return block("un.", name, [
    '  StrCpy $R4 ""',
    '  IfFileExists "$R0" 0 goat2_delete_end',
    "goat2_delete_try:",
    "  ClearErrors",
    "  " + instruction + ' "$R0"',
    "  IfErrors 0 goat2_delete_end",
    "  IntCmp $R7 " + DELETE_TRIES + " goat2_delete_failed 0 goat2_delete_failed",
    "  IntOp $R7 $R7 + 1",
    "  Sleep " + HELD_FILE_RETRY_MS,
    "  Goto goat2_delete_try",
    "goat2_delete_failed:",
    '  StrCpy $R4 "failed"',
    "goat2_delete_end:",
  ]);
}

/**
 * One setup or uninstall of a channel at a time, per Windows user and across that user's sessions. $R2 is how long to
 * wait in ms. Sets $R4 to "busy" when another one still runs. Windows gives the mutex up when its process ends, however
 * it ends. Where it cannot be made at all, the run goes on without it.
 */
export function setupLockFunction(side: NsisSide, aumid: string): string[] {
  return block(side, "goat2_setup_lock", [
    '  StrCpy $R4 ""',
    "  System::Call 'advapi32::GetUserNameW(w .R3, *i 257) i .R5'",
    "  System::Call 'kernel32::CreateMutexW(p 0, i 0, w \"Global\\" + aumid + ".setup.$R3\") p .R5'",
    '  StrCmp $R5 "0" goat2_lock_end',
    "  System::Call 'kernel32::WaitForSingleObject(p R5, i R2) i .R5'",
    '  StrCmp $R5 "258" 0 goat2_lock_end',
    '  StrCpy $R4 "busy"',
    "goat2_lock_end:",
  ]);
}

/** $R0 path of a .lnk. Sets $R1 to its stored target, "" when the link is missing or cannot be read. Never resolves it. */
export function shortcutTargetFunction(side: NsisSide): string[] {
  return block(side, "goat2_shortcut_target", [
    '  StrCpy $R1 ""',
    '  IfFileExists "$R0" 0 goat2_link_end',
    // IShellLinkW, then its IPersistFile: Load (5) read-only, GetPath (3), Release (2) on both.
    '  System::Call \'ole32::CoCreateInstance(g "{00021401-0000-0000-C000-000000000046}", p 0, i 1, g "{000214F9-0000-0000-C000-000000000046}", *p .R2) i .R4\'',
    '  StrCmp $R4 "0" 0 goat2_link_end',
    "  System::Call '$R2->0(g \"{0000010B-0000-0000-C000-000000000046}\", *p .R3) i .R4'",
    '  StrCmp $R4 "0" 0 goat2_link_release',
    "  System::Call '$R3->5(w R0, i 0) i .R4'",
    '  StrCmp $R4 "0" 0 goat2_link_close',
    "  System::Call '$R2->3(w .R1, i 1024, p 0, i 0) i .R4'",
    "goat2_link_close:",
    "  System::Call '$R3->2()'",
    "goat2_link_release:",
    "  System::Call '$R2->2()'",
    "goat2_link_end:",
  ]);
}

/**
 * $R0 a registry value that starts with a program path, quoted or not, with or without arguments. Sets $R1 to "own" when
 * that program is in the install folder or in an update folder beside it, else "" (nothing there, or not ours to judge).
 * Asked before any file is deleted: only an existing path has a long form, and Windows may have stored a short (8.3) one.
 */
export function namesOwnProgramFunction(): string[] {
  const inFolder = (folder: string): string[] => [
    '  StrLen $R2 "' + folder + '\\"',
    "  StrCpy $R3 $R0 $R2",
    '  StrCmp $R3 "' + folder + '\\" goat2_names_own',
  ];
  return block("un.", "goat2_names_own_program", [
    '  StrCpy $R1 ""',
    "  StrCpy $R2 $R0 1",
    '  StrCmp $R2 "$\\"" 0 goat2_names_long',
    // A quoted path ends at the next quote.
    '  StrCpy $R0 $R0 "" 1',
    "  StrCpy $R2 0",
    "goat2_names_scan:",
    "  StrCpy $R3 $R0 1 $R2",
    '  StrCmp $R3 "" goat2_names_end',
    '  StrCmp $R3 "$\\"" goat2_names_cut',
    "  IntOp $R2 $R2 + 1",
    "  Goto goat2_names_scan",
    "goat2_names_cut:",
    "  StrCpy $R0 $R0 $R2",
    "goat2_names_long:",
    "  System::Call 'kernel32::GetLongPathNameW(w R0, w .R3, i 1024) i .R4'",
    '  StrCmp $R4 "0" goat2_names_compare',
    '  StrCpy $R0 "$R3"',
    "goat2_names_compare:",
    ...inFolder("$INSTDIR"),
    ...inFolder("$INSTDIR.update-old"),
    ...inFolder("$INSTDIR.update-new"),
    "  Goto goat2_names_end",
    "goat2_names_own:",
    '  StrCpy $R1 "own"',
    "goat2_names_end:",
  ]);
}
