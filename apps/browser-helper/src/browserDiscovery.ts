import {
  existsSync as nodeExistsSync,
  lstatSync as nodeLstatSync,
  readdirSync as nodeReaddirSync,
  realpathSync as nodeRealpathSync,
} from "node:fs";
import * as NodePath from "node:path";
import { chromium } from "playwright-core";

export const BROWSER_INSTALL_HINT =
  "Install Google Chrome or Chromium, let GOAT download its verified chrome-headless-shell cache, or set GOAT2_BROWSER_HELPER_EXECUTABLE.";

export const BROWSER_INSTALL_HINT_WITH_NPX =
  "Install Google Chrome or Chromium, run `npx playwright install chromium`, let GOAT download its verified chrome-headless-shell cache, or set GOAT2_BROWSER_HELPER_EXECUTABLE.";

export type BrowserExecutableSource = "env" | "playwright" | "system" | "goat-cache";

export type BrowserDiscoveryResult =
  | {
      readonly available: true;
      readonly executablePath: string;
      readonly source: BrowserExecutableSource;
    }
  | {
      readonly available: false;
      readonly errorCode: "browser_not_installed";
      readonly message: string;
      readonly installHint: string;
    };

export interface BrowserDiscoveryOptions {
  readonly executablePath?: string;
  readonly chromeHeadlessShellDir?: string;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly existsSync?: (filePath: string) => boolean;
  readonly playwrightExecutablePath?: () => string | undefined;
}

const LINUX_CANDIDATES: ReadonlyArray<string> = [
  "/usr/bin/google-chrome-stable",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
  "/usr/bin/chromium-browser",
  "/snap/bin/chromium",
  "/usr/bin/microsoft-edge",
  "/usr/bin/microsoft-edge-stable",
  "/usr/bin/brave-browser",
  "/usr/local/bin/google-chrome",
];

const MACOS_CANDIDATES: ReadonlyArray<string> = [
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/Applications/Chromium.app/Contents/MacOS/Chromium",
  "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
  "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
];

function windowsCandidates(env: Readonly<Record<string, string | undefined>>): ReadonlyArray<string> {
  const roots: string[] = [];
  const addRoot = (value: string | undefined, fallback?: string): void => {
    const trimmed = value?.trim();
    const chosen = trimmed && trimmed.length > 0 ? trimmed : fallback;
    if (chosen && !roots.includes(chosen)) {
      roots.push(chosen);
    }
  };
  addRoot(env["ProgramFiles"], "C:\\Program Files");
  addRoot(env["ProgramFiles(x86)"], "C:\\Program Files (x86)");
  addRoot(env["LocalAppData"]);

  const candidates: string[] = [];
  for (const root of roots) {
    candidates.push(NodePath.win32.join(root, "Google", "Chrome", "Application", "chrome.exe"));
  }
  for (const root of roots) {
    candidates.push(NodePath.win32.join(root, "Chromium", "Application", "chrome.exe"));
  }
  for (const root of roots) {
    candidates.push(NodePath.win32.join(root, "Microsoft", "Edge", "Application", "msedge.exe"));
  }
  for (const root of roots) {
    candidates.push(NodePath.win32.join(root, "BraveSoftware", "Brave-Browser", "Application", "brave.exe"));
  }
  return candidates;
}

function platformCandidates(
  platform: NodeJS.Platform,
  env: Readonly<Record<string, string | undefined>>,
): ReadonlyArray<string> {
  if (platform === "linux") return LINUX_CANDIDATES;
  if (platform === "darwin") return MACOS_CANDIDATES;
  if (platform === "win32") return windowsCandidates(env);
  return [];
}

function safeExists(check: (filePath: string) => boolean, candidate: string): boolean {
  try {
    return check(candidate);
  } catch {
    return false;
  }
}

function defaultPlaywrightExecutablePath(): string | undefined {
  try {
    return chromium.executablePath();
  } catch {
    return undefined;
  }
}

