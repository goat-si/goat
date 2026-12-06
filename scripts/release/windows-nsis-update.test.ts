import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildWindowsNsisScript, WINDOWS_UPDATE_FOLDER_MARKER as MARKER } from "./package-platform-release.ts";

// Runs the Install and Uninstall sections buildWindowsNsisScript emits against a model of the user's disk and
// registry, the way the desktop updater runs the setup: "setup.exe /S" after GOAT quit. The model follows NSIS and
// Windows where it matters here: Rename fails when the target exists, the source is missing, a file inside is in use,
// or the installer's working folder is inside it; File sets the error flag when it cannot write; message boxes take
// their /SD answer in silent mode; an uninstaller started with _?=<folder> runs in place on that folder and cannot
// delete itself. Uninstallers this script writes run its real Uninstall section; the one of the version already
// shipped (before this change) deletes its files, the uninstall entry and the shortcut unconditionally.

const APP = "GOAT 2 (Nightly)";
const EXE = "GOAT 2 (Nightly).exe";
const LOCALAPPDATA = "C:\\Users\\Jane Doe\\AppData\\Local";
const DEFAULT_DIR = LOCALAPPDATA + "\\Programs\\" + APP;
const TEMP = LOCALAPPDATA + "\\Temp";
const START = "C:\\Start";
const STAGE = ["GOAT 2 (Nightly).exe", "resources\\app.asar", "resources\\bin\\goat2-host.exe", "locales\\en-US.pak"];
const OLD_FILES = ["GOAT 2 (Nightly).exe", "resources\\app.asar", "resources\\bin\\goat2-host.exe", "resources\\old-only.dll"];
const NEW_VERSION = "0.2.0-nightly.20261206.1";
const OLD_VERSION = "0.1.0-nightly.20261201.1";

type UninstallerKind = "shipped" | "current";

interface Disk {
  readonly folders: Map<string, Set<string>>;
  readonly registry: Map<string, string>;
  shortcut: boolean;
  /** Which uninstaller sits in a folder (keyed by the folder's file set, so it follows renames). */
  readonly uninstallers: WeakMap<Set<string>, UninstallerKind>;
}

interface Faults {
  /** Folders with a file in use (a running process): they cannot be renamed. */
  readonly inUse?: readonly string[];
  /** File cannot write into this folder. */
  readonly unpackFailsIn?: string;
  /** These exact renames fail (e.g. antivirus holding a folder, or a folder appearing at the target). */
  readonly renameFails?: readonly string[];
}

function script(): string {
  return buildWindowsNsisScript({
    appName: APP,
    exeName: EXE,
    version: NEW_VERSION,
    channel: "nightly",
    stageDir: "C:\\stage\\app",
    outputExePath: "C:\\out\\setup.exe",
    uninstallInventory: { files: [...STAGE].sort((a, b) => a.localeCompare(b)), dirs: ["resources\\bin", "locales", "resources"] },
  });
}

function sectionLines(name: string): string[] {
  const lines = script().split("\n");
  const start = lines.indexOf('Section "' + name + '"');
  assert.ok(start >= 0, "missing section " + name);
  const end = lines.indexOf("SectionEnd", start);
  return lines.slice(start + 1, end).map((line) => line.trim()).filter((line) => line.length > 0);
}

function words(line: string): string[] {
  return [...line.matchAll(/"((?:[^"$]|\$\\"|\$(?!\\"))*)"|(\S+)/gu)].slice(1).map((m) => m[1] ?? m[2] ?? "");
}

function split(disk: Disk, path: string): [string, string] {
  for (const dir of [...disk.folders.keys()].sort((a, b) => b.length - a.length)) {
    if (path.startsWith(dir + "\\")) return [dir, path.slice(dir.length + 1)];
  }
  const cut = path.lastIndexOf("\\");
  return [path.slice(0, cut), path.slice(cut + 1)];
}

function runShippedUninstaller(disk: Disk, dir: string): void {
  const files = disk.folders.get(dir);
  for (const file of OLD_FILES) files?.delete(file);
  disk.registry.clear();
  disk.shortcut = false;
}

