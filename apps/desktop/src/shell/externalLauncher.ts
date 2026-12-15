// External editor & file manager launcher lifted from GOAT v1:
// - packages/contracts/src/editor.ts (EDITORS, EditorId, EditorLaunchStyle, FileManagerRevealKind)
// - packages/shared/src/editor.ts (resolveEditorCommand, macOS/Windows/Linux bundle & Toolbox discovery, OpenZFS zed probe)
// - apps/server/src/process/externalLauncher.ts (resolveCommandEditorArgs, file-manager open/reveal, .app validation, env sanitization)
// Adapted to plain Node/Electron (no Effect services) with injectable deps for unit testing.
import { execFile as nodeExecFile, spawn as nodeSpawn } from "node:child_process";
import { constants as fsConstants } from "node:fs";
import { access, readdir, realpath, stat } from "node:fs/promises";
import { homedir } from "node:os";
import { desktopHome } from "../app/desktopChannel.ts";
import * as nodePath from "node:path";
import { stripInspectOptions } from "../inspectorGuard.ts";
import { stripPasskeyBridgeEnv } from "../passkeys/passkeyBridgeEnv.ts";
import { editorScanFs } from "./editorScanFs.ts";
import { readEnvInsensitive } from "./shellPath.ts";

export type EditorLaunchStyle = "direct-path" | "goto" | "line-column";

export interface EditorDefinition {
  readonly id: string;
  readonly label: string;
  readonly commands: readonly [string, ...string[]] | null;
  readonly baseArgs?: readonly string[];
  readonly launchStyle: EditorLaunchStyle;
  readonly remoteScheme?: string;
  readonly jetbrainsProductCode?: string;
}

export const EDITORS = [
  {
    id: "cursor",
    label: "Cursor",
    commands: ["cursor"],
    // File and workspace opens must target the IDE even when the Agents Window is active.
    baseArgs: ["--classic"],
    launchStyle: "goto",
    remoteScheme: "cursor",
  },
  { id: "trae", label: "Trae", commands: ["trae"], launchStyle: "goto" },
  { id: "kiro", label: "Kiro", commands: ["kiro"], baseArgs: ["ide"], launchStyle: "goto" },
  {
    id: "vscode",
    label: "VS Code",
    commands: ["code"],
    launchStyle: "goto",
    remoteScheme: "vscode",
  },
  {
    id: "vscode-insiders",
    label: "VS Code Insiders",
    commands: ["code-insiders"],
    launchStyle: "goto",
    remoteScheme: "vscode-insiders",
  },
  {
    id: "vscodium",
    label: "VSCodium",
    commands: ["codium"],
    launchStyle: "goto",
    remoteScheme: "vscodium",
  },
  {
    id: "zed",
    label: "Zed",
    commands: ["zed", "zeditor"],
    launchStyle: "direct-path",
    remoteScheme: "zed",
  },
  {
    id: "antigravity",
    label: "Antigravity",
    // The IDE ships antigravity-ide; agy is the standalone CLI.
    commands: ["antigravity-ide", "agy-ide"],
    launchStyle: "goto",
  },
  {
    id: "idea",
    label: "IntelliJ IDEA",
    commands: ["idea"],
    launchStyle: "line-column",
    jetbrainsProductCode: "IU",
  },
  {
    id: "aqua",
    label: "Aqua",
    commands: ["aqua"],
    launchStyle: "line-column",
    jetbrainsProductCode: "QA",
  },
  {
    id: "clion",
    label: "CLion",
    commands: ["clion"],
    launchStyle: "line-column",
    jetbrainsProductCode: "CL",
  },
  {
    id: "datagrip",
    label: "DataGrip",
    commands: ["datagrip"],
    launchStyle: "line-column",
    jetbrainsProductCode: "DB",
  },
  {
    id: "dataspell",
    label: "DataSpell",
    commands: ["dataspell"],
    launchStyle: "line-column",
    jetbrainsProductCode: "DS",
  },
  {
    id: "goland",
    label: "GoLand",
    commands: ["goland"],
    launchStyle: "line-column",
    jetbrainsProductCode: "GO",
  },
  {
    id: "phpstorm",
    label: "PhpStorm",
    commands: ["phpstorm"],
    launchStyle: "line-column",
    jetbrainsProductCode: "PS",
  },
  {
    id: "pycharm",
    label: "PyCharm",
    commands: ["pycharm"],
    launchStyle: "line-column",
    jetbrainsProductCode: "PY",
  },
  {
    id: "rider",
    label: "Rider",
    commands: ["rider"],
    launchStyle: "line-column",
    jetbrainsProductCode: "RD",
  },
  {
    id: "rubymine",
    label: "RubyMine",
    commands: ["rubymine"],
    launchStyle: "line-column",
    jetbrainsProductCode: "RM",
  },
  {
    id: "rustrover",
    label: "RustRover",
    commands: ["rustrover"],
    launchStyle: "line-column",
    jetbrainsProductCode: "RR",
  },
  {
    id: "webstorm",
    label: "WebStorm",
    commands: ["webstorm"],
    launchStyle: "line-column",
    jetbrainsProductCode: "WS",
  },
  { id: "file-manager", label: "File Manager", commands: null, launchStyle: "direct-path" },
] as const satisfies ReadonlyArray<EditorDefinition>;

