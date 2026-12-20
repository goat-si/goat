import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  WINDOWS_UPDATE_FOLDER_MARKER as DESKTOP_MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT as DESKTOP_MARKER_TEXT,
} from "../../apps/desktop/src/updates/windowsUpdateInstaller.ts";
import {
  buildWindowsNsisScript,
  WINDOWS_UPDATE_FOLDER_MARKER as MARKER,
  WINDOWS_UPDATE_FOLDER_MARKER_TEXT as MARKER_TEXT,
} from "./windows-nsis-script.ts";

// Model setup.exe /S, including case-sensitive StrCmpS, negative StrCpy lengths and locked
// in-place uninstallers (_?=<folder>). Uninstall from a temporary copy also deletes the executable.
const APP = "GOAT 2 (Nightly)";
const EXE = "GOAT 2 (Nightly).exe";
const LOCALAPPDATA = "C:\\Users\\Jane Doe\\AppData\\Local";
const DEFAULT_DIR = LOCALAPPDATA + "\\Programs\\" + APP;
const OLD_DIR = DEFAULT_DIR + ".update-old";
const NEW_DIR = DEFAULT_DIR + ".update-new";
const TEMP = LOCALAPPDATA + "\\Temp";
const START = "C:\\Start";
const PHOTOS = "D:\\Photos";
const STAGE = ["GOAT 2 (Nightly).exe", "resources\\app.asar", "resources\\bin\\goat2-host.exe", "resources\\goat2-uninstall-close.ps1", "locales\\en-US.pak"];
const OLD_FILES = ["GOAT 2 (Nightly).exe", "resources\\app.asar", "resources\\bin\\goat2-host.exe", "resources\\old-only.dll"];
// #4262: files an earlier in-place install left in the helper folders; no uninstaller lists them.
const STALE_FILES = ["resources\\forge-helper\\node_modules\\old-dep\\index.js", "resources\\forge-helper\\stale.js"];
const NEW_VERSION = "0.2.0-nightly.20261206.1";
const OLD_VERSION = "0.1.0-nightly.20261201.1";

type UninstallerKind = "shipped" | "current";

interface Disk {
  readonly folders: Map<string, Set<string>>;
  readonly registry: Map<string, string>;
  readonly registryKeys: Map<string, Map<string, string>>;
  shortcut: boolean;
  readonly uninstallers: WeakMap<Set<string>, UninstallerKind>;
  readonly texts: WeakMap<Set<string>, Map<string, string>>;
  readonly links: Map<string, string>;
  readonly tempFiles: Set<string>;
}

interface Faults {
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
}

const KILLED = "killed";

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

function blockLines(start: string, end: string): string[] {
  const lines = script().split("\n");
  const from = lines.indexOf(start);
  assert.ok(from >= 0, "missing " + start);
  const to = lines.indexOf(end, from);
  return lines.slice(from + 1, to).map((line) => line.trim()).filter((line) => line.length > 0);
}

function words(line: string): string[] {
  return [...line.matchAll(/"((?:[^"$]|\$\\"|\$(?!\\"))*)"|(\S+)/gu)].slice(1).map((m) => m[1] ?? m[2] ?? "");
}

function emptyDisk(): Disk {
  return { folders: new Map(), registry: new Map(), registryKeys: new Map(), shortcut: false, uninstallers: new WeakMap(), texts: new WeakMap(), links: new Map(), tempFiles: new Set() };
}

/** A path with any link in it replaced by the folder the link points to (what Windows opens). */
function follow(disk: Disk, path: string): string {
  for (const [link, target] of disk.links) {
    if (path === link || path.startsWith(link + "\\")) return target + path.slice(link.length);
  }
  return path;
}

/** The top folder holding path (after links) and the path relative to it ("" for the folder itself). */
function locate(disk: Disk, path: string): { files: Set<string>; rel: string; top: string } | undefined {
  const real = follow(disk, path);
  for (const top of [...disk.folders.keys()].sort((a, b) => b.length - a.length)) {
    if (real === top) return { files: disk.folders.get(top) as Set<string>, rel: "", top };
    if (real.startsWith(top + "\\")) return { files: disk.folders.get(top) as Set<string>, rel: real.slice(top.length + 1), top };
  }
  return undefined;
}

