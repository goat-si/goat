// Unified pure-ESNext path and Markdown media source classification shared by Web, Desktop, and Mobile.
// Imports only @goat2/contracts-rs and relative ./shared/* modules (ratchet goat2-client-impure-imports).
import { WORKSPACE_FILE_PATH_MAX_UTF16 } from "@goat2/contracts-rs";
import { parseFileUrlHref } from "./shared/fileLinks.ts";
import {
  normalizeMarkdownLinkDestination,
  safeDecodeURIComponent,
  splitMarkdownLinkSearchAndHash,
} from "./shared/markdownLinks.ts";
import {
  isNetworkPath,
  isWindowsAbsolutePath,
  stripSlashPrefixedWindowsDrive,
  workspaceRelativeFilePath,
} from "./shared/path.ts";

export const MAX_MEDIA_PATH_LENGTH = WORKSPACE_FILE_PATH_MAX_UTF16;

const DIRECT_IMAGE_SOURCE_PATTERN = /^(?:https?:|data:|blob:|\/\/)/i;
const HAS_SCHEME_RE = /^[a-zA-Z][a-zA-Z0-9+.-]*:/;
const WINDOWS_DRIVE_RE = /^[a-zA-Z]:[\\/]/;
const ENCODED_UNSAFE_PATH_RE = /%(?:00|2f|5c)/i;
const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;

export type MarkdownImageSource =
  | { readonly _tag: "Direct"; readonly uri: string }
  | { readonly _tag: "WorkspaceFile"; readonly path: string; readonly relative?: true }
  | { readonly _tag: "Blocked" };

export function isHomeRelativePath(value: string): boolean {
  return value === "~" || value.startsWith("~/") || value.startsWith("~\\");
}

export function isAbsoluteMediaPath(value: string): boolean {
  return value.startsWith("/") || WINDOWS_DRIVE_RE.test(value);
}

export function inferHomeFromCwd(cwd: string | null | undefined): string | undefined {
  if (!cwd) return undefined;
  const posixUser = /^\/Users\/([^/]+)/.exec(cwd);
  if (posixUser?.[1]) return `/Users/${posixUser[1]}`;
  const posixHome = /^\/home\/([^/]+)/.exec(cwd);
  if (posixHome?.[1]) return `/home/${posixHome[1]}`;
  const windowsUser = /^([A-Za-z]:[\\/]Users[\\/][^\\/]+)/i.exec(cwd);
  if (windowsUser?.[1]) return windowsUser[1];
  return undefined;
}

/**
 * Expands `~/` or `~\` using the home directory inferred from `cwd` when possible;
 * preserves the `~/` prefix verbatim when `cwd` does not lie under a standard home root
 * so the host expands its real `$HOME` / `%USERPROFILE%`.
 */
export function expandHomeWithCwd(
  rawPath: string,
  cwd: string | null | undefined,
): string {
  if (!rawPath.startsWith("~/") && !rawPath.startsWith("~\\")) return rawPath;
  const home = inferHomeFromCwd(cwd);
  if (!home) return rawPath;
  const separator = isWindowsAbsolutePath(home) ? "\\" : "/";
  const cleanHome = home.replace(/[\\/]+$/, "");
  const rest = rawPath.slice(2).replace(/^[/\\]+/, "");
  return separator === "\\"
    ? `${cleanHome}\\${rest.replaceAll("/", "\\")}`
    : `${cleanHome}/${rest.replaceAll("\\", "/")}`;
}

function hasUnsafeScheme(value: string): boolean {
  return HAS_SCHEME_RE.test(value) && !WINDOWS_DRIVE_RE.test(value);
}

/**
 * Validates and normalizes an absolute (`/...`, `C:/...`) or home-relative (`~/...`, `~\...`)
 * media path for host-verified asset minting. Rejects control chars, unsafe schemes, encoded
 * separators (`%00`/`%2f`/`%5c`), UNC paths, and `..` segments.
 */
