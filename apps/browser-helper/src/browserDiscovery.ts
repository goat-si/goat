import { existsSync as nodeExistsSync } from "node:fs";
import * as NodePath from "node:path";
import { chromium } from "playwright-core";

export const BROWSER_INSTALL_HINT =
  "Install Chromium with `npx playwright install chromium` or install Google Chrome/Chromium, or set GOAT2_BROWSER_HELPER_EXECUTABLE.";

export type BrowserExecutableSource = "env" | "playwright" | "system";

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
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly platform?: NodeJS.Platform;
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
    candidates.push(NodePath.win32.join(root, "Microsoft", "Edge", "Application", "msedge.exe"));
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

function notInstalled(message: string): BrowserDiscoveryResult {
  return {
    available: false,
    errorCode: "browser_not_installed",
    message,
    installHint: BROWSER_INSTALL_HINT,
  };
}

/**
 * Discovers a usable Chromium-family browser executable without launching it.
 * Never throws; returns a structured unavailable result when no executable is found.
 */
export function discoverBrowserExecutable(options?: BrowserDiscoveryOptions): BrowserDiscoveryResult {
  const env = options?.env ?? process.env;
  const platform = options?.platform ?? process.platform;
  const exists = options?.existsSync ?? nodeExistsSync;
  const resolvePlaywright = options?.playwrightExecutablePath ?? defaultPlaywrightExecutablePath;

  const explicitArg = options?.executablePath?.trim();
  if (explicitArg !== undefined && explicitArg.length > 0) {
    if (safeExists(exists, explicitArg)) {
      return { available: true, executablePath: explicitArg, source: "env" };
    }
    return notInstalled(`Configured Chromium/Chrome executable was not found at '${explicitArg}'.`);
  }

  const envExecutable = env["GOAT2_BROWSER_HELPER_EXECUTABLE"]?.trim();
  if (envExecutable !== undefined && envExecutable.length > 0) {
    if (safeExists(exists, envExecutable)) {
      return { available: true, executablePath: envExecutable, source: "env" };
    }
    return notInstalled(`GOAT2_BROWSER_HELPER_EXECUTABLE path was not found at '${envExecutable}'.`);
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

  return notInstalled("No Chromium or Google Chrome executable was found on this host.");
}
