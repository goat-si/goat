// The user PATH entry of the Windows app's goat2 command (windows-cli-launcher.ts). Setup adds it and the uninstaller
// takes it away. The value is only ever handled as Windows memory: an NSIS string ends at 1024 characters, and a PATH
// read with ReadRegStr and written back would lose the rest. windows-nsis-real.test.ts runs both under Wine.
import type { NsisSide } from "./windows-nsis-functions.ts";

/** Windows takes no environment variable of 32,767 characters or more. */
const MAX_PATH_CHARS = 32_766;
/** Reads again when another program changed the PATH between the read and the write. */
const EDIT_TRIES = 5;

const block = (side: NsisSide, name: string, lines: readonly string[]): string[] => ["Function " + side + name, ...lines, "FunctionEnd", ""];

/**
 * Whether the entry $R2 names the folder $R0: in any letter case, in quotes, with a closing backslash, with %VARS% or in
 * short (8.3) form, which only an existing folder has. Sets $R2 to "same" or "". Only an entry with a ~ is looked up on
 * disk: one on a network drive that is away would hold setup up for many seconds.
 */
function sameFolder(side: NsisSide): string[] {
  const trim = (label: string): string[] => [
    '  StrCpy $R3 $R2 "" -1',
    '  StrCmp $R3 "\\" 0 ' + label,
    "  StrCpy $R2 $R2 -1",
    label + ":",
  ];
  return block(side, "goat2_path_same", [
    // One quote alone belongs to a quoted entry with a semicolon in it, which this is only a piece of.
    '  StrCpy $R3 $R2 "" -1',
    "  StrCpy $R4 $R2 1",
    '  StrCmp $R4 "$\\"" 0 goat2_same_open',
    '  StrCmp $R3 "$\\"" 0 goat2_same_no',
    '  StrCpy $R2 $R2 "" 1',
    "  StrCpy $R2 $R2 -1",
    "  Goto goat2_same_bare",
    "goat2_same_open:",
    '  StrCmp $R3 "$\\"" goat2_same_no',
    "goat2_same_bare:",
    ...trim("goat2_same_plain"),
    "  StrCmp $R2 $R0 goat2_same_yes",
    "  System::Call 'kernel32::ExpandEnvironmentStringsW(w R2, w .R3, i 1024) i .R4'",
    "  IntCmp $R4 0 goat2_same_no",
    "  IntCmp $R4 1024 0 0 goat2_same_no",
    '  StrCpy $R2 "$R3"',
    ...trim("goat2_same_expanded"),
    "  StrCmp $R2 $R0 goat2_same_yes",
    "  System::Call 'kernel32::GetLongPathNameW(w R0, w .R3, i 1024) i .R4'",
    "  IntCmp $R4 0 goat2_same_no",
    "  StrCmp $R2 $R3 goat2_same_yes",
    "  System::Call 'shlwapi::StrChrW(w R2, i 126) p .R4'",
    '  StrCmp $R4 "0" goat2_same_no',
    "  System::Call 'kernel32::GetLongPathNameW(w R2, w .R2, i 1024) i .R4'",
    "  IntCmp $R4 0 goat2_same_no",
    "  StrCmp $R2 $R3 goat2_same_yes",
    "goat2_same_no:",
    '  StrCpy $R2 ""',
    "  Goto goat2_same_end",
    "goat2_same_yes:",
    '  StrCpy $R2 "same"',
    "goat2_same_end:",
  ]);
}

/**
 * Walks the entries of the text at $5 and runs onSame with $6 at an entry that names the folder $R0 and $7 at the
 * semicolon or terminator that ends it. onSame ends with a jump to {label}_next (go on behind $7) or elsewhere.
 */
