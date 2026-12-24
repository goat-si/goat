import assert from "node:assert/strict";
import {
  buildWindowsNsisScript,
  WINDOWS_UPDATE_FOLDER_MARKER as MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT as MARKER_TEXT,
} from "./windows-nsis-script.ts";

// Model setup.exe /S, including case-sensitive StrCmpS, negative StrCpy lengths and locked
// in-place uninstallers (_?=<folder>). Uninstall from a temporary copy also deletes the executable.
export const APP = "GOAT 2 (Nightly)";
export const EXE = "GOAT 2 (Nightly).exe";
export const LOCALAPPDATA = "C:\\Users\\Jane Doe\\AppData\\Local";
export const DEFAULT_DIR = LOCALAPPDATA + "\\Programs\\" + APP;
export const OLD_DIR = DEFAULT_DIR + ".update-old";
export const NEW_DIR = DEFAULT_DIR + ".update-new";
export const TEMP = LOCALAPPDATA + "\\Temp";
export const START = "C:\\Start";
export const PHOTOS = "D:\\Photos";
export const STAGE = ["GOAT 2 (Nightly).exe", "resources\\app.asar", "resources\\bin\\goat2-host.exe", "resources\\cli\\goat2.cmd", "resources\\goat2-uninstall-close.ps1", "locales\\en-US.pak"];
export const OLD_FILES = ["GOAT 2 (Nightly).exe", "resources\\app.asar", "resources\\bin\\goat2-host.exe", "resources\\old-only.dll"];
// #4262: files an earlier in-place install left in the helper folders; no uninstaller lists them.
export const STALE_FILES = ["resources\\forge-helper\\node_modules\\old-dep\\index.js", "resources\\forge-helper\\stale.js"];
export const NEW_VERSION = "0.2.0-nightly.20261206.1";
export const OLD_VERSION = "0.1.0-nightly.20261201.1";

export type UninstallerKind = "shipped" | "current";

export interface Disk {
  readonly folders: Map<string, Set<string>>;
  readonly registry: Map<string, string>;
  readonly registryKeys: Map<string, Map<string, string>>;
  shortcut: boolean;
  shortcutTarget: string;
  shortcutWrites: number;
  electronShortcut: string;
  /** The entries of the user PATH. */
  userPath: string[];
  readonly uninstallers: WeakMap<Set<string>, UninstallerKind>;
  readonly texts: WeakMap<Set<string>, Map<string, string>>;
  readonly links: Map<string, string>;
  readonly tempFiles: Set<string>;
}

export interface Faults {
  readonly inUse?: readonly string[];
  readonly unpackFailsIn?: string;
  readonly renameFails?: readonly string[];
  readonly renameFailsTimes?: Readonly<Record<string, number>>;
  readonly locked?: readonly string[];
  readonly ownedProcesses?: boolean;
  readonly closeOwnedProcesses?: boolean;
  readonly killAfterDeletes?: number;
  readonly killAfterRenames?: number;
  readonly linkRemovalFails?: readonly string[];
  readonly unreadableAttributes?: readonly string[];
  /** A policy (or a missing PowerShell) stops the close helper before it does anything. */
  readonly powershellBlocked?: boolean;
  /** Another setup or uninstall of this channel holds the setup lock and does not finish. */
  readonly setupLockHeld?: boolean;
  /** Runs when this run gets the setup lock after waiting for another one. */
  readonly whileWaiting?: (disk: Disk) => void;
  /** Files a scanner or another program lets go of after this many attempts to open or delete them. */
  readonly heldTimes?: Readonly<Record<string, number>>;
  readonly readOnly?: readonly string[];
  /** CurrentBuildNumber ("" when it cannot be read) and the machine IsWow64Process2 reports. */
  readonly windowsBuild?: string;
  readonly machine?: number;
  /** Runs with a window instead of /S and answers every question with this button. */
  readonly answer?: "ok" | "cancel";
}

export const KILLED = "killed";