function chromeHeadlessShellPlatformKey(
  platform: NodeJS.Platform,
  arch: string,
): { readonly platformKey: string; readonly binaryName: string } | undefined {
  if (platform === "linux" && arch === "x64") {
    return { platformKey: "linux64", binaryName: "chrome-headless-shell" };
  }
  if (platform === "linux" && arch === "arm64") {
    return { platformKey: "linux-arm64", binaryName: "chrome-headless-shell" };
  }
  if (platform === "darwin" && arch === "arm64") {
    return { platformKey: "mac-arm64", binaryName: "chrome-headless-shell" };
  }
  if (platform === "darwin" && arch === "x64") {
    return { platformKey: "mac-x64", binaryName: "chrome-headless-shell" };
  }
  if (platform === "win32" && arch === "ia32") {
    return { platformKey: "win32", binaryName: "chrome-headless-shell.exe" };
  }
  if (platform === "win32" && (arch === "x64" || arch === "arm64")) {
    return { platformKey: "win64", binaryName: "chrome-headless-shell.exe" };
  }
  return undefined;
}

function compareVersionDescending(a: string, b: string): number {
  const pa = a.split(".");
  const pb = b.split(".");
  const len = Math.max(pa.length, pb.length);
  for (let i = 0; i < len; i++) {
    const sa = pa[i] ?? "0";
    const sb = pb[i] ?? "0";
    const na = /^\d+$/.test(sa) ? Number.parseInt(sa, 10) : Number.NaN;
    const nb = /^\d+$/.test(sb) ? Number.parseInt(sb, 10) : Number.NaN;
    if (!Number.isNaN(na) && !Number.isNaN(nb) && na !== nb) {
      return nb - na;
    }
    if (sa !== sb) {
      return sb.localeCompare(sa);
    }
  }
  return 0;
}

function isWithinRoot(realRoot: string, realTarget: string, platform: NodeJS.Platform): boolean {
  const pathOps = platform === "win32" ? NodePath.win32 : NodePath.posix;
  const rel = pathOps.relative(realRoot, realTarget);
  return rel.length > 0 && !rel.startsWith("..") && !pathOps.isAbsolute(rel);
}

function resolveChromeHeadlessShellRoots(
  options: BrowserDiscoveryOptions | undefined,
  env: Readonly<Record<string, string | undefined>>,
): ReadonlyArray<string> {
  const roots: string[] = [];
  const add = (value: string | undefined): void => {
    const trimmed = value?.trim();
    if (trimmed && trimmed.length > 0 && !roots.includes(trimmed)) {
      roots.push(trimmed);
    }
  };
  add(options?.chromeHeadlessShellDir);
  add(env["GOAT2_CHROME_HEADLESS_SHELL_DIR"]);
  const dataDir = env["GOAT2_DATA_DIR"]?.trim();
  if (dataDir && dataDir.length > 0) {
    add(NodePath.join(dataDir, "tools", "chrome-headless-shell"));
  }
  return roots;
}

function discoverVerifiedChromeHeadlessShell(
  roots: ReadonlyArray<string>,
  platform: NodeJS.Platform,
  arch: string,
): string | undefined {
  const spec = chromeHeadlessShellPlatformKey(platform, arch);
  if (!spec) return undefined;

  for (const cacheRoot of roots) {
    try {
      const rootStat = nodeLstatSync(cacheRoot);
      if (rootStat.isSymbolicLink() || !rootStat.isDirectory()) continue;
      const realRoot = nodeRealpathSync(cacheRoot);

      const platformDir = NodePath.join(cacheRoot, spec.platformKey);
      const platformStat = nodeLstatSync(platformDir);
      if (platformStat.isSymbolicLink() || !platformStat.isDirectory()) continue;

      const versionNames = nodeReaddirSync(platformDir)
        .filter((name) => name.length > 0 && !name.startsWith(".") && name !== ".." && !name.includes("/") && !name.includes("\\"))
        .sort(compareVersionDescending);

      for (const version of versionNames) {
        try {
          const versionDir = NodePath.join(platformDir, version);
          const verStat = nodeLstatSync(versionDir);
          if (verStat.isSymbolicLink() || !verStat.isDirectory()) continue;

          const candidate = NodePath.join(versionDir, spec.binaryName);
          const binStat = nodeLstatSync(candidate);
          if (binStat.isSymbolicLink() || !binStat.isFile()) continue;
          if (platform !== "win32" && (binStat.mode & 0o111) === 0) continue;

          const realCandidate = nodeRealpathSync(candidate);
          if (!isWithinRoot(realRoot, realCandidate, platform)) continue;

          return candidate;
        } catch {
          // Skip unreadable or racing version directory entries.
        }
      }
    } catch {
      // Cache root absent or unreadable; try next candidate root.
    }
  }
  return undefined;
}