export type EditorId = (typeof EDITORS)[number]["id"];
export type FileManagerRevealKind = "finder" | "file-explorer" | "files";

const EDITOR_BY_ID = new Map<string, (typeof EDITORS)[number]>(EDITORS.map((e) => [e.id, e]));

export function isEditorId(value: unknown): value is EditorId {
  return typeof value === "string" && EDITOR_BY_ID.has(value);
}

export interface TargetPathAndPosition {
  readonly path: string;
  readonly line: string;
  readonly column: string | undefined;
}

export interface OpenInEditorInput {
  readonly path: string;
  readonly editor: EditorId;
  readonly line?: number;
  readonly col?: number;
  readonly projectRoot?: string;
  readonly reveal?: boolean;
}

export interface AvailableEditorsSnapshot {
  readonly editors: readonly EditorId[];
  readonly revealKind: FileManagerRevealKind | null;
}

export interface LauncherFs {
  stat(filePath: string): Promise<{ isFile(): boolean; isDirectory(): boolean }>;
  accessExecutable(filePath: string): Promise<boolean>;
  readdir(dirPath: string): Promise<readonly string[]>;
  realpath(filePath: string): Promise<string>;
}

export interface SpawnDetachedRequest {
  readonly command: string;
  readonly args: readonly string[];
  readonly env: NodeJS.ProcessEnv;
  readonly windowsVerbatimArguments?: boolean;
}

export interface ExternalLauncherDeps {
  readonly platform?: NodeJS.Platform;
  readonly getEnv?: () => NodeJS.ProcessEnv;
  readonly homeDirectory?: string;
  readonly fs?: LauncherFs;
  readonly probeZed?: (command: string, env: NodeJS.ProcessEnv) => Promise<boolean>;
  readonly spawnDetached?: (request: SpawnDetachedRequest) => Promise<void>;
  readonly showItemInFolder?: (filePath: string) => void | Promise<void>;
  readonly openPath?: (filePath: string) => Promise<string>;
  readonly now?: () => number;
  readonly cacheTtlMs?: number;
}