export function script(arch: "x64" | "arm64" = "x64"): string {
  return buildWindowsNsisScript({
    arch,
    appName: APP,
    exeName: EXE,
    version: NEW_VERSION,
    channel: "nightly",
    stageDir: "C:\\stage\\app",
    outputExePath: "C:\\out\\setup.exe",
    uninstallInventory: { files: [...STAGE].sort((a, b) => a.localeCompare(b)), dirs: ["resources\\bin", "resources\\cli", "locales", "resources"] },
  });
}

export function blockLines(start: string, end: string, arch: "x64" | "arm64" = "x64"): string[] {
  const lines = script(arch).split("\n");
  const from = lines.indexOf(start);
  assert.ok(from >= 0, "missing " + start);
  const to = lines.indexOf(end, from);
  return lines.slice(from + 1, to).map((line) => line.trim()).filter((line) => line.length > 0);
}

export function words(line: string): string[] {
  return [...line.matchAll(/"((?:[^"$]|\$\\"|\$(?!\\"))*)"|(\S+)/gu)].slice(1).map((m) => m[1] ?? m[2] ?? "");
}

export function emptyDisk(): Disk {
  return { folders: new Map(), registry: new Map(), registryKeys: new Map(), shortcut: false, shortcutTarget: "", shortcutWrites: 0, electronShortcut: "", userPath: ["C:\\Tools"], uninstallers: new WeakMap(), texts: new WeakMap(), links: new Map(), tempFiles: new Set() };
}

/** A path with any link in it replaced by the folder the link points to (what Windows opens). */
export function follow(disk: Disk, path: string): string {
  for (const [link, target] of disk.links) {
    if (path === link || path.startsWith(link + "\\")) return target + path.slice(link.length);
  }
  return path;
}

/** The top folder holding path (after links) and the path relative to it ("" for the folder itself). */
export function locate(disk: Disk, path: string): { files: Set<string>; rel: string; top: string } | undefined {
  const real = follow(disk, path);
  for (const top of [...disk.folders.keys()].sort((a, b) => b.length - a.length)) {
    if (real === top) return { files: disk.folders.get(top) as Set<string>, rel: "", top };
    if (real.startsWith(top + "\\")) return { files: disk.folders.get(top) as Set<string>, rel: real.slice(top.length + 1), top };
  }
  return undefined;
}

export function isDir(disk: Disk, path: string): boolean {
  const real = follow(disk, path);
  if ([...disk.links.keys()].some((link) => link.startsWith(real + "\\"))) return true;
  const found = locate(disk, real);
  if (found === undefined) return false;
  if (found.rel === "") return true;
  return [...found.files].some((file) => file.startsWith(found.rel + "\\"));
}

export function listDir(disk: Disk, path: string): string[] | undefined {
  if (!isDir(disk, path)) return undefined;
  const real = follow(disk, path);
  const names = new Set<string>();
  const found = locate(disk, real);
  if (found !== undefined) {
    const prefix = found.rel === "" ? "" : found.rel + "\\";
    for (const file of found.files) if (file.startsWith(prefix)) names.add(file.slice(prefix.length).split("\\")[0] as string);
  }
  for (const link of disk.links.keys()) {
    // A link anywhere below makes its first folder (or the link itself) an entry here.
    if (link.startsWith(real + "\\")) names.add(link.slice(real.length + 1).split("\\")[0] as string);
  }
  return [".", "..", ...[...names].sort()];
}

export function textsOf(disk: Disk, files: Set<string>): Map<string, string> {
  let texts = disk.texts.get(files);
  if (texts === undefined) {
    texts = new Map();
    disk.texts.set(files, texts);
  }
  return texts;
}

export function putFile(disk: Disk, path: string): void {
  if (path.startsWith(TEMP + "\\")) {
    disk.tempFiles.add(path);
    return;
  }
  const found = locate(disk, path);
  assert.ok(found !== undefined && found.rel !== "", "cannot model a file at " + path);
  found.files.add(found.rel);
}

export function takeFile(disk: Disk, path: string): boolean {
  if (path.startsWith(TEMP + "\\")) return disk.tempFiles.delete(path);
  const found = locate(disk, path);
  if (found === undefined || !found.files.has(found.rel)) return false;
  found.files.delete(found.rel);
  return true;
}