function eachEntry(side: NsisSide, label: string, onSame: readonly string[]): string[] {
  return [
    "  StrCpy $6 $5",
    label + "_entry:",
    "  System::Call 'shlwapi::StrChrW(p r6, i 59) p .r7'",
    '  StrCmp $7 "0" 0 ' + label + "_ends",
    "  System::Call 'kernel32::lstrlenW(p r6) i .R4'",
    "  IntOp $R4 $R4 * 2",
    "  IntOp $7 $6 + $R4",
    label + "_ends:",
    "  IntOp $R4 $7 - $6",
    "  IntOp $R4 $R4 / 2",
    // A longer entry cannot be a folder of ours, and would not fit into an NSIS string.
    "  IntCmp $R4 1000 0 0 " + label + "_next",
    "  IntCmp $R4 0 " + label + "_next",
    "  IntOp $R4 $R4 + 1",
    "  System::Call 'kernel32::lstrcpynW(w .R2, p r6, i R4)'",
    "  Call " + side + "goat2_path_same",
    '  StrCmp $R2 "same" 0 ' + label + "_next",
    ...onSame,
    label + "_next:",
    "  System::Call '*$7(&i2 .R4)'",
    "  IntCmp $R4 0 " + label + "_done",
    "  IntOp $6 $7 + 2",
    "  Goto " + label + "_entry",
    label + "_done:",
  ];
}

/**
 * Reads the user PATH, runs edit on it and writes it back with its own type. edit changes the text at $5 in place ($0 is
 * its size in bytes; 4096 more are free behind it) or jumps to goat2_path_close when there is nothing to change. The value
 * stays as it is when it cannot be read, is no text, holds anything behind its end, or would get too long. No failure
 * here ever stops a setup or an uninstall.
 */