const CONTROL_CHAR_PATTERN = /[\u0000-\u001f\u007f]/;
// cmd.exe metacharacters, quotes, and control chars that could break out of /d /s /c quoting.
const WINDOWS_CMD_UNSAFE_PATTERN = /[\u0000-\u001f\u007f"&|<>^%!]/;
const WINDOWS_DRIVE_ABSOLUTE_PATTERN = /^[A-Za-z]:[\\/]/;
const TARGET_WITH_POSITION_PATTERN = /^(.*?):(\d+)(?::(\d+))?$/;
const EDITOR_DISCOVERY_CACHE_TTL_MS = 60_000;
const ZED_PROBE_TIMEOUT_MS = 2_000;

const INSTALL_NAMES: Partial<Record<EditorId, ReadonlyArray<string>>> = {
  vscode: ["Visual Studio Code"],
  "vscode-insiders": ["Visual Studio Code - Insiders"],
  // `Antigravity.app` is the separate Hub, not the IDE.
  antigravity: ["Antigravity IDE"],
  idea: ["IntelliJ IDEA", "IntelliJ IDEA CE", "IntelliJ IDEA Ultimate"],
  pycharm: ["PyCharm", "PyCharm CE"],
  rider: ["Rider", "JetBrains Rider"],
};

const defaultLauncherFs: LauncherFs = {
  stat: (filePath) => stat(filePath),
  accessExecutable: async (filePath) => {
    try {
      await access(filePath, fsConstants.X_OK);
      return true;
    } catch {
      return false;
    }
  },
  readdir: (dirPath) => readdir(dirPath),
  realpath: (filePath) => realpath(filePath),
};

export function expandHomePath(inputPath: string, homeDirectory: string): string {
  if (homeDirectory.length === 0) return inputPath;
  if (inputPath === "~") return homeDirectory;
  if (inputPath.startsWith("~/") || inputPath.startsWith("~\\")) {
    return `${homeDirectory}${inputPath.slice(1)}`;
  }
  return inputPath;
}

export function validateTargetPath(rawPath: string): string {
  const trimmed = rawPath.trim();
  if (trimmed.length === 0) {
    throw new Error("Target path must be a non-empty string.");
  }
  if (CONTROL_CHAR_PATTERN.test(trimmed)) {
    throw new Error("Target path contains invalid control characters.");
  }
  return trimmed;
}

/**
 * Enforces an absolute local filesystem path: rejects relative paths, leading `-` flag injection,
 * POSIX `//` prefixes, Windows UNC (`\\server\share`, `//server/share`), device paths (`\\?\`, `\\.\`),
 * and drive-relative paths (`C:foo`).
 */
export function validateAbsoluteLocalPath(rawPath: string, platform: NodeJS.Platform): string {
  const validated = validateTargetPath(rawPath);
  if (validated.startsWith("-")) {
    throw new Error("Target path must not start with '-'.");
  }
  if (platform === "win32") {
    if (!WINDOWS_DRIVE_ABSOLUTE_PATTERN.test(validated)) {
      throw new Error("Target path must be an absolute local Windows drive path.");
    }
    return validated;
  }
  if (!validated.startsWith("/") || validated.startsWith("//")) {
    throw new Error("Target path must be an absolute local path.");
  }
  return validated;
}

/**
 * Resolves a safe `cmd.exe /d /s /c` launch for Windows `.cmd`/`.bat` shims (Node 22+ rejects
 * direct `spawn` of `.cmd`/`.bat` with `shell: false` via EINVAL). Rejects any cmd metacharacter
 * or trailing backslash that could escape quoting.
 */
export function resolveWindowsCmdShimLaunch(
  command: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
): {
  readonly command: string;
  readonly args: readonly string[];
  readonly windowsVerbatimArguments: boolean;
} {
  const tokens = [command, ...args];
  for (const token of tokens) {
    if (WINDOWS_CMD_UNSAFE_PATTERN.test(token) || token.endsWith("\\")) {
      throw new Error("Cannot invoke Windows command shim with unsafe characters in arguments.");
    }
  }
  const windowsRoot = readEnvInsensitive(env, "SYSTEMROOT", "WINDIR") || String.raw`C:\Windows`;
  const comspec = readEnvInsensitive(env, "COMSPEC") || `${windowsRoot}\\System32\\cmd.exe`;
  const quotedLine = tokens.map((token) => `"${token}"`).join(" ");
  return {
    command: comspec,
    args: ["/d", "/s", "/c", `"${quotedLine}"`],
    windowsVerbatimArguments: true,
  };
}

export function parseTargetPathAndPosition(target: string): TargetPathAndPosition | null {
  const match = TARGET_WITH_POSITION_PATTERN.exec(target);
  if (!match?.[1] || !match[2]) return null;
  return {
    path: match[1],
    line: match[2],
    column: match[3],
  };
}

export function formatTargetWithPosition(rawPath: string, line?: number, col?: number): string {
  const validated = validateTargetPath(rawPath);
  if (line === undefined) return validated;
  if (!Number.isInteger(line) || line < 1) {
    throw new Error(`Invalid line number: ${String(line)}`);
  }
  if (col !== undefined && (!Number.isInteger(col) || col < 1)) {
    throw new Error(`Invalid column number: ${String(col)}`);
  }
  // If caller already appended :line[:col], keep it untouched.
  if (parseTargetPathAndPosition(validated) !== null) return validated;
  return col !== undefined ? `${validated}:${line}:${col}` : `${validated}:${line}`;
}

export function resolveCommandEditorArgs(
  editor: (typeof EDITORS)[number],
  target: string,
  isDirectory: boolean,
  projectRoot: string | undefined,
): readonly string[] {
  const parsedTarget = parseTargetPathAndPosition(target);
  switch (editor.launchStyle) {
    case "direct-path":
      return [target];
    case "goto":
      if (isDirectory && parsedTarget === null) return ["--new-window", target];
      return parsedTarget !== null ? ["--goto", target] : [target];
    case "line-column":
      if (parsedTarget === null) return [target];
      return [
        ...(projectRoot === undefined ? [] : [projectRoot]),
        "--line",
        parsedTarget.line,
        // JetBrains IDEs count `--column` from 0; targets count columns from 1.
        ...(parsedTarget.column === undefined
          ? []
          : ["--column", String(Math.max(0, Number(parsedTarget.column) - 1))]),
        parsedTarget.path,
      ];
  }
}

/**
 * Strips Electron Node-mode, GOAT 2 internal (`GOAT2_*`), and Node inspector environment variables
 * before launching an external editor process (v1 readExternalLaunchEnv + GOAT 2 inspectorGuard).
 */
export function sanitizeExternalLaunchEnv(env: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  const sanitized: NodeJS.ProcessEnv = { ...env };
  delete sanitized.ELECTRON_RUN_AS_NODE;
  stripPasskeyBridgeEnv(sanitized);
  for (const key of Object.keys(sanitized)) {
    if (key.startsWith("GOAT2_")) {
      delete sanitized[key];
    }
  }
  stripInspectOptions(sanitized, false);
  return sanitized;
}

// The nearest Zed folder identifies the channel, even below a user named zedpreview.
export function isPrereleaseZedPath(filePath: string): boolean {
  const segments = filePath.split(/[\\/]/).slice(0, -1);
  let install: string | undefined;
  for (let i = segments.length - 1; i >= 0; i -= 1) {
    const folder = segments[i];
    if (folder !== undefined && folder.toLowerCase().includes("zed")) {
      install = folder.toLowerCase();
      break;
    }
  }
  return install !== undefined && (install.includes("nightly") || install.includes("preview"));
}

// Prefix-only matches could select Insiders when resolving stable VS Code.
export function isVersionedBundle(entry: string, name: string): boolean {
  if (!entry.startsWith(`${name} `) || !entry.endsWith(".app")) return false;
  return /^\d[\d.]*$/.test(entry.slice(name.length + 1, -".app".length));
}

function readEnvPath(env: NodeJS.ProcessEnv): string {
  return readEnvInsensitive(env, "PATH", "Path", "path") ?? "";
}

function resolveWindowsPathExtensions(env: NodeJS.ProcessEnv): readonly string[] {
  const rawValue = readEnvInsensitive(env, "PATHEXT");
  const fallback = [".COM", ".EXE", ".BAT", ".CMD"];
  if (!rawValue) return fallback;
  const parsed: string[] = [];
  for (const entry of rawValue.split(";")) {
    const trimmed = entry.trim();
    if (trimmed.length === 0) continue;
    parsed.push(trimmed.startsWith(".") ? trimmed.toUpperCase() : `.${trimmed.toUpperCase()}`);
  }
  return parsed.length > 0 ? Array.from(new Set(parsed)) : fallback;
}

function resolveCommandCandidates(
  command: string,
  platform: NodeJS.Platform,
  windowsPathExtensions: readonly string[],
  extname: (p: string) => string,
): readonly string[] {
  if (platform !== "win32") return [command];
  const extension = extname(command);
  const normalizedExtension = extension.toUpperCase();
  if (extension.length > 0 && windowsPathExtensions.includes(normalizedExtension)) {
    const withoutExt = command.slice(0, -extension.length);
    return Array.from(
      new Set([command, `${withoutExt}${normalizedExtension}`, `${withoutExt}${normalizedExtension.toLowerCase()}`]),
    );
  }
  const candidates: string[] = [];
  for (const ext of windowsPathExtensions) {
    candidates.push(`${command}${ext}`, `${command}${ext.toLowerCase()}`);
  }
  return Array.from(new Set(candidates));
}

async function isExecutableFile(
  filePath: string,
  platform: NodeJS.Platform,
  windowsPathExtensions: readonly string[],
  pathApi: typeof nodePath.posix,
  fs: LauncherFs,
): Promise<boolean> {
  try {
    const info = await fs.stat(filePath);
    if (!info.isFile()) return false;
    if (platform === "win32") {
      const ext = pathApi.extname(filePath);
      return ext.length > 0 && windowsPathExtensions.includes(ext.toUpperCase());
    }
    return await fs.accessExecutable(filePath);
  } catch {
    return false;
  }
}

export async function resolveCommandPaths(
  command: string,
  options: {
    readonly platform: NodeJS.Platform;
    readonly env: NodeJS.ProcessEnv;
    readonly fs: LauncherFs;
    readonly until?: (match: string) => boolean;
  },
): Promise<readonly string[]> {
  const { platform, env, fs } = options;
  const pathApi = platform === "win32" ? nodePath.win32 : nodePath.posix;
  const windowsPathExtensions = platform === "win32" ? resolveWindowsPathExtensions(env) : [];
  const candidates = resolveCommandCandidates(command, platform, windowsPathExtensions, pathApi.extname);

  if (command.includes("/") || command.includes("\\")) {
    for (const candidate of candidates) {
      if (await isExecutableFile(candidate, platform, windowsPathExtensions, pathApi, fs)) {
        return [candidate];
      }
    }
    return [];
  }

  const pathValue = readEnvPath(env);
  if (pathValue.length === 0) return [];
  const delimiter = platform === "win32" ? ";" : ":";
  const seen = new Set<string>();
  const matches: string[] = [];
  for (const rawEntry of pathValue.split(delimiter)) {
    const entry = platform === "win32" ? rawEntry.trim().replace(/^"+|"+$/g, "") : rawEntry;
    if (entry.length === 0 || seen.has(entry)) continue;
    seen.add(entry);
    for (const candidate of candidates) {
      const candidatePath = pathApi.join(entry, candidate);
      if (await isExecutableFile(candidatePath, platform, windowsPathExtensions, pathApi, fs)) {
        matches.push(candidatePath);
        if (options.until?.(candidatePath) ?? true) return matches;
        break;
      }
    }
  }
  return matches;
}

async function resolveCommandPath(
  command: string,
  options: { readonly platform: NodeJS.Platform; readonly env: NodeJS.ProcessEnv; readonly fs: LauncherFs },
): Promise<string | null> {
  const [first] = await resolveCommandPaths(command, options);
  return first ?? null;
}

// OpenZFS's event daemon is also named zed; it rejects `--version` instead of starting.
async function defaultProbeZed(command: string, env: NodeJS.ProcessEnv): Promise<boolean> {
  return await new Promise<boolean>((resolvePromise) => {
    try {
      nodeExecFile(
        command,
        ["--version"],
        {
          encoding: "utf8",
          timeout: ZED_PROBE_TIMEOUT_MS,
          env: sanitizeExternalLaunchEnv(env),
          windowsHide: true,
        },
        (error, stdout) => {
          resolvePromise(!error && typeof stdout === "string" && stdout.startsWith("Zed"));
        },
      );
    } catch {
      resolvePromise(false);
    }
  });
}

async function defaultSpawnDetached(request: SpawnDetachedRequest): Promise<void> {
  await new Promise<void>((resolvePromise, rejectPromise) => {
    const child = nodeSpawn(request.command, [...request.args], {
      // Give cmd shims a private console for their editor children to inherit.
      detached: process.platform !== "win32" || !request.windowsVerbatimArguments,
      shell: false,
      stdio: "ignore",
      env: request.env,
      windowsHide: true,
      ...(request.windowsVerbatimArguments ? { windowsVerbatimArguments: true } : {}),
    });
    let settled = false;
    child.once("error", (error) => {
      if (settled) return;
      settled = true;
      rejectPromise(error);
    });
    child.once("spawn", () => {
      if (settled) return;
      settled = true;
      child.unref();
      resolvePromise();
    });
  });
}

function hasGraphicalLinuxSession(env: NodeJS.ProcessEnv): boolean {
  return [env.DISPLAY, env.WAYLAND_DISPLAY].some((value) => value !== undefined && value.trim().length > 0);
}

export function resolveFileManagerRevealKind(
  platform: NodeJS.Platform,
  env: NodeJS.ProcessEnv,
): FileManagerRevealKind | null {
  if (platform === "darwin") return "finder";
  if (platform === "win32") return "file-explorer";
  return hasGraphicalLinuxSession(env) ? "files" : null;
}

export async function resolveEditorCommand(
  editor: (typeof EDITORS)[number],
  options: {
    readonly platform: NodeJS.Platform;
    readonly env: NodeJS.ProcessEnv;
    readonly homeDirectory: string;
    readonly fs: LauncherFs;
    readonly probeZed: (command: string, env: NodeJS.ProcessEnv) => Promise<boolean>;
  },
): Promise<{ readonly command: string; readonly baseArgs: readonly string[] } | null> {
  if (editor.commands === null) return null;
  const { platform, env, fs, probeZed } = options;
  const pathApi = platform === "win32" ? nodePath.win32 : nodePath.posix;
  const baseArgs: readonly string[] = "baseArgs" in editor ? editor.baseArgs : [];

  // Prefer Zed's macOS bundle because OpenZFS also installs a zed executable.
  const preferBundle = platform === "darwin" && editor.id === "zed";
  const preferZeditor = platform === "linux" && editor.id === "zed";

  if (platform === "win32" && editor.id === "zed") {
    const isStable = (resolved: string) => !isPrereleaseZedPath(resolved);
    let firstCommand: string | undefined;
    for (const command of editor.commands) {
      const matches = await resolveCommandPaths(command, { platform, env, fs, until: isStable });
      const stable = matches.find(isStable);
      if (stable !== undefined) {
        const isFirst = firstCommand === undefined && stable === matches[0];
        return { command: isFirst ? command : stable, baseArgs };
      }
      if (firstCommand === undefined && matches.length > 0) firstCommand = command;
    }
    if (firstCommand !== undefined) return { command: firstCommand, baseArgs };
  } else if (!preferBundle && !preferZeditor) {
    for (const command of editor.commands) {
      const resolved = await resolveCommandPath(command, { platform, env, fs });
      if (resolved !== null) return { command: resolved, baseArgs };
    }
  }

  const home = options.homeDirectory || desktopHome(env, env.HOME ?? "", platform);
  const names = INSTALL_NAMES[editor.id] ?? [editor.label];
  const command = editor.commands[0];
  const jetbrains = editor.launchStyle === "line-column";
  const candidates: string[] = [];
  let toolbox: { dir: string; suffix: string } | undefined;

  if (platform === "darwin") {
    const roots = [...(home ? [pathApi.join(home, "Applications")] : []), "/Applications"];
    for (const root of roots) {
      const entries = await fs.readdir(root).catch(() => [] as readonly string[]);
      const bundles = new Set(names.map((name) => `${name}.app`));
      for (const entry of entries) {
        if (names.some((name) => entry === `${name}.app` || isVersionedBundle(entry, name))) {
          bundles.add(entry);
        }
      }
      for (const bundle of bundles) {
        const contents = pathApi.join(root, bundle, "Contents");
        candidates.push(
          ...(jetbrains || editor.id === "zed"
            ? [pathApi.join(contents, "MacOS", editor.id === "zed" ? "cli" : command)]
            : [
                pathApi.join(contents, "Resources/app/bin", command),
                pathApi.join(contents, "Resources/app/bin/code"),
              ]),
        );
      }
    }
    if (home && jetbrains) {
      toolbox = {
        dir: pathApi.join(home, "Library/Application Support/JetBrains/Toolbox/scripts"),
        suffix: "",
      };
      candidates.push(pathApi.join(toolbox.dir, command));
    }
  } else if (platform === "win32") {
    const roots = [
      ...(env.LOCALAPPDATA ? [pathApi.join(env.LOCALAPPDATA, "Programs")] : []),
      ...[env.ProgramFiles, env["ProgramFiles(x86)"], env.ProgramW6432].filter(
        (root): root is string => typeof root === "string" && root.length > 0,
      ),
    ];
    if (jetbrains) {
      if (env.LOCALAPPDATA) {
        toolbox = { dir: pathApi.join(env.LOCALAPPDATA, "JetBrains/Toolbox/scripts"), suffix: ".cmd" };
        candidates.push(pathApi.join(toolbox.dir, `${command}.cmd`));
      }
      for (const directory of roots.flatMap((root) => [root, pathApi.join(root, "JetBrains")])) {
        const entries = await fs.readdir(directory).catch(() => [] as readonly string[]);
        for (const entry of entries) {
          if (names.some((name) => entry === name || entry.startsWith(`${name} `))) {
            candidates.push(pathApi.join(directory, entry, "bin", `${command}64.exe`));
            candidates.push(pathApi.join(directory, entry, "bin", `${command}.exe`));
          }
        }
      }
    } else {
      const name =
        editor.id === "vscode"
          ? "Microsoft VS Code"
          : editor.id === "vscode-insiders"
            ? "Microsoft VS Code Insiders"
            : editor.label;
      for (const root of roots) {
        candidates.push(
          pathApi.join(root, name, "resources/app/bin", `${command}.cmd`),
          pathApi.join(root, name, "resources/app/bin/code.cmd"),
          pathApi.join(root, name, "bin", `${command}.cmd`),
          pathApi.join(root, name, "bin/code.cmd"),
        );
        if (editor.id === "zed") {
          candidates.push(pathApi.join(root, name, "bin", "zed.exe"), pathApi.join(root, name, "zed.exe"));
        }
      }
    }
  } else if (platform === "linux") {
    const dirs = [...(home ? [pathApi.join(home, ".local/bin")] : []), "/usr/local/bin", "/usr/bin", "/snap/bin"];
    const dataHome = env.XDG_DATA_HOME || (home ? pathApi.join(home, ".local/share") : undefined);
    if (jetbrains && dataHome) {
      toolbox = { dir: pathApi.join(dataHome, "JetBrains/Toolbox/scripts"), suffix: "" };
      dirs.push(toolbox.dir);
    }
    if (preferZeditor) {
      for (const name of ["zeditor", "zed"]) {
        candidates.push(name, ...dirs.map((dir) => pathApi.join(dir, name)));
      }
    } else {
      for (const dir of dirs) {
        for (const name of editor.commands) candidates.push(pathApi.join(dir, name));
      }
    }
  }

  if (preferBundle) candidates.push(...editor.commands);
  if (toolbox) {
    const { dir, suffix } = toolbox;
    const entries = await fs.readdir(dir).catch(() => [] as readonly string[]);
    candidates.push(
      ...entries
        .filter(
          (entry) =>
            entry.startsWith(command) &&
            entry.endsWith(suffix) &&
            /^\d+$/.test(entry.slice(command.length, entry.length - suffix.length)),
        )
        .sort((a, b) => a.length - b.length || a.localeCompare(b))
        .map((entry) => pathApi.join(dir, entry)),
    );
  }

  const probeZedNow = editor.id === "zed" && platform !== "win32";
  const rejected = new Set<string>();
  for (const candidate of candidates) {
    const matches =
      probeZedNow && candidate === "zed"
        ? await resolveCommandPaths(candidate, { platform, env, fs, until: () => false })
        : [await resolveCommandPath(candidate, { platform, env, fs })];
    for (const resolved of matches) {
      if (resolved === null || rejected.has(resolved)) continue;
      if (probeZedNow && pathApi.basename(candidate) === "zed" && !(await probeZed(resolved, env))) {
        rejected.add(resolved);
        continue;
      }
      return {
        command: resolved,
        baseArgs: editor.id === "kiro" && (platform === "darwin" || platform === "win32") ? [] : baseArgs,
      };
    }
  }
  return null;
}

export async function resolveAvailableEditors(options: {
  readonly platform: NodeJS.Platform;
  readonly env: NodeJS.ProcessEnv;
  readonly homeDirectory: string;
  readonly fs?: LauncherFs;
  readonly probeZed?: (command: string, env: NodeJS.ProcessEnv) => Promise<boolean>;
}): Promise<AvailableEditorsSnapshot> {
  const source = options.fs ?? defaultLauncherFs;
  const fs = options.platform === "darwin" ? editorScanFs(source) : source;
  const probeZed = options.probeZed ?? defaultProbeZed;
  const { platform, env, homeDirectory } = options;
  const revealKind = resolveFileManagerRevealKind(platform, env);

  const checks = await Promise.all(
    EDITORS.map(async (editor): Promise<EditorId | null> => {
      if (editor.commands === null) {
        if (platform === "darwin" || platform === "win32") return editor.id;
        if (hasGraphicalLinuxSession(env)) {
          const xdg = await resolveCommandPath("xdg-open", { platform, env, fs });
          if (xdg !== null) return editor.id;
        }
        return null;
      }
      const resolved = await resolveEditorCommand(editor, { platform, env, homeDirectory, fs, probeZed });
      return resolved !== null ? editor.id : null;
    }),
  );

  return {
    editors: checks.filter((id): id is EditorId => id !== null),
    revealKind,
  };
}

export interface DesktopExternalLauncher {
  getAvailableEditors(options?: { readonly forceRefresh?: boolean }): Promise<AvailableEditorsSnapshot>;
  openInEditor(input: OpenInEditorInput): Promise<void>;
  revealInFinder(targetPath: string): Promise<void>;
}

export function createExternalLauncher(deps: ExternalLauncherDeps = {}): DesktopExternalLauncher {
  const platform = deps.platform ?? process.platform;
  const getEnv = deps.getEnv ?? (() => process.env);
  const homeDirectory = deps.homeDirectory ?? (platform === "win32" ? desktopHome(getEnv(), homedir(), platform) : process.env.HOME ?? "");
  const fs = deps.fs ?? defaultLauncherFs;
  const probeZed = deps.probeZed ?? defaultProbeZed;
  const spawnDetached = deps.spawnDetached ?? defaultSpawnDetached;
  const now = deps.now ?? (() => Date.now());
  const cacheTtlMs = deps.cacheTtlMs ?? EDITOR_DISCOVERY_CACHE_TTL_MS;
  const pathApi = platform === "win32" ? nodePath.win32 : nodePath.posix;

  let cachedSnapshot: { readonly value: AvailableEditorsSnapshot; readonly expiresAt: number } | null = null;
  let inflightSnapshot: Promise<AvailableEditorsSnapshot> | null = null;

  const getAvailableEditors = async (options?: { readonly forceRefresh?: boolean }): Promise<AvailableEditorsSnapshot> => {
    const force = options?.forceRefresh === true;
    const currentNow = now();
    if (!force && cachedSnapshot !== null && currentNow < cachedSnapshot.expiresAt) {
      return cachedSnapshot.value;
    }
    if (!force && inflightSnapshot !== null) {
      return inflightSnapshot;
    }
    const pending = resolveAvailableEditors({
      platform,
      env: getEnv(),
      homeDirectory,
      fs,
      probeZed,
    })
      .then((snapshot) => {
        cachedSnapshot = { value: snapshot, expiresAt: now() + cacheTtlMs };
        return snapshot;
      })
      .finally(() => {
        if (inflightSnapshot === pending) inflightSnapshot = null;
      });
    inflightSnapshot = pending;
    return pending;
  };

  const revealInFinder = async (rawTargetPath: string): Promise<void> => {
    const expanded = validateAbsoluteLocalPath(
      expandHomePath(validateTargetPath(rawTargetPath), homeDirectory),
      platform,
    );
    let exists = false;
    try {
      await fs.stat(expanded);
      exists = true;
    } catch {
      exists = false;
    }
    if (!exists) {
      throw new Error(`No file or folder exists at ${expanded}`);
    }
    const revealTarget = platform === "win32" ? expanded.replaceAll("/", "\\") : expanded;
    if (deps.showItemInFolder !== undefined) {
      await deps.showItemInFolder(revealTarget);
      return;
    }
    const launchEnv = sanitizeExternalLaunchEnv(getEnv());
    if (platform === "darwin") {
      await spawnDetached({ command: "open", args: ["-R", revealTarget], env: launchEnv });
      return;
    }
    if (platform === "win32") {
      if (WINDOWS_CMD_UNSAFE_PATTERN.test(revealTarget)) {
        throw new Error("file-manager cannot open a path containing unsafe characters");
      }
      await spawnDetached({ command: "explorer.exe", args: [`/select,${revealTarget}`], env: launchEnv });
      return;
    }
    await spawnDetached({ command: "xdg-open", args: [pathApi.dirname(expanded)], env: launchEnv });
  };

  const openInEditor = async (input: OpenInEditorInput): Promise<void> => {
    if (!isEditorId(input.editor)) {
      throw new Error(`Unknown editor: ${String(input.editor)}`);
    }
    const editorDef = EDITOR_BY_ID.get(input.editor);
    if (!editorDef) {
      throw new Error(`Unknown editor: ${String(input.editor)}`);
    }

    const env = getEnv();

    if (editorDef.commands === null) {
      // Never append :line:col for file-manager targets.
      const expandedPath = validateAbsoluteLocalPath(
        expandHomePath(validateTargetPath(input.path), homeDirectory),
        platform,
      );
      if (input.reveal === true) {
        await revealInFinder(expandedPath);
        return;
      }
      let target = expandedPath;
      // v1 externalLauncher.ts:560-573: macOS .app targets must resolve to an existing absolute bundle directory
      // (case-insensitive on APFS/HFS+, trailing slashes stripped).
      if (platform === "darwin" && target.replace(/\/+$/, "").toLowerCase().endsWith(".app")) {
        const strippedTarget = target.replace(/\/+$/, "");
        let canonical: string;
        try {
          canonical = (await fs.realpath(strippedTarget)).replace(/\/+$/, "");
        } catch {
          throw new Error("The path does not name an existing macOS app bundle directory.");
        }
        if (
          !canonical.startsWith("/") ||
          canonical.startsWith("//") ||
          !canonical.toLowerCase().endsWith(".app")
        ) {
          throw new Error("The path does not name an existing macOS app bundle directory.");
        }
        let info: { isDirectory(): boolean };
        try {
          info = await fs.stat(canonical);
        } catch {
          throw new Error("The path does not name an existing macOS app bundle directory.");
        }
        if (!info.isDirectory()) {
          throw new Error("The path does not name an existing macOS app bundle directory.");
        }
        target = canonical;
      }
      const openTarget = platform === "win32" ? target.replaceAll("/", "\\") : target;
      if (deps.openPath !== undefined) {
        const failure = await deps.openPath(openTarget);
        if (failure.length > 0) throw new Error(failure);
        return;
      }
      const launchEnv = sanitizeExternalLaunchEnv(env);
      const command = platform === "darwin" ? "open" : platform === "win32" ? "explorer.exe" : "xdg-open";
      await spawnDetached({ command, args: [openTarget], env: launchEnv });
      return;
    }

    const expandedRaw = expandHomePath(validateTargetPath(input.path), homeDirectory);
    const parsedRaw = parseTargetPathAndPosition(expandedRaw);
    const basePath = validateAbsoluteLocalPath(parsedRaw !== null ? parsedRaw.path : expandedRaw, platform);
    const expandedTarget =
      parsedRaw !== null
        ? parsedRaw.column !== undefined
          ? `${basePath}:${parsedRaw.line}:${parsedRaw.column}`
          : `${basePath}:${parsedRaw.line}`
        : formatTargetWithPosition(basePath, input.line, input.col);

    let safeProjectRoot: string | undefined;
    if (input.projectRoot !== undefined) {
      try {
        safeProjectRoot = validateAbsoluteLocalPath(
          expandHomePath(validateTargetPath(input.projectRoot), homeDirectory),
          platform,
        );
      } catch {
        safeProjectRoot = undefined;
      }
    }

    const resolved = await resolveEditorCommand(editorDef, { platform, env, homeDirectory, fs, probeZed });
    if (resolved === null) {
      throw new Error(`Editor command not found: ${editorDef.commands[0]}`);
    }

    const parsed = parseTargetPathAndPosition(expandedTarget);
    const statPath = parsed !== null ? parsed.path : expandedTarget;
    let isDirectory = false;
    if (editorDef.launchStyle === "goto" && parsed === null) {
      try {
        isDirectory = (await fs.stat(statPath)).isDirectory();
      } catch {
        isDirectory = false;
      }
    }

    const args = [...resolved.baseArgs, ...resolveCommandEditorArgs(editorDef, expandedTarget, isDirectory, safeProjectRoot)];
    const launchEnv = sanitizeExternalLaunchEnv(env);

    if (platform === "win32" && /\.(?:cmd|bat)$/i.test(resolved.command)) {
      const shim = resolveWindowsCmdShimLaunch(resolved.command, args, env);
      await spawnDetached({
        command: shim.command,
        args: shim.args,
        env: launchEnv,
        windowsVerbatimArguments: shim.windowsVerbatimArguments,
      });
      return;
    }

    await spawnDetached({
      command: resolved.command,
      args,
      env: launchEnv,
    });
  };

  return {
    getAvailableEditors,
    openInEditor,
    revealInFinder,
  };
}
