import { execFileSync, type ChildProcess } from "node:child_process";
import { readFileSync, statSync } from "node:fs";
import * as nodePath from "node:path";

const DEFAULT_PATHEXT = [".COM", ".EXE", ".BAT", ".CMD"] as const;
const WINDOWS_CMD_UNSAFE_PATTERN = /[\u0000-\u001f\u007f"&|<>^%!]/;
const MAX_SHIM_BYTES = 16 * 1024;

export interface ResolvedLaunch {
  readonly command: string;
  readonly args: readonly string[];
  readonly windowsVerbatimArguments?: boolean;
}

export interface WindowsResolveFs {
  isFile(filePath: string): boolean;
  readText(filePath: string): string | null;
}

const defaultResolveFs: WindowsResolveFs = {
  isFile(filePath: string): boolean {
    try {
      return statSync(filePath).isFile();
    } catch {
      return false;
    }
  },
  readText(filePath: string): string | null {
    try {
      const info = statSync(filePath);
      if (!info.isFile() || info.size > MAX_SHIM_BYTES) return null;
      return readFileSync(filePath, "utf8");
    } catch {
      return null;
    }
  },
};

function readEnvInsensitive(env: NodeJS.ProcessEnv, ...names: readonly string[]): string | undefined {
  for (const name of names) {
    const direct = env[name];
    if (direct) return direct;
  }
  const upper = new Set(names.map((n) => n.toUpperCase()));
  for (const [key, value] of Object.entries(env)) {
    if (value && upper.has(key.toUpperCase())) return value;
  }
  return undefined;
}

/** Merges `overrides` onto `base`, deduplicating case-insensitive env keys on Windows (e.g. Path vs PATH). */
export function mergePlatformEnv(
  base: NodeJS.ProcessEnv,
  overrides?: NodeJS.ProcessEnv,
  platform: NodeJS.Platform = process.platform,
): NodeJS.ProcessEnv {
  const merged: NodeJS.ProcessEnv = {};
  const setKey = (key: string, value: string | undefined) => {
    if (platform === "win32") {
      const upper = key.toUpperCase();
      for (const existing of Object.keys(merged)) {
        if (existing !== key && existing.toUpperCase() === upper) {
          delete merged[existing];
        }
      }
    }
    merged[key] = value;
  };
  for (const [key, value] of Object.entries(base)) {
    setKey(key, value);
  }
  if (overrides) {
    for (const [key, value] of Object.entries(overrides)) {
      setKey(key, value);
    }
  }
  return merged;
}

function parseWindowsPathExt(env: NodeJS.ProcessEnv): readonly string[] {
  const raw = readEnvInsensitive(env, "PATHEXT");
  if (!raw) return DEFAULT_PATHEXT;
  const parsed = raw
    .split(";")
    .map((entry) => entry.trim())
    .filter(Boolean)
    .map((entry) => (entry.startsWith(".") ? entry.toUpperCase() : `.${entry.toUpperCase()}`));
  return parsed.length > 0 ? Array.from(new Set(parsed)) : DEFAULT_PATHEXT;
}

function resolveOnAbsoluteWindowsPath(
  command: string,
  env: NodeJS.ProcessEnv,
  fs: WindowsResolveFs,
  exts: readonly string[],
): string | null {
  const pathApi = nodePath.win32;
  const expand = (base: string): string[] => {
    const ext = pathApi.extname(base).toUpperCase();
    if (ext && (exts.includes(ext) || (DEFAULT_PATHEXT as readonly string[]).includes(ext))) {
      return [base];
    }
    return exts.flatMap((suffix) => [base + suffix.toLowerCase(), base + suffix]);
  };
  if (pathApi.isAbsolute(command) || command.includes("/") || command.includes("\\")) {
    for (const candidate of expand(command)) {
      if (fs.isFile(candidate)) return candidate;
    }
    return null;
  }
  const pathValue = readEnvInsensitive(env, "PATH") ?? "";
  for (const rawDir of pathValue.split(";")) {
    const dir = rawDir.trim().replace(/^"+|"+$/g, "");
    if (!dir || !pathApi.isAbsolute(dir)) continue;
    for (const candidate of expand(pathApi.join(dir, command))) {
      if (fs.isFile(candidate)) return candidate;
    }
  }
  return null;
}

/**
 * Extracts the target script or native `.exe` referenced by an npm/pnpm `.cmd` shim
 * (e.g. `"%dp0%\node_modules\opencode-ai\bin\opencode"` or `"%~dp0\..."`).
 */
function parseNpmCmdShimTarget(
  shimPath: string,
  contents: string,
  fs: WindowsResolveFs,
): { readonly kind: "exe" | "node"; readonly target: string } | null {
  const pathApi = nodePath.win32;
  const shimDir = pathApi.dirname(shimPath);
  const invokesNode = /\bnode(?:\.exe)?\b|%[_a-z0-9]*prog%/i.test(contents);
  // Match `"%dp0%\<rel>"`, `"%dp0%<rel>"`, `"%~dp0\<rel>"`, or `"%~dp0<rel>"` emitted by npm/pnpm shims.
  const pattern = /"%(?:~dp0|dp0%)[\\/]?([^"\r\n]+)"/gi;
  for (const match of contents.matchAll(pattern)) {
    const rel = match[1]?.trim();
    if (!rel || rel.toLowerCase() === "node.exe") continue;
    const candidate = pathApi.normalize(pathApi.join(shimDir, rel));
    if (!fs.isFile(candidate)) continue;
    const lower = candidate.toLowerCase();
    if (lower.endsWith(".exe")) {
      return { kind: "exe", target: candidate };
    }
    if (
      lower.endsWith(".js") ||
      lower.endsWith(".cjs") ||
      lower.endsWith(".mjs") ||
      (invokesNode && !pathApi.extname(candidate))
    ) {
      return { kind: "node", target: candidate };
    }
  }
  return null;
}