export function executableFromCommand(command: string): string {
  if (command.startsWith('"')) {
    const end = command.indexOf('"', 1);
    return end > 1 ? command.slice(1, end) : "";
  }
  return command.split(/\s+/u)[0] ?? "";
}

export function runShippedUninstaller(disk: Disk, dir: string): void {
  const files = disk.folders.get(dir);
  for (const file of OLD_FILES) files?.delete(file);
  disk.registry.clear();
  disk.registryKeys.clear();
  disk.shortcut = false;
}

/**
 * Runs one section; returns the exit code, or "killed". Without /D= (instdirArg) the installer starts from
 * InstallDirRegKey: the registered InstallLocation, else InstallDir.
 */
export function run(
  disk: Disk,
  section: "Install" | "Uninstall",
  instdirArg?: string,
  faults: Faults = {},
  running?: string,
  arch: "x64" | "arm64" = "x64",
): number | typeof KILLED {
  assert.ok(script().includes('InstallDirRegKey HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\GOAT2Nightly" "InstallLocation"'));
  let instdir = instdirArg ?? disk.registry.get("InstallLocation") ?? DEFAULT_DIR;
  // _?=<dir> passes running = that dir's Uninstall.exe, so $EXEDIR is the install dir. Otherwise the %TEMP% copy.
  const exeDir = running !== undefined ? running.slice(0, Math.max(running.lastIndexOf("\\"), 0)) : TEMP + "\\~nsu.tmp";
  const exePath = running ?? exeDir + "\\Uninstall.exe";
  const vars = new Map<string, string>();
  for (let i = 0; i <= 9; i++) { vars.set("$" + i, ""); vars.set("$R" + i, ""); }
  const stack: string[] = [];
  const handles = new Map<string, { files: Set<string>; rel: string; mode: string } | { entries: string[]; next: number }>();
  const inUse = new Set(faults.inUse ?? []);
  const locked = new Set(faults.locked ?? []);
  const heldTimes = new Map(Object.entries(faults.heldTimes ?? {}));
  /** Whether another program holds the file now; one held for a while lets go after enough tries. */
  const held = (path: string): boolean => {
    const left = heldTimes.get(path) ?? 0;
    if (left > 0) heldTimes.set(path, left - 1);
    return left > 0 || locked.has(follow(disk, path));
  };
  const transientRenames = new Map(Object.entries(faults.renameFailsTimes ?? {}));
  let slept = 0;
  let deletes = 0;
  let renames = 0;
  let cwd = "C:\\Windows";
  let errors = false;
  let steps = 0;
  const expand = (value: string) => {
    let out = value
      .replaceAll("$EXEPATH", exePath)
      .replaceAll("$EXEDIR", exeDir)
      .replaceAll("$INSTDIR", instdir)
      .replaceAll("$PLUGINSDIR", TEMP + "\\nsu.tmp")
      .replaceAll("$TEMP", TEMP)
      .replaceAll("$WINDIR", "C:\\Windows")
      .replaceAll("$SMPROGRAMS", START)
      .replaceAll("$LOCALAPPDATA", LOCALAPPDATA);
    for (const [name, v] of vars) out = out.replaceAll(name, v);
    return out.replaceAll('$\\"', '"');
  };
  const setVar = (name: string, value: string) => {
    if (name === "$INSTDIR") instdir = value;
    else {
      assert.ok(vars.has(name), "unmodelled variable " + name);
      vars.set(name, value);
    }
  };
  const fileExists = (path: string): boolean => {
    if (path.startsWith(TEMP + "\\")) return disk.tempFiles.has(path);
    const found = locate(disk, path);
    return found !== undefined && found.rel !== "" && found.files.has(found.rel);
  };

  const exec = (lines: readonly string[]): number | undefined => {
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
    while (pc < lines.length) {
      assert.ok(++steps < 20_000, "the section loops");
      const line = lines[pc] as string;
      pc++;
      if (labels.has(line.slice(0, -1))) continue;
      const op = line.split(/\s+/u)[0];
      const raw = words(line);
      const args = raw.map(expand);
      switch (op) {
        case "SetRegView":
          break;
        case "ClearErrors":
          errors = false;
          break;
        case "SetOutPath":
          cwd = args[0] as string;
          if (cwd !== TEMP && locate(disk, cwd) === undefined) disk.folders.set(cwd, new Set());
          break;
        case "InitPluginsDir":
          break;
        case "StrLen":
          setVar(raw[0] as string, String((args[1] as string).length));
          break;
        case "File": {
          if ((args[0] as string).startsWith("/oname=")) {
            putFile(disk, (args[0] as string).slice("/oname=".length));
            break;
          }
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
          const found = locate(disk, args[0] as string);
          assert.ok(found, "WriteUninstaller into a folder that does not exist");
          found.files.add(found.rel);
          disk.uninstallers.set(found.files, "current");
          break;
        }
        case "IfFileExists": {
          const [path, yes, no = "0"] = args as [string, string, string?];
          let exists: boolean;
          if (path.endsWith("\\*.*")) exists = isDir(disk, path.slice(0, -4));
          else {
            const found = locate(disk, path);
            if (path.startsWith(TEMP + "\\")) {
              exists = disk.tempFiles.has(path);
              pc = target(exists ? yes : no, pc);
              break;
            }
            exists = disk.links.has(path) || (found !== undefined && (found.rel === "" || found.files.has(found.rel) || isDir(disk, path)));
          }
          pc = target(exists ? yes : no, pc);
          break;
        }
        case "StrCmp":
        case "StrCmpS": {
          const [a, b, same, other = "0"] = args as [string, string, string, string?];
          const equal = op === "StrCmp" ? a.toLowerCase() === b.toLowerCase() : a === b;
          pc = target(equal ? same : other, pc);
          break;
        }
        case "IfErrors":
          pc = target(errors ? (args[0] as string) : (args[1] ?? "0"), pc);
          break;
        case "Goto":
          pc = target(args[0] as string, pc);
          break;
        case "IfSilent":
          // Without an answer the model runs the way the updater and quiet uninstall do: with /S.
          pc = target(faults.answer === undefined ? (args[0] as string) : (args[1] ?? "0"), pc);
          break;
        case "nsExec::ExecToStack": {
          const expanded = expand(line);
          const match = /^nsExec::ExecToStack \/TIMEOUT=\d+ '"?powershell\.exe"? -NoProfile -ExecutionPolicy Bypass -File "([^"]+)" "([^"]+)" (scan|close) "([^"]+)"'$/u.exec(expanded);
          assert.ok(match, "only the generated close helper invocation is modelled: " + line);
          const [, helper, installDir, mode, proof] = match as unknown as [string, string, string, string, string];
          assert.equal(installDir, instdir);
          assert.ok(fileExists(helper), "the helper does not exist: " + helper);
          if (faults.powershellBlocked === true) break;
          if (mode === "scan") {
            if (faults.ownedProcesses === true) putFile(disk, proof);
          } else if (faults.closeOwnedProcesses !== false) {
            for (const file of [...locked]) if (file.startsWith(instdir + "\\") && file.endsWith(".exe") && !file.endsWith("\\Uninstall.exe")) locked.delete(file);
            if (faults.ownedProcesses === true) inUse.delete(instdir);
          }
          break;
        }
        case "ReadRegStr": {
          if (args[1] === "HKLM") {
            assert.equal(args[3], "CurrentBuildNumber", "the only per-machine value the installer reads");
            setVar(raw[0] as string, faults.windowsBuild ?? "26100");
            break;
          }
          const keyMap = disk.registryKeys.get(args[2] as string);
          setVar(raw[0] as string, keyMap?.get(args[3] as string) ?? ((args[2] as string).endsWith("\\GOAT2Nightly") ? disk.registry.get(args[3] as string) : undefined) ?? "");
          break;
        }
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
          const transient = transientRenames.get(from + " -> " + to) ?? 0;
          if (transient > 0) transientRenames.set(from + " -> " + to, transient - 1);
          const blocked =
            transient > 0 ||
            !disk.folders.has(from) ||
            disk.folders.has(to) ||
            disk.links.has(to) ||
            inUse.has(from) ||
            (faults.renameFails ?? []).includes(from + " -> " + to) ||
            cwd === from ||
            cwd.startsWith(from + "\\");
          if (blocked) errors = true;
          else {
            disk.folders.set(to, disk.folders.get(from) as Set<string>);
            disk.folders.delete(from);
            for (const [link, linkTarget] of [...disk.links]) {
              if (!link.startsWith(from + "\\")) continue;
              disk.links.delete(link);
              disk.links.set(to + link.slice(from.length), linkTarget);
            }
            renames++;
            if (faults.killAfterRenames !== undefined && renames >= faults.killAfterRenames) return -1;
          }
          break;
        }
        case "CopyFiles": {
          const [from, to] = args as [string, string];
          if (!fileExists(from)) errors = true;
          else putFile(disk, to);
          break;
        }
        case "CreateDirectory":
          break;
        case "RMDir": {
          assert.notEqual(args[0], "/r", "never RMDir /r: it follows junctions");
          const dir = args[0] as string;
          if (disk.links.has(dir)) {
            if ((faults.linkRemovalFails ?? []).includes(dir)) errors = true;
            else disk.links.delete(dir);
            break;
          }
          const found = locate(disk, dir);
          if (found === undefined || (listDir(disk, dir)?.length ?? 0) > 2) {
            errors = true;
            break;
          }
          if (found.rel === "") disk.folders.delete(found.top);
          break;
        }
        case "Delete": {
          const path = args[0] as string;
          assert.ok(!path.includes("*"), "never a wildcard delete");
          deletes++;
          if (faults.killAfterDeletes !== undefined && deletes > faults.killAfterDeletes) return -1;
          if (path === START + "\\" + APP + ".lnk") {
            disk.shortcut = false;
            disk.shortcutTarget = "";
            break;
          }
          if (path === START + "\\Electron.lnk") {
            disk.electronShortcut = "";
            break;
          }
          if (path.startsWith(TEMP + "\\")) {
            if (!disk.tempFiles.delete(path)) errors = true;
            break;
          }
          const found = locate(disk, path);
          if ((running !== undefined && path.toLowerCase() === running.toLowerCase()) || disk.links.has(path) || held(path) || found === undefined || !found.files.has(found.rel)) {
            errors = true;
            break;
          }
          found.files.delete(found.rel);
          disk.texts.get(found.files)?.delete(found.rel);
          break;
        }
        case "MessageBox":
          assert.match(line, /\/SD ID[A-Z]+(?:\s|$)/u, "a message box without a silent default blocks /S: " + line);
          if (faults.answer === "cancel" && / IDCANCEL (\w+)$/u.test(line)) pc = target(/ IDCANCEL (\w+)$/u.exec(line)?.[1] as string, pc);
          break;
        case "SetErrorLevel":
          assert.equal(lines[pc], "Quit", "SetErrorLevel must be followed by Quit");
          return Number(args[0]);
        case "Quit":
          assert.fail("Quit without SetErrorLevel exits 0");
          break;
        case "FileOpen": {
          const [handle, path, mode] = [raw[0] as string, args[1] as string, args[2] as string];
          const found = locate(disk, path);
          if (found === undefined || found.rel === "" || (mode === "r" && !found.files.has(found.rel))) {
            errors = true;
            setVar(handle, "");
            break;
          }
          if (mode === "w") {
            found.files.add(found.rel);
            textsOf(disk, found.files).set(found.rel, "");
          }
          const id = "h" + handles.size;
          handles.set(id, { files: found.files, rel: found.rel, mode });
          setVar(handle, id);
          break;
        }
        case "FileWrite": {
          const file = handles.get(args[0] as string);
          if (file === undefined || !("rel" in file) || file.mode !== "w") {
            errors = true;
            break;
          }
          const texts = textsOf(disk, file.files);
          texts.set(file.rel, (texts.get(file.rel) ?? "") + (args[1] as string));
          break;
        }
        case "FileRead": {
          const file = handles.get(args[0] as string);
          const content = file !== undefined && "rel" in file ? (disk.texts.get(file.files)?.get(file.rel) ?? "") : "";
          if (content === "") errors = true;
          setVar(raw[1] as string, content);
          break;
        }
        case "FileClose":
          break;
        case "FindFirst": {
          const entries = listDir(disk, (args[2] as string).replace(/\\\*\.\*$/u, "")) ?? [];
          const id = "f" + handles.size;
          handles.set(id, { entries, next: 1 });
          setVar(raw[0] as string, id);
          setVar(raw[1] as string, entries[0] ?? "");
          if (entries.length === 0) errors = true;
          break;
        }
        case "FindNext": {
          const find = handles.get(args[0] as string);
          assert.ok(find !== undefined && "entries" in find, "FindNext without FindFirst");
          setVar(raw[1] as string, find.entries[find.next] ?? "");
          find.next++;
          break;
        }
        case "FindClose":
          break;
        case "System::Call": {
          const user = /^System::Call 'advapi32::GetUserNameW\(w \.(R\d), \*i 257\) i \.R\d'$/u.exec(line);
          if (user !== null) {
            setVar("$" + user[1], "jane");
            break;
          }
          const machine = /^System::Call 'kernel32::IsWow64Process2\(p -1, \*i \.R1, \*i \.(R\d)\) i \.(R\d)'$/u.exec(line);
          if (machine !== null) {
            // A USHORT written into a wider register: its upper half is not ours.
            setVar("$" + machine[1], String(0x10000 + (faults.machine ?? 0x8664)));
            setVar("$" + machine[2], "1");
            break;
          }
          const open = /^System::Call 'kernel32::CreateFileW\(w (R\d), i (R\d), i 7, p 0, i 3, i 0, p 0\) p \.(R\d) \?e'$/u.exec(line);
          if (open !== null) {
            const path = vars.get("$" + open[1]) as string;
            const writes = (Number(vars.get("$" + open[2])) & 0x40000000) !== 0;
            assert.notEqual(Number(vars.get("$" + open[2])) & 0x10000, 0, "every file is opened for DELETE");
            const error = !fileExists(path) ? 2 : held(path) ? 32 : writes && (faults.readOnly ?? []).includes(path) ? 5 : 0;
            setVar("$" + open[3], error === 0 ? "77" : "-1");
            stack.push(String(error));
            break;
          }
          if (/^System::Call 'kernel32::CloseHandle\(p R\d\)'$/u.test(line)) break;
          const long = /^System::Call 'kernel32::GetLongPathNameW\(w (R\d), w \.(R\d), i 1024\) i \.(R\d)'$/u.exec(line);
          if (long !== null) {
            // Only a path that exists has a long form.
            const path = (vars.get("$" + long[1]) as string).replace("JANEDO~1", "Jane Doe").replace("GOAT2(~1", APP);
            const top = [...disk.folders.keys()].find((dir) => path.toLowerCase().startsWith(dir.toLowerCase() + "\\"));
            const exists = top !== undefined && disk.folders.get(top)?.has(path.slice(top.length + 1)) === true;
            setVar("$" + long[2], exists ? path : "");
            setVar("$" + long[3], exists ? String(path.length) : "0");
            break;
          }
          const mutex = /^System::Call 'kernel32::CreateMutexW\(p 0, i 0, w "(.+)"\) p \.(R\d)'$/u.exec(line);
          if (mutex !== null) {
            assert.equal(expand(mutex[1] as string), "Global\\si.goat.goat2.nightly.setup.jane", "one lock per channel and user");
            setVar("$" + mutex[2], "4242");
            break;
          }
          const wait = /^System::Call 'kernel32::WaitForSingleObject\(p (R\d), i (R\d)\) i \.(R\d)'$/u.exec(line);
          if (wait !== null) {
            assert.equal(vars.get("$" + wait[1]), "4242", "waits for the setup lock");
            // Only a silent run waits: a person sees the message at once. Never as long as the updater lets setup run.
            assert.equal(vars.get("$" + wait[2]), faults.answer === undefined ? "60000" : "0");
            if (faults.setupLockHeld !== true) faults.whileWaiting?.(disk);
            setVar("$" + wait[3], faults.setupLockHeld === true ? "258" : "0");
            break;
          }
          const match = /^System::Call 'kernel32::GetFileAttributesW\(w "(.+)"\) i \.(R\d)'$/u.exec(line);
          assert.ok(match, "only GetFileAttributesW is modelled: " + line);
          const path = expand(match[1] as string);
          let attributes = -1;
          if ((faults.unreadableAttributes ?? []).includes(path)) attributes = -1;
          else if (disk.links.has(path)) attributes = 0x400 | 0x10;
          else if (isDir(disk, path)) attributes = 0x10;
          else {
            const found = locate(disk, path);
            if (found !== undefined && found.files.has(found.rel)) attributes = 0x20;
          }
          setVar("$" + match[2], String(attributes));
          break;
        }
        case "IntOp": {
          const [, a, operator, b] = args as [string, string, string, string];
          assert.ok(operator === "&" || operator === "+", "only IntOp & and + are modelled");
          setVar(raw[0] as string, String(operator === "&" ? Number(a) & Number(b) : Number(a) + Number(b)));
          break;
        }
        case "Sleep":
          slept += Number(args[0]);
          assert.ok(slept <= 60_000, "the installer sleeps more than a minute in all");
          break;
        case "IntCmp": {
          const [a, b, equal, less = "0", more = "0"] = args as [string, string, string, string?, string?];
          const x = Number(a);
          const y = Number(b);
          assert.ok(Number.isFinite(x) && Number.isFinite(y), "IntCmp on a non-number: " + line);
          pc = target(x === y ? equal : x < y ? less : more, pc);
          break;
        }
        case "Push":
          stack.push(args[0] as string);
          break;
        case "Pop": {
          assert.ok(stack.length > 0, "Pop on an empty stack");
          setVar(raw[0] as string, stack.pop() as string);
          break;
        }
        case "Call": {
          // Reads a .lnk through COM; windows-nsis-real.test.ts runs it.
          if (raw[0] === "goat2_shortcut_target" || raw[0] === "un.goat2_shortcut_target") {
            const link = vars.get("$R0") as string;
            setVar("$R1", link === START + "\\Electron.lnk" ? disk.electronShortcut : link === START + "\\" + APP + ".lnk" && disk.shortcut ? disk.shortcutTarget : "");
            break;
          }
          // The user PATH, edited in Windows memory: windows-nsis-real.test.ts runs that, here only when and for what counts.
          if (raw[0] === "goat2_path_add") {
            const dir = vars.get("$R0") as string;
            const before = [vars.get("$R1"), vars.get("$R2")];
            const at = disk.userPath.findIndex((entry) => before.includes(entry));
            if (!disk.userPath.includes(dir)) disk.userPath.splice(at < 0 ? disk.userPath.length : at, 0, dir);
            break;
          }
          if (raw[0] === "un.goat2_path_remove") {
            disk.userPath = disk.userPath.filter((entry) => entry !== vars.get("$R0"));
            break;
          }
          const code = exec(blockLines("Function " + raw[0], "FunctionEnd", arch));
          if (code !== undefined) return code;
          break;
        }
        case "StrCpy": {
          let value = args[1] as string;
          if (raw.length > 2) {
            const start = args[3] === undefined || args[3] === "" ? 0 : Number(args[3]);
            assert.ok(Number.isFinite(start), "StrCpy start " + line);
            const from = start < 0 ? Math.max(0, value.length + start) : Math.min(Math.max(start, 0), value.length);
            const token = args[2] as string;
            let maxlen = token === "" ? value.length - from : Number(token);
            assert.ok(Number.isFinite(maxlen), "StrCpy maxlen " + line);
            if (maxlen < 0) maxlen = Math.max(0, value.length - from + maxlen);
            value = value.slice(from, from + Math.max(0, maxlen));
          }
          setVar(raw[0] as string, value);
          break;
        }
        case "CreateShortcut":
          disk.shortcut = true;
          disk.shortcutTarget = args[1] as string;
          disk.shortcutWrites++;
          break;
        case "WriteRegStr":
        case "WriteRegDWORD": {
          const subkey = args[1] as string;
          const name = args[2] as string;
          // NSIS decodes escaped double quotes before writing a registry string.
          const val = (args[3] as string).replaceAll('$\\"', '"');
          let keyMap = disk.registryKeys.get(subkey);
          if (keyMap === undefined) {
            keyMap = new Map();
            disk.registryKeys.set(subkey, keyMap);
          }
          keyMap.set(name, val);
          disk.registry.set(name, val);
          break;
        }
        case "DeleteRegKey": {
          const subkey = args[1] as string;
          for (const key of [...disk.registryKeys.keys()]) { if (key === subkey || key.startsWith(subkey + "\\")) disk.registryKeys.delete(key); }
          if (disk.registryKeys.size === 0) disk.registry.clear();
          break;
        }
        case "DeleteRegValue": disk.registryKeys.get(args[1] as string)?.delete(args[2] as string); break;
        default:
          assert.fail("unmodelled NSIS line: " + line);
      }
    }
    return undefined;
  };
  const code = exec(blockLines('Section "' + section + '"', "SectionEnd", arch));
  if (code === -1) return KILLED;
  assert.equal(stack.length, 0, "the stack is balanced");
  return code ?? 0;
}