function editPath(side: NsisSide, name: string, edit: readonly string[]): string[] {
  return block(side, name, [
    // Every register comes back as it was: the callers keep results in them.
    "  System::Store S",
    '  StrCpy $5 ""',
    '  StrCpy $8 ""',
    "  StrCpy $9 0",
    // One edit at a time for all GOAT channels of this Windows user.
    "  System::Call 'advapi32::GetUserNameW(w .R3, *i 257) i .R4'",
    "  System::Call 'kernel32::CreateMutexW(p 0, i 0, w \"Global\\si.goat.goat2.user-path.$R3\") p .r3'",
    "  System::Call 'kernel32::WaitForSingleObject(p r3, i 10000) i .R4'",
    // KEY_QUERY_VALUE and KEY_SET_VALUE on HKEY_CURRENT_USER\Environment.
    "  System::Call 'advapi32::RegOpenKeyExW(p 0x80000001, w \"Environment\", i 0, i 3, *p .r2) i .R4'",
    '  StrCmp $R4 "0" 0 goat2_path_unlock',
    "goat2_path_read:",
    "  System::Call 'advapi32::RegQueryValueExW(p r2, w \"Path\", p 0, *i .r1, p 0, *i .r0) i .R4'",
    '  StrCmp $R4 "0" goat2_path_found',
    // 2: there is no user PATH yet. Any other error says nothing about what is there.
    '  StrCmp $R4 "2" 0 goat2_path_close',
    "  StrCpy $0 0",
    "  StrCpy $1 2",
    "goat2_path_found:",
    '  StrCmp $1 "1" goat2_path_text',
    '  StrCmp $1 "2" 0 goat2_path_close',
    "goat2_path_text:",
    "  IntOp $R4 $0 & 1",
    "  IntCmp $R4 0 0 goat2_path_close goat2_path_close",
    // Zeroed memory (GPTR), so the text always ends even where the registry holds no terminator. $8 keeps what was read.
    "  IntOp $R5 $0 + 4096",
    "  System::Call 'kernel32::GlobalAlloc(i 0x40, p R5) p .r5'",
    "  System::Call 'kernel32::GlobalAlloc(i 0x40, p R5) p .r8'",
    '  StrCmp $5 "0" goat2_path_close',
    '  StrCmp $8 "0" goat2_path_close',
    '  StrCmp $0 "0" goat2_path_whole',
    "  System::Call 'advapi32::RegQueryValueExW(p r2, w \"Path\", p 0, *i .R6, p r5, *i r0R7) i .R4'",
    '  StrCmp $R4 "0" 0 goat2_path_again',
    '  StrCmp "$R6:$R7" "$1:$0" 0 goat2_path_again',
    // $8 is still all zeros: compare what follows the text with it. Anything there would be lost by writing the text back.
    "  System::Call 'kernel32::lstrlenW(p r5) i .R4'",
    "  IntOp $R4 $R4 * 2",
    "  IntOp $R5 $0 - $R4",
    "  IntOp $R6 $5 + $R4",
    "  System::Call 'ntdll::RtlCompareMemory(p R6, p r8, p R5) p .R7'",
    "  StrCmp $R7 $R5 0 goat2_path_close",
    "  System::Call 'kernel32::RtlMoveMemory(p r8, p r5, p r0)'",
    "goat2_path_whole:",
    ...edit,
    "  System::Call 'kernel32::lstrlenW(p r5) i .R4'",
    "  IntCmp $R4 " + MAX_PATH_CHARS + " 0 0 goat2_path_close",
    "  IntOp $R4 $R4 + 1",
    "  IntOp $R4 $R4 * 2",
    // Another program may have written the value meanwhile: compare it with $8 and start over when it did.
    "  IntOp $R5 $0 + 4096",
    "  System::Call 'kernel32::GlobalAlloc(i 0x40, p R5) p .r4'",
    '  StrCmp $4 "0" goat2_path_close',
    "  System::Call 'advapi32::RegQueryValueExW(p r2, w \"Path\", p 0, *i .R6, p r4, *i R5R7) i .R8'",
    '  StrCmp $R8 "2" 0 goat2_path_there',
    '  StrCpy $R6 "$1"',
    "  StrCpy $R7 0",
    '  StrCpy $R8 "0"',
    "goat2_path_there:",
    "  System::Call 'ntdll::RtlCompareMemory(p r4, p r8, p r0) p .R9'",
    "  System::Call 'kernel32::GlobalFree(p r4)'",
    '  StrCmp "$R8:$R6:$R7:$R9" "0:$1:$0:$0" 0 goat2_path_again',
    '  StrCmp $R4 "2" goat2_path_clear',
    "  System::Call 'advapi32::RegSetValueExW(p r2, w \"Path\", i 0, i r1, p r5, i R4) i .R4'",
    "  Goto goat2_path_written",
    "goat2_path_clear:",
    "  System::Call 'advapi32::RegDeleteValueW(p r2, w \"Path\") i .R4'",
    "goat2_path_written:",
    '  StrCmp $R4 "0" 0 goat2_path_close',
    // WM_SETTINGCHANGE to every window, so new terminals see it. A window that hangs is skipped.
    "  System::Call 'user32::SendMessageTimeoutW(p 0xFFFF, i 0x1A, p 0, w \"Environment\", i 2, i 1000, *p .R4)'",
    "  Goto goat2_path_close",
    "goat2_path_again:",
    "  System::Call 'kernel32::GlobalFree(p r5)'",
    "  System::Call 'kernel32::GlobalFree(p r8)'",
    // edit used the callers' registers: they come back before it runs again, the handles and the count stay.
    "  Push $9",
    "  Push $3",
    "  Push $2",
    "  System::Store L",
    "  System::Store S",
    "  Pop $2",
    "  Pop $3",
    "  Pop $9",
    '  StrCpy $5 ""',
    '  StrCpy $8 ""',
    "  IntOp $9 $9 + 1",
    "  IntCmp $9 " + EDIT_TRIES + " goat2_path_close goat2_path_read goat2_path_close",
    "goat2_path_close:",
    "  System::Call 'advapi32::RegCloseKey(p r2)'",
    '  StrCmp $5 "" goat2_path_free',
    "  System::Call 'kernel32::GlobalFree(p r5)'",
    "goat2_path_free:",
    '  StrCmp $8 "" goat2_path_unlock',
    "  System::Call 'kernel32::GlobalFree(p r8)'",
    "goat2_path_unlock:",
    "  System::Call 'kernel32::ReleaseMutex(p r3)'",
    "  System::Call 'kernel32::CloseHandle(p r3)'",
    "  System::Store L",
  ]);
}

/**
 * $R0 folder to add, $R1 and $R2 folders whose entries it must come before ("" for none). A new entry goes to the end, or
 * in front of the first of those two. One that is already there stays where it is.
 */
