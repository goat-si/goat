import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildWindowsNsisScript } from "./windows-nsis-script.ts";
import { APP, DEFAULT_DIR, EXE, NEW_DIR, NEW_VERSION, OLD_DIR, TEMP, assertOldInstallKept, assertUpdated, emptyDisk, installedDisk, run, script, sorted, type Disk } from "./windows-nsis-test-model.ts";

// What setup and the uninstaller do on a computer in use: programs still running, a second setup, another copy of GOAT.
describe("Windows NSIS setup and uninstall on a computer in use", () => {
  const LOGIN_KEY = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
  const AUMID = "si.goat.goat2.nightly";
  const installed = (): Disk => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    return disk;
  };

  it("uninstall works when PowerShell is blocked and nothing of GOAT runs", () => {
    const disk = installed();
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, { powershellBlocked: true }), 0);
    assert.deepEqual([disk.folders.has(DEFAULT_DIR), disk.registryKeys.size, disk.shortcut], [false, 0, false]);
  });
  it("uninstall removes nothing while one installed file is held, whatever the close helper saw", () => {
    for (const held of [EXE, "resources\\bin\\goat2-host.exe", "locales\\en-US.pak", "Uninstall.exe"]) {
      const disk = installed();
      const before = sorted(disk.folders.get(DEFAULT_DIR));
      const faults = { locked: [DEFAULT_DIR + "\\" + held], powershellBlocked: true };
      assert.equal(run(disk, "Uninstall", DEFAULT_DIR, faults), 9, held);
      assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), before, held);
      assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
      assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0, "closing the program is enough for the next try");
    }
  });
  it("uninstall keeps its helper files in the run's own folder, never under a shared name in %TEMP%", () => {
    assert.doesNotMatch(script(), /\$TEMP\\/u);
    assert.match(script(), /\$PLUGINSDIR\\/u);
  });
  it("a second setup or uninstall of the channel stops with exit 11 and changes nothing", () => {
    for (const section of ["Install", "Uninstall"] as const) {
      const disk = installed();
      const before = sorted(disk.folders.get(DEFAULT_DIR));
      assert.equal(run(disk, section, DEFAULT_DIR, { setupLockHeld: true }), 11, section);
      assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), before);
      assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    }
  });
  it("a setup that waited while GOAT was uninstalled does not install it again (exit 11)", () => {
    const disk = installed();
    assert.equal(run(disk, "Install", undefined, { whileWaiting: (d) => { run(d, "Uninstall", DEFAULT_DIR); } }), 11);
    assert.deepEqual([disk.folders.size, disk.registryKeys.size, disk.shortcut], [0, 0, false]);
    assert.equal(run(disk, "Install", undefined, { whileWaiting: () => undefined }), 0, "a later setup installs");
  });
  it("a setup that waited while GOAT was left in its update folder does not install a second copy (exit 11)", () => {
    const disk = installedDisk();
    const fails = { renameFails: [NEW_DIR + " -> " + DEFAULT_DIR, OLD_DIR + " -> " + DEFAULT_DIR] };
    assert.equal(run(disk, "Install", undefined, { whileWaiting: (d) => { assert.equal(run(d, "Install", undefined, fails), 7); } }), 11);
    assert.equal(disk.folders.has(DEFAULT_DIR), false);
    assert.equal(run(disk, "Install"), 0, "the next one moves it back and updates");
    assertUpdated(disk);
  });
  it("an update leaves a healthy Start Menu shortcut alone and rewrites a missing or misdirected one", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install"), 0);
    assert.equal(disk.shortcutWrites, 0);
    for (const stale of ["", OLD_DIR + "\\" + EXE, "C:\\Other\\" + EXE]) {
      disk.shortcutTarget = stale;
      disk.shortcutWrites = 0;
      assert.equal(run(disk, "Install"), 0);
      assert.deepEqual([disk.shortcutWrites, disk.shortcutTarget], [1, DEFAULT_DIR + "\\" + EXE], stale);
    }
  });
  it("uninstall removes this app's Electron.lnk and keeps another app's", () => {
    const disk = installed();
    disk.electronShortcut = DEFAULT_DIR + "\\" + EXE;
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.electronShortcut, "");
    const other = installed();
    other.electronShortcut = "C:\\Other\\electron.exe";
    assert.equal(run(other, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(other.electronShortcut, "C:\\Other\\electron.exe");
  });
  it("uninstall keeps the login item, app ID and activator that name another copy, and removes its own", () => {
    const aumidKey = "Software\\Classes\\AppUserModelId\\" + AUMID;
    const clsid = /Software\\Classes\\CLSID\\\{[0-9A-F-]+\}/u.exec(script())?.[0] as string;
    const approved = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
    const register = (disk: Disk, exe: string): void => {
      disk.registryKeys.set(LOGIN_KEY, new Map([[AUMID, '"' + exe + '" --hidden'], ["Someone else", "C:\\x.exe"]]));
      disk.registryKeys.set(approved, new Map([[AUMID, "02"]]));
      disk.registryKeys.set(aumidKey, new Map([["IconUri", exe]]));
      disk.registryKeys.set(clsid + "\\LocalServer32", new Map([["", exe]]));
    };
    const present = (disk: Disk): unknown[] => [
      disk.registryKeys.get(LOGIN_KEY)?.has(AUMID),
      disk.registryKeys.get(approved)?.has(AUMID),
      disk.registryKeys.has(aumidKey),
      disk.registryKeys.has(clsid + "\\LocalServer32"),
      disk.registryKeys.get(LOGIN_KEY)?.has("Someone else"),
    ];
    const mine = installed();
    register(mine, DEFAULT_DIR.toUpperCase() + "\\" + EXE);
    assert.equal(run(mine, "Uninstall", DEFAULT_DIR), 0);
    assert.deepEqual(present(mine), [false, false, false, false, true]);
    // Unquoted, as Electron writes the activator, and in the short form of the same folder.
    const short = installed();
    register(short, "C:\\Users\\JANEDO~1\\AppData\\Local\\Programs\\GOAT2(~1\\" + EXE);
    assert.equal(run(short, "Uninstall", DEFAULT_DIR), 0);
    assert.deepEqual(present(short), [false, false, false, false, true]);
    // Installed again from the folder exit 7 left it in.
    const aside = installed();
    register(aside, OLD_DIR + "\\" + EXE);
    assert.equal(run(aside, "Uninstall", DEFAULT_DIR), 0);
    assert.deepEqual(present(aside), [false, false, false, false, true]);
    // Whether that program exists now does not matter: it may be on a drive that is not there.
    for (const exe of ["C:\\Other\\" + EXE, "E:\\GOAT\\" + EXE, DEFAULT_DIR + " Copy\\" + EXE, "C:\\tool.exe dir\\x.exe"]) {
      const other = installed();
      register(other, exe);
      assert.equal(run(other, "Uninstall", DEFAULT_DIR), 0);
      assert.deepEqual(present(other), [true, true, true, true, true], exe);
    }
  });
  it("uninstall keeps a URL scheme registered to something that is not GOAT", () => {
    const root = "Software\\Classes\\goat2-nightly";
    for (const command of ["\"C:\\tool\\handler.cmd\" \"%1\"", "notepad.exe \"%1\"", "\"%SystemRoot%\\notepad.exe\" \"%1\"", "\"", ""]) {
      const disk = installed();
      disk.registryKeys.set(root + "\\shell\\open\\command", new Map([["", command]]));
      assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
      assert.equal(disk.registryKeys.has(root), true, command);
    }
  });
  it("uninstall keeps a Start Menu shortcut whose program still exists elsewhere", () => {
    const disk = installed();
    disk.folders.set("C:\\Other", new Set([EXE]));
    disk.shortcutTarget = "C:\\Other\\" + EXE;
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.shortcut, true);
  });
  it("uninstall is not stopped by a read-only file and rides out a scanner before and during the deletes", () => {
    const readOnly = installed();
    assert.equal(run(readOnly, "Uninstall", DEFAULT_DIR, { readOnly: [DEFAULT_DIR + "\\" + EXE] }), 0);
    const asar = DEFAULT_DIR + "\\resources\\app.asar";
    for (const times of [5, 45]) {
      const scanned = installed();
      // Up to 40 tries belong to the check, the rest to the deletes.
      assert.equal(run(scanned, "Uninstall", DEFAULT_DIR, { heldTimes: { [asar]: times } }), times < 40 ? 0 : 9);
      assert.equal(scanned.folders.has(DEFAULT_DIR), times >= 40);
    }
  });
  it("a first install that cannot be unpacked exits 3, registers nothing and keeps the person's own files", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { unpackFailsIn: DEFAULT_DIR }), 3);
    assert.deepEqual([disk.folders.size, disk.registryKeys.size, disk.shortcut], [0, 0, false]);
    const custom = emptyDisk();
    custom.folders.set("D:\\Tools", new Set(["mine.txt"]));
    assert.equal(run(custom, "Install", "D:\\Tools", { unpackFailsIn: "D:\\Tools" }), 3);
    assert.deepEqual(sorted(custom.folders.get("D:\\Tools")), ["mine.txt"]);
    assert.equal(custom.registryKeys.size, 0);
    assert.equal(run(custom, "Install", "D:\\Tools"), 0, "the next try installs");
  });
  it("refuses a Windows or processor the package cannot run on (exit 12) before it changes anything", () => {
    const AMD64 = 0x8664;
    const ARM64 = 0xaa64;
    const X86 = 0x14c;
    const cases: Array<["x64" | "arm64", string, number, number]> = [
      ["x64", "26100", AMD64, 0], ["x64", "10240", AMD64, 0], ["x64", "9600", AMD64, 12], ["x64", "19045", X86, 12],
      ["x64", "26100", ARM64, 0], ["x64", "19045", ARM64, 12],
      ["arm64", "26100", ARM64, 0], ["arm64", "19045", ARM64, 0], ["arm64", "26100", AMD64, 12], ["arm64", "9600", ARM64, 12],
      ["x64", "", X86, 0],
    ];
    for (const [arch, windowsBuild, machine, code] of cases) {
      const disk = installedDisk();
      assert.equal(run(disk, "Install", undefined, { windowsBuild, machine }, undefined, arch), code, [arch, windowsBuild, machine].join(" "));
      if (code !== 0) assertOldInstallKept(disk);
    }
  });
  it("setup with a window asks before it closes a running GOAT, and Cancel changes nothing (exit 10)", () => {
    const appExe = DEFAULT_DIR + "\\" + EXE;
    const running = { ownedProcesses: true, locked: [appExe], inUse: [DEFAULT_DIR] };
    const cancelled = installedDisk();
    assert.equal(run(cancelled, "Install", undefined, { ...running, answer: "cancel" }), 10);
    assertOldInstallKept(cancelled);
    assert.deepEqual([...cancelled.folders.keys()], [DEFAULT_DIR], "nothing was unpacked");
    const agreed = installedDisk();
    assert.equal(run(agreed, "Install", undefined, { ...running, answer: "ok" }), 0);
    assertUpdated(agreed);
    // The desktop updater's silent run never closes GOAT itself: it waited for GOAT to quit.
    const silent = installedDisk();
    assert.equal(run(silent, "Install", undefined, running), 4);
    assertOldInstallKept(silent);
  });
  it("only a finished install puts its goat2 folder on the user PATH, and an uninstall that starts takes it away", () => {
    const cli = (dir: string): string => dir + "\\resources\\cli";
    const disk = installedDisk();
    const swap = NEW_DIR + " -> " + DEFAULT_DIR;
    const failures: Array<[number, Parameters<typeof run>[3]]> = [
      [3, { unpackFailsIn: NEW_DIR }], [4, { inUse: [DEFAULT_DIR] }], [5, { renameFails: [swap] }], [11, { setupLockHeld: true }], [12, { windowsBuild: "9600" }],
    ];
    for (const [code, faults] of failures) {
      assert.equal(run(disk, "Install", undefined, faults), code);
      assert.deepEqual(disk.userPath, ["C:\\Tools"], "exit " + code);
    }
    for (const round of ["update", "again"]) {
      assert.equal(run(disk, "Install"), 0, round);
      assert.deepEqual(disk.userPath, ["C:\\Tools", cli(DEFAULT_DIR)], round);
    }
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, { locked: [DEFAULT_DIR + "\\" + EXE], closeOwnedProcesses: false }), 9);
    assert.deepEqual(disk.userPath, ["C:\\Tools", cli(DEFAULT_DIR)], "nothing was removed");
    // Exit 7: the install stays registered in its update folder, and an uninstall there takes the entry of the old place.
    assert.equal(run(disk, "Install", undefined, { renameFails: [swap, OLD_DIR + " -> " + DEFAULT_DIR] }), 7);
    assert.deepEqual(disk.userPath, ["C:\\Tools", cli(DEFAULT_DIR)]);
    assert.equal(run(disk, "Uninstall"), 0);
    assert.deepEqual(disk.userPath, ["C:\\Tools"]);
  });
  it("edits nothing under HKCU but the user PATH through the Windows registry functions, and never as an NSIS string", () => {
    const calls = script().match(/advapi32::Reg\w+\([^)]*\)/gu) ?? [];
    assert.ok(calls.length > 0);
    for (const call of calls) assert.match(call, /RegCloseKey|w "Environment"|w "Path"/u, call);
    assert.doesNotMatch(script(), /(?:ReadReg|WriteReg|DeleteReg)\w+ .*"Environment"/u);
    // Setup and uninstaller each tell the open windows once, and only behind a write that worked.
    const told = /goat2_path_written:\n {2}StrCmp \$R4 "0" 0 goat2_path_close\n {2}System::Call 'user32::SendMessageTimeoutW\(p 0xFFFF, i 0x1A, p 0, w "Environment", i 2, i 1000,/gu;
    assert.equal(script().match(told)?.length, 2);
    assert.equal(script().match(/SendMessageTimeoutW/gu)?.length, 2);
  });
  it("only writes registry keys of its own: no file type, no per-machine entry", () => {
    const keys = [...script().matchAll(/Write(?:RegStr|RegDWORD) (\w+) "([^"]+)"/gu)].map((m) => m[1] + "\\" + (m[2] as string));
    const own = [
      "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GOAT2Nightly",
      "HKCU\\Software\\Classes\\goat2-nightly",
      "HKCU\\Software\\Classes\\goat2-nightly\\shell\\open\\command",
      "HKCU\\Software\\Classes\\AppUserModelId\\si.goat.goat2.nightly",
    ];
    assert.deepEqual([...new Set(keys)].sort(), own.sort());
    assert.doesNotMatch(script(), /(?:Write|Delete)Reg\w+ (?:HKLM|HKCR|SHCTX)|SetShellVarContext all/u);
  });
  it("escapes a dollar sign in the paths it packs", () => {
    const nsi = buildWindowsNsisScript({
      appName: APP, exeName: EXE, version: NEW_VERSION, channel: "nightly", arch: "x64", stageDir: "C:\\st$age", outputExePath: "C:\\out\\setup.exe",
      uninstallInventory: { files: ["a$INSTDIR.js"], dirs: [] },
    });
    // makensis opens the packed folder itself and takes the sign as it is; the installer reads $$ as one sign.
    assert.ok(nsi.includes('File /r "C:\\st$age\\*.*"'));
    assert.ok(nsi.includes('StrCpy $R0 "$INSTDIR\\a$$INSTDIR.js"'));
  });
});