/**
 * Runs one section; returns the exit code. Without /D= (instdirArg) the installer starts from InstallDirRegKey: the
 * registered InstallLocation, else InstallDir.
 */
function run(disk: Disk, section: "Install" | "Uninstall", instdirArg?: string, faults: Faults = {}, running?: string): number {
  const lines = sectionLines(section);
  assert.ok(script().includes('InstallDirRegKey HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GOAT2Nightly" "InstallLocation"'));
  let instdir = instdirArg ?? disk.registry.get("InstallLocation") ?? DEFAULT_DIR;
  const vars = new Map<string, string>([["$R9", ""], ["$0", ""]]);
  const inUse = new Set(faults.inUse ?? []);
  let cwd = "C:\\Windows";
  let errors = false;
  const expand = (value: string) => {
    let out = value
      .replaceAll("$INSTDIR", instdir)
      .replaceAll("$TEMP", TEMP)
      .replaceAll("$SMPROGRAMS", START)
      .replaceAll("$LOCALAPPDATA", LOCALAPPDATA);
    for (const [name, v] of vars) out = out.replaceAll(name, v);
    return out;
  };
  const labels = new Map<string, number>();
  lines.forEach((line, index) => {
    if (/^\w+:$/u.test(line)) labels.set(line.slice(0, -1), index);
  });
  const target = (label: string, next: number): number => {
    if (label === "0") return next;
    const found = labels.get(label);
    assert.ok(found !== undefined, "jump to undefined label " + label);
    return found;
  };
  let pc = 0;
  for (let steps = 0; pc < lines.length; steps++) {
    assert.ok(steps < 2_000, "the section loops");
    const line = lines[pc] as string;
    pc++;
    if (labels.has(line.slice(0, -1))) continue;
    const op = line.split(/\s+/u)[0];
    const args = words(line).map(expand);
    switch (op) {
      case "SetRegView":
        break;
      case "ClearErrors":
        errors = false;
        break;
      case "SetOutPath":
        cwd = args[0] as string;
        if (cwd !== TEMP && !disk.folders.has(cwd)) disk.folders.set(cwd, new Set());
        break;
      case "File": {
        if (faults.unpackFailsIn === cwd) {
          errors = true;
          break;
        }
        const files = disk.folders.get(cwd);
        assert.ok(files, "File into a folder that does not exist");
        for (const file of STAGE) files.add(file);
        break;
      }
      case "WriteUninstaller": {
        const [dir, file] = split(disk, args[0] as string);
        const files = disk.folders.get(dir);
        assert.ok(files, "WriteUninstaller into a folder that does not exist");
        files.add(file);
        disk.uninstallers.set(files, "current");
        break;
      }
      case "IfFileExists": {
        const [path, yes, no = "0"] = args as [string, string, string?];
        let exists: boolean;
        if (path.endsWith("\\*.*")) exists = disk.folders.has(path.slice(0, -4));
        else {
          const [dir, file] = split(disk, path);
          exists = disk.folders.get(dir)?.has(file) ?? false;
        }
        pc = target(exists ? yes : no, pc);
        break;
      }
      case "StrCmp": {
        const [a, b, same, other = "0"] = args as [string, string, string, string?];
        pc = target(a.toLowerCase() === b.toLowerCase() ? same : other, pc);
        break;
      }
      case "IfErrors":
        if (errors) pc = target(args[0] as string, pc);
        break;
      case "Goto":
        pc = target(args[0] as string, pc);
        break;
      case "ReadRegStr":
        vars.set(words(line)[0] as string, disk.registry.get(args[3] as string) ?? "");
        break;
      case "ExecWait": {
        const match = /^ExecWait '"(.+)\\Uninstall\.exe" \/S _\?=(.+)'$/u.exec(line);
        assert.ok(match, "only in-place uninstaller runs are expected: " + line);
        const dir = expand(match[1] as string);
        assert.equal(expand(match[2] as string), dir, "_?= must name the uninstaller's own folder");
        const files = disk.folders.get(dir);
        assert.ok(files !== undefined && files.has("Uninstall.exe"), "ExecWait of a missing uninstaller");
        if (disk.uninstallers.get(files) === "current") run(disk, "Uninstall", dir, {}, dir + "\\Uninstall.exe");
        else runShippedUninstaller(disk, dir);
        break;
      }
      case "Rename": {
        const [from, to] = args as [string, string];
        const blocked =
          !disk.folders.has(from) ||
          disk.folders.has(to) ||
          inUse.has(from) ||
          (faults.renameFails ?? []).includes(from + " -> " + to) ||
          cwd === from ||
          cwd.startsWith(from + "\\");
        if (blocked) errors = true;
        else {
          disk.folders.set(to, disk.folders.get(from) as Set<string>);
          disk.folders.delete(from);
        }
        break;
      }
      case "RMDir": {
        assert.notEqual(args[0], "/r", "never a recursive delete");
        const dir = args[0] as string;
        if (disk.folders.get(dir)?.size === 0) disk.folders.delete(dir);
        break;
      }
      case "Delete": {
        const path = args[0] as string;
        assert.ok(!path.includes("*"), "never a wildcard delete");
        if (path === START + "\\" + APP + ".lnk") disk.shortcut = false;
        else if (path !== running) {
          const [dir, file] = split(disk, path);
          disk.folders.get(dir)?.delete(file);
        }
        break;
      }
      case "MessageBox":
        assert.match(line, /\/SD ID[A-Z]+$/u, "a message box without a silent default blocks /S: " + line);
        break;
      case "SetErrorLevel":
        assert.equal(lines[pc], "Quit", "SetErrorLevel must be followed by Quit");
        return Number(args[0]);
      case "Quit":
        assert.fail("Quit without SetErrorLevel exits 0");
        break;
      case "FileOpen": {
        const [dir, file] = split(disk, args[1] as string);
        const files = disk.folders.get(dir);
        if (files === undefined) errors = true;
        else files.add(file);
        break;
      }
      case "FileClose":
        break;
      case "StrCpy":
        assert.equal(words(line)[0], "$INSTDIR", "only StrCpy $INSTDIR is modelled");
        instdir = args[1] as string;
        break;
      case "CreateShortcut":
        disk.shortcut = true;
        break;
      case "WriteRegStr":
      case "WriteRegDWORD":
        disk.registry.set(args[2] as string, args[3] as string);
        break;
      case "DeleteRegKey":
        disk.registry.clear();
        break;
      default:
        assert.fail("unmodelled NSIS line: " + line);
    }
  }
  return 0;
}