export function resolveSafeAbsoluteMediaPath(
  rawPath: string | null | undefined,
): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  const path = trimmed.split(/[?#]/, 1)[0] ?? "";
  const invalid = (s: string) =>
    !s ||
    CONTROL_CHAR_RE.test(s) ||
    ENCODED_UNSAFE_PATH_RE.test(s) ||
    hasUnsafeScheme(s) ||
    /^[\\/]{2}/.test(s) ||
    s.replaceAll("\\", "/").split("/").includes("..");
  if (invalid(path)) return null;
  let decoded: string;
  try {
    decoded = decodeURIComponent(path);
  } catch {
    return null;
  }
  if (invalid(decoded)) return null;
  const normalized = decoded.replaceAll("\\", "/");
  let root: string | undefined;
  if (normalized.startsWith("~/")) {
    root = "~/";
  } else if (normalized.startsWith("/")) {
    root = "/";
  } else {
    root = /^[a-zA-Z]:\//.exec(normalized)?.[0];
  }
  if (!root) return null;
  const segments = normalized
    .slice(root.length)
    .split("/")
    .filter((s) => s.length > 0 && s !== ".");
  if (segments.length === 0) return null;
  const result = `${root}${segments.join("/")}`;
  return result.length <= MAX_MEDIA_PATH_LENGTH ? result : null;
}

/**
 * Normalizes a workspace file path into a safe relative path within `workspaceRoot`.
 * Rejects URL schemes, control chars, encoded separators, UNC paths, `..`, and paths outside
 * `workspaceRoot`.
 */
export function resolveSafeWorkspaceRelativePath(
  rawPath: string | null | undefined,
  workspaceRoot: string | null | undefined,
): string | null {
  if (typeof rawPath !== "string") return null;
  const trimmed = rawPath.trim();
  if (!trimmed || CONTROL_CHAR_RE.test(trimmed)) return null;
  const withoutFragment = trimmed.split(/[?#]/, 1)[0] ?? "";
  if (!withoutFragment) return null;
  if (
    ENCODED_UNSAFE_PATH_RE.test(withoutFragment) ||
    hasUnsafeScheme(withoutFragment) ||
    /^[\\/]{2}/.test(withoutFragment)
  ) {
    return null;
  }
  if (withoutFragment.replaceAll("\\", "/").split("/").includes("..")) {
    return null;
  }
  let decoded: string;
  try {
    decoded = decodeURIComponent(withoutFragment);
  } catch {
    return null;
  }
  if (
    !decoded ||
    CONTROL_CHAR_RE.test(decoded) ||
    ENCODED_UNSAFE_PATH_RE.test(decoded) ||
    hasUnsafeScheme(decoded) ||
    /^[\\/]{2}/.test(decoded)
  ) {
    return null;
  }
  if (isHomeRelativePath(decoded)) {
    return null;
  }
  const isWindows = WINDOWS_DRIVE_RE.test(decoded);
  const normalized = decoded.replaceAll("\\", "/");
  let relative = normalized;
  const isAbsolute = normalized.startsWith("/") || isWindows;
  if (isAbsolute) {
    if (!workspaceRoot) return null;
    const trimmedRoot = workspaceRoot.trim();
    if (!trimmedRoot || CONTROL_CHAR_RE.test(trimmedRoot) || /^[\\/]{2}/.test(trimmedRoot)) {
      return null;
    }
    const rootIsWindows = WINDOWS_DRIVE_RE.test(trimmedRoot);
    if (isWindows !== rootIsWindows) return null;
    const normRoot = trimmedRoot.replaceAll("\\", "/").replace(/\/+$/, "");
    if (!normRoot) return null;
    const compareNorm = isWindows ? normalized.toLowerCase() : normalized;
    const compareRoot = isWindows ? normRoot.toLowerCase() : normRoot;
    if (!compareNorm.startsWith(`${compareRoot}/`)) return null;
    relative = normalized.slice(normRoot.length + 1);
  }
  const segments: string[] = [];
  for (const part of relative.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") return null;
    segments.push(part);
  }
  if (segments.length === 0) return null;
  const joined = segments.join("/");
  return joined.length <= MAX_MEDIA_PATH_LENGTH ? joined : null;
}

export function markdownImageSourceFragment(source: string): string {
  return splitMarkdownLinkSearchAndHash(normalizeMarkdownLinkDestination(source)).hash;
}

function joinBaseAndRelative(baseDir: string, relativePath: string): string {
  const isWin = isWindowsAbsolutePath(baseDir);
  const separator = isWin ? "\\" : "/";
  const normalizedBase = baseDir.replaceAll("\\", "/").replace(/\/+$/, "");
  const normalizedRel = relativePath.replaceAll("\\", "/");

  let prefix = "";
  let restBase = normalizedBase;
  if (normalizedBase.startsWith("~/")) {
    prefix = "~/";
    restBase = normalizedBase.slice(2);
  } else if (normalizedBase === "~") {
    prefix = "~/";
    restBase = "";
  } else if (normalizedBase.startsWith("/")) {
    prefix = "/";
    restBase = normalizedBase.slice(1);
  } else {
    const winDrive = /^[a-zA-Z]:/.exec(normalizedBase)?.[0];
    if (winDrive) {
      prefix = `${winDrive}/`;
      restBase = normalizedBase.slice(winDrive.length).replace(/^\/+/, "");
    }
  }

  const stack = restBase.split("/").filter((seg) => seg.length > 0 && seg !== ".");
  for (const seg of normalizedRel.split("/")) {
    if (!seg || seg === ".") continue;
    if (seg === "..") {
      if (stack.length > 0) {
        stack.pop();
      } else if (!prefix) {
        stack.push("..");
      }
      continue;
    }
    stack.push(seg);
  }
  const joined = `${prefix}${stack.join("/")}`;
  return isWin ? joined.replaceAll("/", separator) : joined;
}

function hostFileSource(
  path: string,
  workspaceRoot: string | null | undefined,
): MarkdownImageSource {
  return isNetworkPath(path) && workspaceRelativeFilePath(path, workspaceRoot) === null
    ? { _tag: "Blocked" }
    : { _tag: "WorkspaceFile", path };
}

/**
 * Classifies a Markdown image/media href into:
 * - `Direct` (`http(s):`, `data:`, `blob:`, protocol-relative `//`),
 * - `WorkspaceFile` (local workspace-relative, absolute, `file://`, or `~/` path — always routed
 *   through the host's asset service for policy & magic-byte checks), or
 * - `Blocked` (unsafe schemes, UNC shares outside workspace, empty/fragment-only).
 */
export function classifyMarkdownImageSource(
  value: string | null | undefined,
  workspaceRoot?: string | null,
): MarkdownImageSource {
  if (value === null || value === undefined) return { _tag: "Blocked" };
  const source = normalizeMarkdownLinkDestination(value);
  if (source.length === 0 || source.startsWith("#") || source.startsWith("?")) {
    return { _tag: "Blocked" };
  }
  if (CONTROL_CHAR_RE.test(source)) {
    return { _tag: "Blocked" };
  }
  if (DIRECT_IMAGE_SOURCE_PATTERN.test(source)) {
    return { _tag: "Direct", uri: source };
  }
  if (/^file:/i.test(source)) {
    const rawFilePath = splitMarkdownLinkSearchAndHash(source).path;
    if (ENCODED_UNSAFE_PATH_RE.test(rawFilePath)) {
      return { _tag: "Blocked" };
    }
    const target = parseFileUrlHref(source);
    if (target === null) return { _tag: "Blocked" };
    const decoded = stripSlashPrefixedWindowsDrive(safeDecodeURIComponent(target.path));
    if (!decoded || CONTROL_CHAR_RE.test(decoded)) {
      return { _tag: "Blocked" };
    }
    return hostFileSource(decoded, workspaceRoot);
  }
  const rawPath = splitMarkdownLinkSearchAndHash(source).path;
  if (ENCODED_UNSAFE_PATH_RE.test(rawPath)) {
    return { _tag: "Blocked" };
  }
  const path = stripSlashPrefixedWindowsDrive(safeDecodeURIComponent(rawPath));
  if (path.length === 0 || CONTROL_CHAR_RE.test(path)) return { _tag: "Blocked" };
  if (path.startsWith("/") || isWindowsAbsolutePath(path)) {
    return hostFileSource(path, workspaceRoot);
  }
  if (path.startsWith("~/") || path.startsWith("~\\")) {
    return { _tag: "WorkspaceFile", path };
  }
  if (HAS_SCHEME_RE.test(path)) {
    return { _tag: "Blocked" };
  }
  if (!workspaceRoot) return { _tag: "Blocked" };
  return {
    _tag: "WorkspaceFile",
    path: joinBaseAndRelative(workspaceRoot, path),
    relative: true,
  };
}