function isDir(disk: Disk, path: string): boolean {
  const real = follow(disk, path);
  if ([...disk.links.keys()].some((link) => link.startsWith(real + "\\"))) return true;
  const found = locate(disk, real);
  if (found === undefined) return false;
  if (found.rel === "") return true;
  return [...found.files].some((file) => file.startsWith(found.rel + "\\"));
}

function listDir(disk: Disk, path: string): string[] | undefined {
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

function textsOf(disk: Disk, files: Set<string>): Map<string, string> {
  let texts = disk.texts.get(files);
  if (texts === undefined) {
    texts = new Map();
    disk.texts.set(files, texts);
  }
  return texts;
}

function putFile(disk: Disk, path: string): void {
  if (path.startsWith(TEMP + "\\")) {
    disk.tempFiles.add(path);
    return;
  }
  const found = locate(disk, path);
  assert.ok(found !== undefined && found.rel !== "", "cannot model a file at " + path);
  found.files.add(found.rel);
}

function takeFile(disk: Disk, path: string): boolean {
  if (path.startsWith(TEMP + "\\")) return disk.tempFiles.delete(path);
  const found = locate(disk, path);
  if (found === undefined || !found.files.has(found.rel)) return false;
  found.files.delete(found.rel);
  return true;
}

function executableFromCommand(command: string): string {
  if (command.startsWith('"')) {
    const end = command.indexOf('"', 1);
    return end > 1 ? command.slice(1, end) : "";
  }
  return command.split(/\s+/u)[0] ?? "";
}

function runShippedUninstaller(disk: Disk, dir: string): void {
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
function run(
  disk: Disk,
  section: "Install" | "Uninstall",
  instdirArg?: string,
  faults: Faults = {},
  running?: string,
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
      .replaceAll("$TEMP", TEMP)
      .replaceAll("$WINDIR", "C:\\Windows")
      .replaceAll("$SMPROGRAMS", START)
      .replaceAll("$LOCALAPPDATA", LOCALAPPDATA);
    for (const [name, v] of vars) out = out.replaceAll(name, v);
    return out;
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
          // The model drives installers and uninstallers the way the updater and quiet uninstall do: with /S.
          pc = target(args[0] as string, pc);
          break;
        case "nsExec::ExecToStack": {
          const expanded = expand(line);
          const match = /^nsExec::ExecToStack '"?powershell\.exe"? -NoProfile -ExecutionPolicy Bypass -File "([^"]+)" "([^"]+)" "([^"]+)" (scan|close|protocol) ([\w-]+) "([^"]+)"'$/u.exec(expanded);
          assert.ok(match, "only the generated uninstall helper invocation is modelled: " + line);
          const [, helper, installDir, proof, mode, scheme, helperCopy] = match;
          assert.equal(installDir, instdir);
          assert.equal(scheme, "goat2-nightly");
          if (mode === "scan") {
            takeFile(disk, proof);
            if (faults.ownedProcesses === true) putFile(disk, proof);
            const source = locate(disk, helper);
            if (source !== undefined && source.files.has(source.rel)) putFile(disk, helperCopy);
          } else if (mode === "close") {
            takeFile(disk, proof);
            if (faults.ownedProcesses !== true || faults.closeOwnedProcesses !== false) {
              locked.delete(instdir + "\\" + EXE);
              locked.delete(instdir + "\\resources\\bin\\goat2-host.exe");
              putFile(disk, proof);
            }
          } else {
            assert.equal(helper, helperCopy, "protocol cleanup uses the helper copy left before file deletion");
            takeFile(disk, proof);
            const root = "Software\\Classes\\" + scheme;
            const commandKey = root + "\\shell\\open\\command";
            const command = disk.registryKeys.get(commandKey)?.get("") ?? "";
            if (executableFromCommand(command).toLowerCase() === (instdir + "\\" + EXE).toLowerCase()) {
              for (const key of [...disk.registryKeys.keys()]) {
                if (key === root || key.startsWith(root + "\\")) disk.registryKeys.delete(key);
              }
              // Keep the legacy flat registry view in sync, just like DeleteRegKey below.
              if (disk.registryKeys.size === 0) disk.registry.clear();
            }
            putFile(disk, proof);
          }
          break;
        }
        case "ReadRegStr": {
          const keyMap = disk.registryKeys.get(args[2] as string);
          setVar(raw[0] as string, keyMap?.get(args[3] as string) ?? disk.registry.get(args[3] as string) ?? "");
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
            break;
          }
          if (path.startsWith(TEMP + "\\")) {
            if (!disk.tempFiles.delete(path)) errors = true;
            break;
          }
          const found = locate(disk, path);
          if ((running !== undefined && path.toLowerCase() === running.toLowerCase()) || disk.links.has(path) || locked.has(follow(disk, path)) || found === undefined || !found.files.has(found.rel)) {
            errors = true;
            break;
          }
          found.files.delete(found.rel);
          disk.texts.get(found.files)?.delete(found.rel);
          break;
        }
        case "MessageBox":
          assert.match(line, /\/SD ID[A-Z]+(?:\s|$)/u, "a message box without a silent default blocks /S: " + line);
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
          const code = exec(blockLines("Function " + raw[0], "FunctionEnd"));
          if (code !== undefined) return code;
          break;
        }
        case "StrCpy": {
          let value = args[1] as string;
          if (raw.length > 2) {
            const start = raw[3] === undefined || raw[3] === "" ? 0 : Number(raw[3]);
            assert.ok(Number.isFinite(start), "StrCpy start " + line);
            const from = start < 0 ? Math.max(0, value.length + start) : Math.min(Math.max(start, 0), value.length);
            const token = raw[2] as string;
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
  const code = exec(blockLines('Section "' + section + '"', "SectionEnd"));
  if (code === -1) return KILLED;
  assert.equal(stack.length, 0, "the stack is balanced");
  return code ?? 0;
}

/** GOAT installed by the shipped installer (old version) in dir, with optional extra folders. */
function installedDisk(
  dir = DEFAULT_DIR,
  extraFiles: readonly string[] = [],
  extra: Array<[string, string[], (UninstallerKind | undefined)?, string?]> = [],
): Disk {
  const disk = emptyDisk();
  disk.shortcut = true;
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
function addPhotos(disk: Disk, files: readonly string[] = ["holiday.jpg"]): void {
  disk.folders.set(PHOTOS, new Set(files));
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

function assertUpdated(disk: Disk, others: readonly string[] = []): void {
  assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
  assert.deepEqual([...disk.folders.keys()].sort(), [DEFAULT_DIR, ...others].sort(), "nothing is left beside the install");
  assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
  assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
  assert.equal(disk.shortcut, true);
}

function markerText(disk: Disk, dir: string): string | undefined {
  const files = disk.folders.get(dir);
  if (files === undefined || !files.has(MARKER)) return undefined;
  return disk.texts.get(files)?.get(MARKER) ?? "";
}

describe("Windows NSIS installer run with /S", () => {
  it("the desktop updater knows the installer's marker (it refuses before quitting where the installer would)", () => {
    assert.equal(DESKTOP_MARKER, MARKER);
    assert.equal(DESKTOP_MARKER_TEXT, MARKER_TEXT);
  });

  it("installs fresh when nothing is installed and records the install folder", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), NEW_INSTALL);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.registry.get("DisplayVersion"), NEW_VERSION);
    assert.equal(disk.shortcut, true);
  });

  it("replaces an existing install as a whole: no file of the old version survives", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("#4262: an install holding files no uninstaller knows is replaced without leaving a folder beside it, and the next update runs", () => {
    const disk = installedDisk(DEFAULT_DIR, STALE_FILES);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("#4262: removes an old folder an earlier run marked, files no uninstaller knows included", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("removes an interrupted update's folder whose marker was created but never written", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[NEW_DIR, [MARKER, "Uninstall.exe", "resources\\app.asar"], "current", ""]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("writes its marker text into both folders before the swap", () => {
    const disk = installedDisk();
    // Killed at the first Delete, right after the swap: the old folder beside the install is marked, and the new
    // install still carries the marker it got as update-new.
    assert.equal(run(disk, "Install", DEFAULT_DIR, { killAfterDeletes: 0 }), KILLED);
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
    assert.equal(markerText(disk, DEFAULT_DIR), MARKER_TEXT);
  });

  it("killed while removing the old folder: the folder stays marked and the next run removes it", () => {
    const disk = installedDisk(DEFAULT_DIR, STALE_FILES);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { killAfterDeletes: 3 }), KILLED);
    assert.ok(disk.folders.has(OLD_DIR), "the kill left the old folder");
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("a file in use keeps the old folder marked, and the next run removes it", () => {
    const disk = installedDisk(DEFAULT_DIR, STALE_FILES);
    const busy = OLD_DIR + "\\" + STALE_FILES[0];
    assert.equal(run(disk, "Install", DEFAULT_DIR, { locked: [busy] }), 0);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), [MARKER, STALE_FILES[0] as string].sort());
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk);
  });

  it("removes a link inside a marked folder as a link and never deletes what it points to", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    addPhotos(disk);
    disk.links.set(OLD_DIR + "\\resources\\forge-helper\\cache", PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk, [PHOTOS]);
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg"]);
    assert.equal(disk.links.size, 0);
  });
  it("removes a leftover that is itself a link as a link, even when the folder it points to carries the marker", () => {
    const disk = installedDisk();
    addPhotos(disk, ["holiday.jpg", MARKER]);
    textsOf(disk, disk.folders.get(PHOTOS) as Set<string>).set(MARKER, MARKER_TEXT);
    disk.links.set(OLD_DIR, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assertUpdated(disk, [PHOTOS]);
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg", MARKER].sort());
  });
  it("never follows a link inside a marked folder that cannot be removed; the folder stays marked", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    addPhotos(disk);
    const link = OLD_DIR + "\\resources\\forge-helper\\cache";
    disk.links.set(link, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { linkRemovalFails: [link] }), 6, "the leftover stays in the way");
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg"], "nothing the link points to is deleted");
    assert.ok(disk.links.has(link));
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT, "the folder stays marked for a later run");
    assertOldInstallKept(disk);
  });
  it("never follows a leftover that is itself a link when the link cannot be removed", () => {
    const disk = installedDisk();
    addPhotos(disk, ["holiday.jpg", MARKER]);
    textsOf(disk, disk.folders.get(PHOTOS) as Set<string>).set(MARKER, MARKER_TEXT);
    disk.links.set(OLD_DIR, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { linkRemovalFails: [OLD_DIR] }), 6);
    assert.deepEqual(sorted(disk.folders.get(PHOTOS)), ["holiday.jpg", MARKER].sort());
  });
  it("touches nothing through a leftover link it cannot remove, not even the marker the folder it points to holds", () => {
    const disk = installedDisk();
    addPhotos(disk, [MARKER]);
    textsOf(disk, disk.folders.get(PHOTOS) as Set<string>).set(MARKER, MARKER_TEXT);
    disk.links.set(OLD_DIR, PHOTOS);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { linkRemovalFails: [OLD_DIR], killAfterDeletes: 0 }), 6);
    assert.equal(markerText(disk, PHOTOS), MARKER_TEXT);
  });
  it("never opens a folder whose attributes cannot be read", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, ...STALE_FILES], undefined, MARKER_TEXT]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { unreadableAttributes: [OLD_DIR + "\\resources"] }), 6);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), [MARKER, ...STALE_FILES].sort());
    assert.equal(markerText(disk, OLD_DIR), MARKER_TEXT);
  });
  it("never touches a folder beside the install whose marker file holds other text, and stops (exit 6)", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, "photo.jpg"], undefined, "my notes"]]);
    assert.equal(run(disk, "Install"), 6);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), [MARKER, "photo.jpg"].sort());
    assertOldInstallKept(disk);
  });
  it("the marker text is compared case-sensitively", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, "photo.jpg"], undefined, MARKER_TEXT.toUpperCase()]]);
    assert.equal(run(disk, "Install"), 6);
    assert.ok(disk.folders.has(OLD_DIR));
  });
  it("never touches a folder beside the install that this installer did not make, and stops (exit 6)", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[NEW_DIR, ["Uninstall.exe", "photo.jpg"], "shipped"]]);
    assert.equal(run(disk, "Install"), 6);
    assert.deepEqual(sorted(disk.folders.get(NEW_DIR)), ["Uninstall.exe", "photo.jpg"]);
    assertOldInstallKept(disk);
    const message = script().split("\n").find((line) => line.includes("MessageBox") && line.includes(".update-new"));
    assert.ok(message?.includes("$INSTDIR.update-new"), "the message names the folder: " + message);
  });
  it("leaves the old install untouched and exits 4 while GOAT still runs from it", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { inUse: [DEFAULT_DIR] }), 4);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    assert.equal(markerText(disk, DEFAULT_DIR), undefined, "the install that stays is not marked");
  });
  it("removes a marked leftover of a shipped install and keeps the uninstall entry when the update then fails", () => {
    const disk = installedDisk(DEFAULT_DIR, [], [[OLD_DIR, [MARKER, "Uninstall.exe", ...OLD_FILES], "shipped", ""]]);
    assert.equal(run(disk, "Install", DEFAULT_DIR, { inUse: [DEFAULT_DIR] }), 4);
    assertOldInstallKept(disk);
    assert.equal(disk.folders.has(OLD_DIR), false);
  });
  it("restores the old install and exits 5 when the new folder cannot be moved in", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { renameFails: [NEW_DIR + " -> " + DEFAULT_DIR] }), 5);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });
  it("#4764: retries each swap rename a scanner holds for a moment, and the update completes", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFailsTimes: { [DEFAULT_DIR + " -> " + OLD_DIR]: 3, [NEW_DIR + " -> " + DEFAULT_DIR]: 5 },
    });
    assert.equal(code, 0);
    assertUpdated(disk);
  });
  it("#4764: retries moving the old install back after a failed swap (exit 5, not 7)", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFails: [NEW_DIR + " -> " + DEFAULT_DIR],
      renameFailsTimes: { [OLD_DIR + " -> " + DEFAULT_DIR]: 4 },
    });
    assert.equal(code, 5);
    assertOldInstallKept(disk);
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
  });
  it("exits 3 without touching the old install when unpacking fails", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR, { unpackFailsIn: NEW_DIR }), 3);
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
  it("registers the old app where it is (exit 7) when it cannot be moved back, and the next run moves it back and updates", () => {
    const disk = installedDisk();
    const code = run(disk, "Install", undefined, {
      renameFails: [NEW_DIR + " -> " + DEFAULT_DIR, OLD_DIR + " -> " + DEFAULT_DIR],
    });
    assert.equal(code, 7);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), OLD_INSTALL, "the old app is complete and unmarked");
    assert.equal(disk.registry.get("InstallLocation"), OLD_DIR);
    assert.equal(disk.registry.get("DisplayVersion"), OLD_VERSION);
    assert.ok(disk.folders.has(NEW_DIR), "the unpacked update is kept");
    // #4764: the next run starts from the registered folder beside the default one, moves it back and updates.
    assert.equal(run(disk, "Install"), 0);
    assertUpdated(disk);
  });
  it("#4764: a recovery run that still cannot move the old app back exits 7 again and keeps it registered where it is", () => {
    const disk = installedDisk(OLD_DIR);
    assert.equal(run(disk, "Install", undefined, { renameFails: [OLD_DIR + " -> " + DEFAULT_DIR] }), 7);
    assertOldInstallKept(disk, OLD_DIR);
    assert.deepEqual([...disk.folders.keys()], [OLD_DIR]);
    // Killed right after the move back: the registry already names the default folder, so the next run updates it.
    const killed = installedDisk(OLD_DIR);
    assert.equal(run(killed, "Install", undefined, { killAfterDeletes: 0 }), KILLED);
    assert.equal(killed.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(run(killed, "Install"), 0);
    assertUpdated(killed);
  });
  it("#4764: a recovery run killed between moving the app back and registering it is finished by the next run", () => {
    const disk = installedDisk(OLD_DIR);
    assert.equal(run(disk, "Install", undefined, { killAfterRenames: 1 }), KILLED);
    assert.equal(disk.registry.get("InstallLocation"), OLD_DIR, "killed before the registry names the default folder");
    assert.deepEqual([...disk.folders.keys()], [DEFAULT_DIR]);
    assert.equal(run(disk, "Install"), 0);
    assertUpdated(disk);
  });
  it("#4764: never treats the folder beside the install as a recovery when the default folder exists (exit 8)", () => {
    const disk = installedDisk(OLD_DIR, [], [[DEFAULT_DIR, [...OLD_FILES, "Uninstall.exe"], "shipped"]]);
    assert.equal(run(disk, "Install"), 8);
    assert.deepEqual(sorted(disk.folders.get(OLD_DIR)), OLD_INSTALL);
    assert.equal(disk.registry.get("InstallLocation"), OLD_DIR);
  });
  it("#4764: a recovery run moves the old app back, then stops (exit 6) at a folder beside it that is not its own", () => {
    const disk = installedDisk(OLD_DIR, [], [[NEW_DIR, ["notes.txt"]]]);
    assert.equal(run(disk, "Install"), 6);
    assertOldInstallKept(disk);
    assert.deepEqual(sorted(disk.folders.get(NEW_DIR)), ["notes.txt"], "a folder this installer did not make is never touched");
    assert.equal(disk.folders.has(OLD_DIR), false);
  });
  it("uninstalls exactly what an update installed", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    // A normal uninstall runs from a copy in %TEMP%, so it deletes Uninstall.exe and then the empty folder.
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.folders.has(DEFAULT_DIR), false);
    assert.equal(disk.registry.size, 0);
    assert.equal(disk.registryKeys.size, 0);
    assert.equal(disk.shortcut, false);
  });
  it("uninstall closes install-owned desktop and host processes before removing the install", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const appExe = DEFAULT_DIR + "\\" + EXE;
    const hostExe = DEFAULT_DIR + "\\resources\\bin\\goat2-host.exe";
    assert.equal(
      run(disk, "Uninstall", DEFAULT_DIR, { ownedProcesses: true, locked: [appExe, hostExe] }),
      0,
    );
    assert.equal(disk.folders.has(DEFAULT_DIR), false);
    assert.equal(disk.registryKeys.size, 0);
    assert.equal(disk.shortcut, false);
  });
  it("uninstall exits 9 before unregistering or deleting files when install-owned processes survive", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const before = sorted(disk.folders.get(DEFAULT_DIR));
    const appExe = DEFAULT_DIR + "\\" + EXE;
    const hostExe = DEFAULT_DIR + "\\resources\\bin\\goat2-host.exe";
    assert.equal(
      run(disk, "Uninstall", DEFAULT_DIR, { ownedProcesses: true, closeOwnedProcesses: false, locked: [appExe, hostExe] }),
      9,
    );
    assert.deepEqual(sorted(disk.folders.get(DEFAULT_DIR)), before);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.shortcut, true);
  });
  it("uninstall exits 9 and keeps registration when any installed file stays locked", () => {
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const lockedFile = DEFAULT_DIR + "\\resources\\app.asar";
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, { locked: [lockedFile] }), 9);
    assert.equal(disk.folders.get(DEFAULT_DIR)?.has("resources\\app.asar"), true);
    assert.equal(disk.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(disk.shortcut, true);
  });
  it("a failed uninstall restores the uninstaller and close helper so closing the lock allows a retry", () => {
    const disk = installedDisk(); assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, { locked: [DEFAULT_DIR + "\\resources\\app.asar"] }), 9);
    assert.deepEqual([disk.folders.get(DEFAULT_DIR)?.has("Uninstall.exe"), disk.folders.get(DEFAULT_DIR)?.has("resources\\goat2-uninstall-close.ps1")], [true, true]);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.deepEqual([disk.folders.has(DEFAULT_DIR), disk.registryKeys.size], [false, 0]);
  });
  it("the uninstaller chooses the native x64 PowerShell through SysNative when it exists", () => {
    assert.match(script(), /[$]WINDIR\\SysNative\\WindowsPowerShell\\v1\.0\\powershell\.exe/u); assert.match(script(), /nsExec::ExecToStack '"?[$]1"? -NoProfile/u);
  });
  it("uninstall removes only the channel protocol command that points at this install", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const root = "Software\\Classes\\goat2-nightly";
    const commandKey = root + "\\shell\\open\\command";
    assert.equal(disk.registryKeys.get(root)?.get("URL Protocol"), "");
    assert.equal(disk.registryKeys.get(commandKey)?.get(""), `"${DEFAULT_DIR}\\${EXE}" -- "%1"`);
    disk.registryKeys.set(commandKey, new Map([["", `"${DEFAULT_DIR}\\${EXE}" "%1"`]]));
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal([...disk.registryKeys.keys()].some((key) => key === root || key.startsWith(root + "\\")), false);

    const foreign = emptyDisk();
    assert.equal(run(foreign, "Install", DEFAULT_DIR), 0);
    foreign.registryKeys.set(commandKey, new Map([["", `"C:\\Other\\${EXE}" "%1"`]]));
    assert.equal(run(foreign, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(foreign.registryKeys.get(commandKey)?.get(""), `"C:\\Other\\${EXE}" "%1"`);
  });
  it("registers the channel AppUserModelId key on install and removes it on uninstall", () => {
    const disk = emptyDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    const aumidKey = "Software\\Classes\\AppUserModelId\\si.goat.goat2.nightly";
    assert.equal(disk.registryKeys.get(aumidKey)?.get("DisplayName"), "GOAT 2 (Nightly)");
    assert.equal(disk.registryKeys.get(aumidKey)?.get("IconUri"), `${DEFAULT_DIR}\\GOAT 2 (Nightly).exe`);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR), 0);
    assert.equal(disk.registryKeys.has(aumidKey), false);
  });
  it("#5740: _?=$INSTDIR runs in place, exits 0, and leaves only the locked uninstaller", () => {
    const running = (DEFAULT_DIR + "\\Uninstall.exe").toLowerCase();
    const disk = installedDisk();
    assert.equal(run(disk, "Install", DEFAULT_DIR), 0);
    assert.equal(run(disk, "Uninstall", DEFAULT_DIR, {}, running), 0);
    assert.deepEqual([sorted(disk.folders.get(DEFAULT_DIR)), disk.registryKeys.size, disk.shortcut], [["Uninstall.exe"], 0, false]);
    const slash = installedDisk();
    assert.equal(run(slash, "Install", DEFAULT_DIR), 0);
    assert.equal(run(slash, "Uninstall", DEFAULT_DIR + "\\", {}, running), 0);
    assert.deepEqual([sorted(slash.folders.get(DEFAULT_DIR)), slash.registryKeys.size], [["Uninstall.exe"], 0]);
  });
  it("#5740: %TEMP% uninstall still exits 9 when Uninstall.exe is locked; in-place still exits 9 on an app file or subdirectory", () => {
    const running = DEFAULT_DIR + "\\Uninstall.exe";
    const temp = installedDisk();
    assert.equal(run(temp, "Install", DEFAULT_DIR), 0);
    assert.equal(run(temp, "Uninstall", DEFAULT_DIR, { locked: [running] }), 9);
    assert.equal(temp.registry.get("InstallLocation"), DEFAULT_DIR);
    assert.equal(temp.shortcut, true);
    assert.deepEqual([temp.folders.get(DEFAULT_DIR)?.has("Uninstall.exe"), temp.folders.get(DEFAULT_DIR)?.has("resources\\goat2-uninstall-close.ps1")], [true, true]);
    const locked = installedDisk();
    assert.equal(run(locked, "Install", DEFAULT_DIR), 0);
    assert.equal(run(locked, "Uninstall", DEFAULT_DIR, { locked: [DEFAULT_DIR + "\\resources\\app.asar"] }, running), 9);
    assert.equal(locked.folders.get(DEFAULT_DIR)?.has("resources\\app.asar"), true);
    assert.equal(locked.registry.get("InstallLocation"), DEFAULT_DIR);
    const stray = installedDisk();
    assert.equal(run(stray, "Install", DEFAULT_DIR), 0);
    stray.folders.get(DEFAULT_DIR)?.add("resources\\stray.txt");
    assert.equal(run(stray, "Uninstall", DEFAULT_DIR, {}, running), 9);
    assert.equal(stray.folders.get(DEFAULT_DIR)?.has("resources\\stray.txt"), true);
    assert.equal(stray.registry.get("InstallLocation"), DEFAULT_DIR);
  });
});