function hasNpxInPath(
  env: Readonly<Record<string, string | undefined>>,
  platform: NodeJS.Platform,
  exists: (filePath: string) => boolean,
): boolean {
  const rawPath = env["PATH"] ?? env["Path"];
  if (!rawPath) return false;
  const sep = platform === "win32" ? ";" : ":";
  const names = platform === "win32" ? ["npx.cmd", "npx.exe"] : ["npx"];
  for (const dir of rawPath.split(sep)) {
    const trimmed = dir.trim();
    if (!trimmed) continue;
    for (const name of names) {
      const candidate = (platform === "win32" ? NodePath.win32 : NodePath.posix).join(trimmed, name);
      if (safeExists(exists, candidate)) {
        return true;
      }
    }
  }
  return false;
}

function notInstalled(
  message: string,
  env: Readonly<Record<string, string | undefined>>,
  platform: NodeJS.Platform,
  exists: (filePath: string) => boolean,
): BrowserDiscoveryResult {
  const installHint = hasNpxInPath(env, platform, exists)
    ? BROWSER_INSTALL_HINT_WITH_NPX
    : BROWSER_INSTALL_HINT;
  return {
    available: false,
    errorCode: "browser_not_installed",
    message,
    installHint,
  };
}

/**
 * Discovers a usable Chromium-family browser executable without launching it.
 * Never throws; returns a structured unavailable result when no executable is found.
 */
export function discoverBrowserExecutable(options?: BrowserDiscoveryOptions): BrowserDiscoveryResult {
  const env = options?.env ?? process.env;
  const platform = options?.platform ?? process.platform;
  const arch = options?.arch ?? process.arch;
  const exists = options?.existsSync ?? nodeExistsSync;
  const resolvePlaywright = options?.playwrightExecutablePath ?? defaultPlaywrightExecutablePath;

  const explicitArg = options?.executablePath?.trim();
  if (explicitArg !== undefined && explicitArg.length > 0) {
    if (safeExists(exists, explicitArg)) {
      return { available: true, executablePath: explicitArg, source: "env" };
    }
    return notInstalled(
      `Configured Chromium/Chrome executable was not found at '${explicitArg}'.`,
      env,
      platform,
      exists,
    );
  }

  const envExecutable = env["GOAT2_BROWSER_HELPER_EXECUTABLE"]?.trim();
  if (envExecutable !== undefined && envExecutable.length > 0) {
    if (safeExists(exists, envExecutable)) {
      return { available: true, executablePath: envExecutable, source: "env" };
    }
    return notInstalled(
      `GOAT2_BROWSER_HELPER_EXECUTABLE path was not found at '${envExecutable}'.`,
      env,
      platform,
      exists,
    );
  }

  try {
    const pwPath = resolvePlaywright()?.trim();
    if (pwPath && safeExists(exists, pwPath)) {
      return { available: true, executablePath: pwPath, source: "playwright" };
    }
  } catch {
    // Fall through to system browser discovery.
  }

  for (const candidate of platformCandidates(platform, env)) {
    if (safeExists(exists, candidate)) {
      return { available: true, executablePath: candidate, source: "system" };
    }
  }

  const pathOps = platform === "win32" ? NodePath.win32 : NodePath.posix;
  const pathNames = platform === "win32"
    ? ["chrome.exe", "chromium.exe"]
    : ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "chrome"];
  const rawPath = env["PATH"] ?? env["Path"] ?? "";
  for (const dir of rawPath.split(platform === "win32" ? ";" : ":")) {
    const trimmed = dir.trim();
    if (!trimmed || !pathOps.isAbsolute(trimmed)) continue;
    for (const name of pathNames) {
      const candidate = pathOps.join(trimmed, name);
      if (safeExists(exists, candidate)) {
        return { available: true, executablePath: candidate, source: "system" };
      }
    }
  }

  const cachedShell = discoverVerifiedChromeHeadlessShell(
    resolveChromeHeadlessShellRoots(options, env),
    platform,
    arch,
  );
  if (cachedShell !== undefined) {
    return { available: true, executablePath: cachedShell, source: "goat-cache" };
  }

  return notInstalled(
    "No Chromium or Google Chrome executable was found on this host.",
    env,
    platform,
    exists,
  );
}
