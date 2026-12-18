import path from "node:path";
import { rawFs } from "../updates/rawFs.ts";

/** Executable, script, installer, macro-enabled Office, and shortcut extensions that must be revealed rather than launched. */
const REVEAL_ONLY_EXECUTABLE_EXTENSIONS = new Set([
  ".exe", ".msi", ".msp", ".msu", ".msix", ".appx", ".bat", ".cmd", ".com", ".scr", ".pif", ".cpl",
  ".ps1", ".psm1", ".psd1", ".vbs", ".vbe", ".js", ".jse", ".mjs", ".cjs", ".wsf",
  ".wsh", ".hta", ".jar", ".jnlp", ".reg", ".inf", ".apk", ".ipa", ".chm", ".msc",
  ".iso", ".vhd", ".vhdx", ".py", ".pyw",
  ".sh", ".bash", ".zsh", ".fish", ".ksh", ".csh", ".command", ".tool", ".action",
  ".workflow", ".app", ".scpt", ".scptd", ".applescript", ".osa", ".terminal",
  ".pkg", ".mpkg", ".dmg", ".appimage", ".run", ".bin", ".elf", ".out",
]);

const REVEAL_ONLY_MACRO_EXTENSIONS = new Set([
  ".docm", ".dotm", ".xlsm", ".xltm", ".xlam", ".xlsb", ".pptm", ".potm", ".ppam",
  ".ppsm", ".sldm", ".accdb", ".accde", ".mdb", ".mde",
]);

const REVEAL_ONLY_SHORTCUT_EXTENSIONS = new Set([
  ".lnk", ".url", ".desktop", ".webloc", ".inetloc", ".fileloc", ".scf", ".settingcontent-ms",
  ".appref-ms", ".website", ".library-ms", ".searchconnector-ms",
]);

export type LocalFileOpenReason =
  | "executable_extension"
  | "macro_extension"
  | "shortcut_extension"
  | "posix_executable_bit"
  | "safe_target";

export interface LocalFileOpenStat {
  readonly isFile: boolean;
  readonly isDirectory: boolean;
  readonly mode?: number;
}

export interface LocalFileOpenDecision {
  readonly action: "open" | "reveal";
  readonly resolvedPath: string;
  readonly reason: LocalFileOpenReason;
}

function extensionOf(filePath: string): string {
  const cleaned = filePath.replace(/[\\/]+$/, "");
  return path.extname(cleaned).toLowerCase();
}

export function classifyLocalFileOpen(
  resolvedPath: string,
  stat: LocalFileOpenStat,
  platform: NodeJS.Platform,
): LocalFileOpenDecision {
  const ext = extensionOf(resolvedPath);
  if (REVEAL_ONLY_SHORTCUT_EXTENSIONS.has(ext)) {
    return { action: "reveal", resolvedPath, reason: "shortcut_extension" };
  }
  if (REVEAL_ONLY_MACRO_EXTENSIONS.has(ext)) {
    return { action: "reveal", resolvedPath, reason: "macro_extension" };
  }
  if (REVEAL_ONLY_EXECUTABLE_EXTENSIONS.has(ext)) {
    return { action: "reveal", resolvedPath, reason: "executable_extension" };
  }
  if (
    platform !== "win32" &&
    stat.isFile &&
    !stat.isDirectory &&
    typeof stat.mode === "number" &&
    (stat.mode & 0o111) !== 0
  ) {
    return { action: "reveal", resolvedPath, reason: "posix_executable_bit" };
  }
  return { action: "open", resolvedPath, reason: "safe_target" };
}

export interface LocalFileOpenGuardFs {
  realpath(targetPath: string): Promise<string>;
  stat(targetPath: string): Promise<{
    isFile(): boolean;
    isDirectory(): boolean;
    readonly mode?: number;
  }>;
}

export async function resolveVerifiedMacAppBundle(
  targetPath: string,
  fsApi: LocalFileOpenGuardFs = rawFs,
): Promise<string> {
  const strippedTarget = targetPath.replace(/\/+$/, "");
  let canonical: string;
  try {
    canonical = (await fsApi.realpath(strippedTarget)).replace(/\/+$/, "");
  } catch {
    throw new Error("The path does not name an existing macOS app bundle directory.");
  }
  if (!canonical.startsWith("/") || canonical.startsWith("//") || !canonical.toLowerCase().endsWith(".app")) {
    throw new Error("The path does not name an existing macOS app bundle directory.");
  }
  let info: { isDirectory(): boolean };
  try {
    info = await fsApi.stat(canonical);
  } catch {
    throw new Error("The path does not name an existing macOS app bundle directory.");
  }
  if (!info.isDirectory()) {
    throw new Error("The path does not name an existing macOS app bundle directory.");
  }
  return canonical;
}

export async function decideLocalFileOpenAction(
  targetPath: string,
  options: {
    readonly platform: NodeJS.Platform;
    readonly userGesture?: boolean;
    readonly fs?: LocalFileOpenGuardFs;
  },
): Promise<LocalFileOpenDecision> {
  if (options.userGesture === false) {
    throw new Error("Local file open requires a user gesture.");
  }
  const fsApi = options.fs ?? rawFs;
  let resolvedPath: string;
  try {
    resolvedPath = await fsApi.realpath(targetPath);
  } catch {
    throw new Error(`No file or folder exists at ${targetPath}`);
  }

  // Fail closed when target metadata cannot be read so symlink/permission checks cannot be bypassed.
  let statInfo: LocalFileOpenStat;
  try {
    const info = await fsApi.stat(resolvedPath);
    statInfo = {
      isFile: info.isFile(),
      isDirectory: info.isDirectory(),
      ...(typeof info.mode === "number" ? { mode: info.mode } : {}),
    };
  } catch {
    throw new Error(`No file or folder exists at ${resolvedPath}`);
  }

  // Check both original link name and symlink-resolved target so neither side can smuggle an executable/shortcut/macro.
  const originalCheck = classifyLocalFileOpen(targetPath, { isFile: statInfo.isFile, isDirectory: statInfo.isDirectory }, options.platform);
  if (originalCheck.action === "reveal") {
    return { ...originalCheck, resolvedPath };
  }
  return classifyLocalFileOpen(resolvedPath, statInfo, options.platform);
}