/** GOAT installed by the shipped installer (old version) in dir, with optional extra folders. */
function installedDisk(dir = DEFAULT_DIR, extraFiles: readonly string[] = [], extra: Array<[string, string[], UninstallerKind?]> = []): Disk {
  const disk: Disk = { folders: new Map(), registry: new Map(), shortcut: true, uninstallers: new WeakMap() };
  const files = new Set([...OLD_FILES, "Uninstall.exe", ...extraFiles]);
  disk.folders.set(dir, files);
  disk.uninstallers.set(files, "shipped");
  disk.registry.set("InstallLocation", dir);
  disk.registry.set("DisplayVersion", OLD_VERSION);
  for (const [folder, contents, kind] of extra) {
    const set = new Set(contents);
    disk.folders.set(folder, set);
    if (kind !== undefined) disk.uninstallers.set(set, kind);
  }
  return disk;
}

const sorted = (files: Set<string> | undefined) => [...(files ?? [])].sort();
const NEW_INSTALL = [...STAGE, "Uninstall.exe"].sort();
const OLD_INSTALL = [...OLD_FILES, "Uninstall.exe"].sort();

function assertOldInstallKept(disk: Disk, dir = DEFAULT_DIR): void {
  assert.deepEqual(sorted(disk.folders.get(dir)), OLD_INSTALL);
  assert.equal(disk.registry.get("InstallLocation"), dir);
  assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
  assert.equal(disk.shortcut, true);
}