export function pathAddFunctions(): string[] {
  const before = (slot: "$R1" | "$R2"): string[] => {
    const label = slot === "$R1" ? "goat2_first" : "goat2_second";
    return [
      '  StrCmp $R0 "" ' + label + "_done",
      ...eachEntry("", label, [
        '  StrCmp $R8 "" ' + label + "_take",
        "  IntCmpU $6 $R8 0 0 " + label + "_done",
        label + "_take:",
        "  StrCpy $R8 $6",
        "  Goto " + label + "_done",
      ]),
    ];
  };
  return [
    ...sameFolder(""),
    ...editPath("", "goat2_path_add", [
      // $R9 the new entry. A folder with a semicolon in its name cannot be one.
      "  System::Call 'shlwapi::StrChrW(w R0, i 59) p .R4'",
      '  StrCmp $R4 "0" 0 goat2_path_close',
      '  StrCpy $R9 "$R0"',
      '  StrCpy $R7 "$R2"',
      ...eachEntry("", "goat2_own", ["  Goto goat2_path_close"]),
      '  StrCpy $R8 ""',
      '  StrCpy $R0 "$R1"',
      ...before("$R1"),
      '  StrCpy $R0 "$R7"',
      ...before("$R2"),
      '  StrCpy $R0 "$R9"',
      '  StrCmp $R8 "" goat2_add_last',
      // In front of the entry at $R8: move the rest behind the new one.
      "  StrLen $R4 $R0",
      "  IntOp $R4 $R4 * 2",
      "  IntOp $R5 $R8 + $R4",
      "  IntOp $R6 $R5 + 2",
      "  System::Call 'kernel32::lstrlenW(p R8) i .R7'",
      "  IntOp $R7 $R7 + 1",
      "  IntOp $R7 $R7 * 2",
      "  System::Call 'kernel32::RtlMoveMemory(p R6, p R8, p R7)'",
      "  System::Call 'kernel32::RtlMoveMemory(p R8, w R0, p R4)'",
      "  System::Call '*$R5(&i2 59)'",
      "  Goto goat2_add_done",
      "goat2_add_last:",
      "  System::Call 'kernel32::lstrlenW(p r5) i .R4'",
      "  IntCmp $R4 0 goat2_add_text",
      "  IntOp $R4 $R4 - 1",
      "  IntOp $R4 $R4 * 2",
      "  IntOp $R4 $5 + $R4",
      "  System::Call '*$R4(&i2 .R5)'",
      "  IntCmp $R5 59 goat2_add_text",
      "  System::Call 'kernel32::lstrcatW(p r5, w \";\")'",
      "goat2_add_text:",
      "  System::Call 'kernel32::lstrcatW(p r5, w R0)'",
      "goat2_add_done:",
    ]),
  ];
}

/** $R0 folder. Takes away every entry that names it, each with one semicolon, while the folder still exists. */
export function pathRemoveFunctions(): string[] {
  return [
    ...sameFolder("un."),
    ...editPath("un.", "goat2_path_remove", [
      '  StrCpy $R9 ""',
      ...eachEntry("un.", "goat2_own", [
        '  StrCpy $R9 "changed"',
        "  System::Call '*$7(&i2 .R4)'",
        "  IntCmp $R4 0 goat2_own_last",
        // The rest moves over the entry and its semicolon, and the walk goes on at the same place.
        "  IntOp $R5 $7 + 2",
        "  System::Call 'kernel32::lstrlenW(p R5) i .R4'",
        "  IntOp $R4 $R4 + 1",
        "  IntOp $R4 $R4 * 2",
        "  System::Call 'kernel32::RtlMoveMemory(p r6, p R5, p R4)'",
        "  Goto goat2_own_entry",
        "goat2_own_last:",
        "  StrCmp $6 $5 goat2_own_cut",
        "  IntOp $6 $6 - 2",
        "goat2_own_cut:",
        "  System::Call '*$6(&i2 0)'",
        "  Goto goat2_own_done",
      ]),
      '  StrCmp $R9 "changed" 0 goat2_path_close',
    ]),
  ];
}