/** GOAT installed by the shipped installer (old version) in dir, with optional extra folders. */
export function installedDisk(
  dir = DEFAULT_DIR,
  extraFiles: readonly string[] = [],
  extra: Array<[string, string[], (UninstallerKind | undefined)?, string?]> = [],
): Disk {
  const disk = emptyDisk();
  disk.shortcut = true;
  disk.shortcutTarget = dir + "\\" + EXE;
  const files = new Set([...OLD_FILES, "Uninstall.exe", ...extraFiles]);
  disk.folders.set(dir, files);
  disk.uninstallers.set(files, "shipped");
  disk.registry.set("InstallLocation", dir);
  disk.registry.set("DisplayVersion", OLD_VERSION);
  for (const [folder, contents, kind, markerText] of extra) {
    const set = new Set(contents);
    disk.folders.set(folder, set);
    if (kind !== undefined) disk.uninstallers.set(set, kind);
    if (markerText !== undefined) textsOf(disk, set).set(MARKER, markerText);
  }
  return disk;
}

/** A folder of the person's own outside GOAT, which a link beside the install points to. */
export function addPhotos(disk: Disk, files: readonly string[] = ["holiday.jpg"]): void {
  disk.folders.set(PHOTOS, new Set(files));
}

export const sorted = (files: Set<string> | undefined) => [...(files ?? [])].sort();
export const NEW_INSTALL = [...STAGE, "Uninstall.exe"].sort();
export const OLD_INSTALL = [...OLD_FILES, "Uninstall.exe"].sort();

export function assertOldInstallKept(disk: Disk, dir = DEFAULT_DIR): void {
  assert.deepEqual(sorted(disk.folders.get(dir)), OLD_INSTALL);
  assert.equal(disk.registry.get("InstallLocation"), dir);
  assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
  assert.equal(disk.shortcut, true);
}

export function assertUpdated(disk: Disk, others: readonly string[] = []): void {
  assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
  assert.deepEqual([...disk.folders.keys()].sort(), [DEFAULT_DIR, ...others].sort(), "nothing is left beside the install");
  assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
  assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
  assert.equal(disk.shortcut, true);
}

export function markerText(disk: Disk, dir: string): string | undefined {
  const files = disk.folders.get(dir);
  if (files === undefined || !files.has(MARKER)) return undefined;
  return disk.texts.get(files)?.get(MARKER) ?? "";
}