function resolveNodeForShim(
  shimPath: string,
  env: NodeJS.ProcessEnv,
  fs: WindowsResolveFs,
): string | null {
  const sibling = nodePath.win32.join(nodePath.win32.dirname(shimPath), "node.exe");
  if (fs.isFile(sibling)) return sibling;
  return resolveOnAbsoluteWindowsPath("node.exe", env, fs, [".EXE"]);
}

function wrapWindowsCmdShim(
  shimPath: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv,
): ResolvedLaunch {
  const tokens = [shimPath, ...args];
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

/**
 * Resolves an OpenCode CLI launch for direct `spawn`/`execFile` (`shell: false`).
 * On Windows (`npm-global-install-is-only-shims`), searches absolute PATH entries using PATHEXT
 * and unwraps npm `.cmd` shims directly to their native `.exe` or `node.exe <entry>` so `spawn`
 * never fails with `ENOENT` on bare names or `EINVAL` on `.cmd` shims under Node 22+.
 */
export function resolveOpenCodeLaunch(
  command: string,
  args: readonly string[],
  env: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
  fs: WindowsResolveFs = defaultResolveFs,
): ResolvedLaunch {
  if (platform !== "win32") {
    return { command, args };
  }
  const exts = parseWindowsPathExt(env);
  const resolved = resolveOnAbsoluteWindowsPath(command, env, fs, exts);
  if (resolved === null) {
    const pathApi = nodePath.win32;
    const isBare = !pathApi.isAbsolute(command) && !command.includes("/") && !command.includes("\\");
    if (isBare) {
      throw Object.assign(new Error(`spawn ${command} ENOENT`), { code: "ENOENT" });
    }
    return { command, args };
  }
  const lower = resolved.toLowerCase();
  if (!lower.endsWith(".cmd") && !lower.endsWith(".bat")) {
    return { command: resolved, args };
  }
  const shimContents = fs.readText(resolved);
  if (shimContents !== null) {
    const parsed = parseNpmCmdShimTarget(resolved, shimContents, fs);
    if (parsed?.kind === "exe") {
      return { command: parsed.target, args };
    }
    if (parsed?.kind === "node") {
      const nodeExe = resolveNodeForShim(resolved, env, fs);
      if (nodeExe !== null) {
        return { command: nodeExe, args: [parsed.target, ...args] };
      }
    }
  }
  return wrapWindowsCmdShim(resolved, args, env);
}

export const ADDR_IN_USE_PATTERN =
  /EADDRINUSE|address already in use|only one usage of each socket address|port\s+\d+\s+is\s+already\s+in\s+use/i;

/**
 * Terminates an owned child process tree cleanly. On Windows, `child.kill("SIGTERM")` terminates
 * only the direct process without its spawned descendants (`windows-sigterm-skips-handler`); use
 * `taskkill /PID <pid> /T /F` with a `SIGKILL` fallback.
 */
export function terminateChildProcessTree(
  child: Pick<ChildProcess, "pid" | "kill">,
  force = false,
  platform: NodeJS.Platform = process.platform,
  env: NodeJS.ProcessEnv = process.env,
): { readonly escalatedImmediately: boolean } {
  if (platform === "win32") {
    if (typeof child.pid === "number" && child.pid > 0) {
      const windowsRoot = readEnvInsensitive(env, "SYSTEMROOT", "WINDIR");
      const taskkill = windowsRoot ? `${windowsRoot}\\System32\\taskkill.exe` : "taskkill";
      try {
        execFileSync(taskkill, ["/PID", String(child.pid), "/T", "/F"], {
          stdio: "ignore",
          timeout: 5_000,
          windowsHide: true,
        });
        return { escalatedImmediately: true };
      } catch {
        // Fall through to child.kill("SIGKILL") if taskkill is unavailable or the process already exited.
      }
    }
    try {
      child.kill("SIGKILL");
    } catch {
      // Already exited.
    }
    return { escalatedImmediately: true };
  }
  child.kill(force ? "SIGKILL" : "SIGTERM");
  return { escalatedImmediately: force };
}