describe("Windows NSIS installer run with /S", () => {
  it("installs fresh when nothing is installed and records the install folder", () => {
    const disk: Disk = { folders: new Map(), registry: new Map(), shortcut: false, uninstallers: new WeakMap() };
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
    assert.equal(disk.shortcut, true);
  });

  it("replaces an existing install as a whole: no file of the old version survives", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.shortcut, true);
  });

  it("keeps files it does not know beside the install, and the next update stops (exit 6) without touching anything", () => {
    const disk = installedDisk(DEFAULT_DIR, ["notes.txt"]);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR + ".update-old")), ["notes.txt"]);
    const before = sorted(disk.folders.get(DEFAULT_DIR));
    assert.equal(run(disk, "Install", DEFAULT_DIR), 6);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), before);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR + ".update-old")), ["notes.txt"]);
    assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
  });

  it("empties an interrupted update's folder with its own uninstaller and keeps the uninstall entry", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[DEFAULT_DIR + ".update-new", [MARKER, "Uninstall.exe", "resources\\app.asar"], "current"]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
  });

  it("leaves the old install untouched and exits 4 while GOAT still runs from it", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { inUse: [DEFAULT_DIR] }), 4);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });

  it("restores the uninstall entry a shipped uninstaller removed while clearing leftovers, when the update then fails", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[DEFAULT_DIR + ".update-old", [MARKER, "Uninstall.exe", ...OLD_FILES], "shipped"]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { inUse: [DEFAULT_DIR] }), 4);
    assertOldInstallKept(disk);
    assert.equal(disk.folders.has(DEFAULT_DIR + ".update-old"), false);
  });

  it("restores the old install and exits 5 when the new folder cannot be moved in", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { renameFails: [DEFAULT_DIR + ".update-new -> " + DEFAULT_DIR] }), 5);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });

  it("exits 3 without touching the old install when unpacking fails", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { unpackFailsIn: DEFAULT_DIR + ".update-new" }), 3);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });

  it("updates where GOAT is registered, and refuses (exit 8) to touch a folder chosen with /D=", () => {
    const custom = "D:\\Tools";
    const disk = installedDisk(custom, ["my-script.ps1"]);
    assert.equal(run(disk, "Install"), 8);
    assert.deepEqual(sorted(disk.folders.get(custom)), [...OLD_INSTALL, "my-script.ps1"].sort());
    assert.deepEqual([...disk.folders.keys()], [custom], "no second install in the default folder");
    assert.equal(disk.registry.get("InstallLocation"), custom);
    assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
    assert.equal(disk.shortcut, true);
  });

  it("never touches a folder beside the install that this installer did not make, and stops (exit 6)", () => {
    const stranger = DEFAULT_DIR + ".update-new";
    const disk = installedDisk(DEFAULT_DIR, [], [[stranger, ["Uninstall.exe", "photo.jpg"], "shipped"]]);
    assert.equal(run(disk, "Install"), 6);
    assert.deepEqual(sorted(disk.folders.get(stranger)), ["Uninstall.exe", "photo.jpg"]);
    assertOldInstallKept(disk);
  });

  it("registers the old app where it is (exit 7) when it cannot be moved back after a failed swap", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFails: [DEFAULT_DIR + ".update-new -> " + DEFAULT_DIR, DEFAULT_DIR + ".update-old -> " + DEFAULT_DIR],
    });
    assert.equal(code, 7);
    const kept = DEFAULT_DIR + ".update-old";
    assert.deepEqual(sorted(disk.folders.get(kept)), OLD_INSTALL, "the old app is complete and unmarked");
    assert.equal(disk.registry.get("InstallLocation"), kept);
    assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
    assert.ok(disk.folders.has(DEFAULT_DIR + ".update-new"), "the unpacked update is kept");
  });

  it("uninstalls exactly what an update installed", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    // A normal uninstall runs from a copy in %TEMP%, so it deletes Uninstall.exe and then the empty folder.
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.folders.has(DEFAULT_DIR), false);
    assert.equal(disk.registry.size, 0);
    assert.equal(disk.shortcut, false);
  });
});

