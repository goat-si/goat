import { isJsWhitespace, trailingRunStart, trimEndChars, type LinearScanMeter } from "./linearText.ts";

export function isWindowsDrivePath(value: string): boolean {
  return /^[a-zA-Z]:([/\\]|$)/.test(value);
}

export function isUncPath(value: string): boolean {
  return value.startsWith("\\\\");
}

/**
 * Windows treats `/` and `\` alike, so any two leading separators name a UNC
 * or device path. Touching one makes Windows sign in to that host with the
 * user's NTLM credentials, so agent-authored paths must not reach one.
 */
export function isNetworkPath(value: string): boolean {
  return /^[\\/]{2}/.test(value);
}

export function isWindowsAbsolutePath(value: string): boolean {
  return isUncPath(value) || isWindowsDrivePath(value);
}

export function isExplicitRelativePath(value: string): boolean {
  return (
    value === "." ||
    value === ".." ||
    value.startsWith("./") ||
    value.startsWith("../") ||
    value.startsWith(".\\") ||
    value.startsWith("..\\")
  );
}

function isRootPath(value: string): boolean {
  // Bare C: means the current directory on C, not its root; require the drive separator.
  return value === "/" || value === "\\" || /^[a-zA-Z]:[/\\]$/.test(value);
}

function trimTrailingPathSeparators(value: string): string {
  if (value.length === 0 || isRootPath(value)) {
    return value;
  }
  const trimmed = value.startsWith("/")
    ? trimEndChars(value, "/")
    : trimEndChars(value, "/\\");
  if (trimmed.length === 0) {
    return value;
  }
  return /^[a-zA-Z]:$/.test(trimmed) ? `${trimmed}\\` : trimmed;
}

export function normalizeProjectPathForDispatch(value: string): string {
  return trimTrailingPathSeparators(value.trim());
}

export function normalizeProjectPathForComparison(value: string): string {
  const normalized = normalizeProjectPathForDispatch(value);
  if (isWindowsDrivePath(normalized) || isUncPath(normalized)) {
    return normalized.replaceAll("/", "\\").toLowerCase();
  }
  return normalized;
}

const MSYS_DRIVE_PATH = /^\/(?:cygdrive\/)?([A-Za-z])(?=\/|$)(.*)$/su;

/**
 * Git Bash and MSYS2 mount drive C: at `/c`, Cygwin at `/cygdrive/c`. Returns the native
 * `C:\…` form, or null when the value is not a drive mount. Only a Windows host should
 * call this: on POSIX `/c/x` is an ordinary folder.
 */
export function msysDrivePathToWindows(value: string): string | null {
  const match = MSYS_DRIVE_PATH.exec(value.trim());
  if (match === null) return null;
  // One backward pass replaces the unanchored trailing-backslash regex.
  const rest = trimEndChars((match[2] ?? "").replace(/[\\/]+/gu, "\\"), "\\");
  return `${(match[1] ?? "").toUpperCase()}:${rest || "\\"}`;
}

/**
 * The path a native Windows GOAT server stores for a path reported by the host's POSIX shell:
 * drive mounts become `C:\…`, `c:/…` becomes `C:\…`. UNC paths and other shell-only paths
 * (`/tmp`, which only the host's mount table can resolve) are returned trimmed but unchanged.
 */
export function toWindowsHostPath(value: string): string {
  const trimmed = value.trim();
  const mounted = msysDrivePathToWindows(trimmed);
  if (mounted !== null) return mounted;
  if (isWindowsDrivePath(trimmed))
    return normalizeProjectPathForDispatch(
      trimmed.charAt(0).toUpperCase() + trimmed.slice(1).replaceAll("/", "\\"),
    );
  return trimmed;
}

// Windows refuses these as file names, with or without an extension.
const WINDOWS_RESERVED_NAME = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/;

export function isWindowsReservedFileName(name: string): boolean {
  return WINDOWS_RESERVED_NAME.test((name.split(".")[0] ?? "").trimEnd().toLowerCase());
}

// Latin letters NFKD leaves whole (ł, ø, ß) or splits with a spacing mark (Ŀ, ŉ).
const LATIN_FOLDS: Record<string, string> = {
  Ŀ: "L",
  ŀ: "l",
  ŉ: "n",
  Đ: "D",
  đ: "d",
  Ð: "D",
  ð: "d",
  ß: "ss",
  ẞ: "SS",
  Ł: "L",
  ł: "l",
  Ø: "O",
  ø: "o",
  Æ: "AE",
  æ: "ae",
  Œ: "OE",
  œ: "oe",
  Þ: "TH",
  þ: "th",
  Ħ: "H",
  ħ: "h",
  ı: "i",
  ĸ: "q",
  Ŋ: "N",
  ŋ: "n",
  Ŧ: "T",
  ŧ: "t",
};
const LATIN_FOLD_PATTERN = new RegExp(`[${Object.keys(LATIN_FOLDS).join("")}]`, "g");

/** Folds accented Latin letters to ASCII ("tìm" -> "tim"); other scripts pass through. */
export function foldLatinDiacritics(text: string): string {
  return text
    .replace(LATIN_FOLD_PATTERN, (letter) => LATIN_FOLDS[letter] ?? letter)
    .normalize("NFKD")
    .replace(/[\u0300-\u036f]/g, "");
}

export function newProjectFolderName(name: string): string {
  const slug = trimEndChars(
    foldLatinDiacritics(name)
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+/, "")
      .slice(0, 64),
    "-",
  );
  if (slug.length === 0) return "project";
  return isWindowsReservedFileName(slug) ? `${slug}-project` : slug;
}

const SLASH_PREFIXED_WINDOWS_DRIVE_PATTERN = /^\/[A-Za-z]:[\\/]/;

/** Browser URL parsers write `C:/foo` as `/C:/foo` for file URLs. */
export function stripSlashPrefixedWindowsDrive(path: string): string {
  return SLASH_PREFIXED_WINDOWS_DRIVE_PATTERN.test(path) ? path.slice(1) : path;
}

export function fileBasename(path: string): string {
  const trimmed = trimEndChars(path, "/\\");
  if (trimmed.length === 0) return path;
  const separatorIndex = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  return separatorIndex >= 0 ? trimmed.slice(separatorIndex + 1) : trimmed;
}

/** A path's last segment composed to NFC for display: macOS stores many names in NFD. */
export function fileDisplayName(path: string): string {
  return fileBasename(path).normalize("NFC");
}

export function workspaceRelativeFilePath(
  path: string,
  workspaceRoot: string | null | undefined,
): string | null {
  if (!workspaceRoot) return null;
  const caseInsensitive =
    isWindowsAbsolutePath(stripSlashPrefixedWindowsDrive(workspaceRoot)) ||
    (isNetworkPath(workspaceRoot) && isUncPath(path));
  const normalizedPath = caseInsensitive
    ? stripSlashPrefixedWindowsDrive(path.replaceAll("\\", "/"))
    : path;
  const normalizedRoot = trimEndChars(
    caseInsensitive
      ? stripSlashPrefixedWindowsDrive(workspaceRoot.replaceAll("\\", "/"))
      : workspaceRoot,
    "/",
  );
  const pathForCompare = caseInsensitive ? normalizedPath.toLowerCase() : normalizedPath;
  const rootForCompare = caseInsensitive ? normalizedRoot.toLowerCase() : normalizedRoot;
  if (trimEndChars(pathForCompare, "/") === rootForCompare) return ".";
  if (!pathForCompare.startsWith(`${rootForCompare}/`)) return null;
  const relativePath = normalizedPath.slice(normalizedRoot.length + 1);
  // `/repo/../x` starts with the root but escapes it; the server rejects that as a workspace path.
  let depth = 0;
  for (const segment of relativePath.split("/")) {
    if (segment === "..") depth -= 1;
    else if (segment.length > 0 && segment !== ".") depth += 1;
    if (depth < 0) return null;
  }
  return relativePath;
}

export function isAbsolutePath(value: string): boolean {
  return value.startsWith("/") || isWindowsAbsolutePath(value);
}

/** Both ~/ and ~\ home prefixes are expanded by the destination server. */
export function isHostPath(value: string): boolean {
  return isAbsolutePath(value) || value.startsWith("~/") || value.startsWith("~\\");
}

export interface QuotedPathAtEndMatch {
  readonly index: number;
  readonly match: string;
  readonly singleQuoted: string | undefined;
  readonly doubleQuoted: string | undefined;
}

/** Replaces `(?:'((?:[^']|'\\'')+)'|"([^"]+)")\s*$` with one backward pass. */
export function quotedPathAtEnd(
  text: string,
  meter?: LinearScanMeter,
): QuotedPathAtEndMatch | null {
  const end = trailingRunStart(text, isJsWhitespace, meter);
  if (end < 2) return null;
  const closingQuote = text.charAt(end - 1);
  if (closingQuote !== "'" && closingQuote !== '"') return null;

  if (closingQuote === '"') {
    for (let index = end - 2; index >= 0; index -= 1) {
      if (meter) meter.steps += 1;
      if (text.charAt(index) !== '"') continue;
      if (index === end - 2) return null;
      return {
        index,
        match: text.slice(index),
        singleQuoted: undefined,
        doubleQuoted: text.slice(index + 1, end - 1),
      };
    }
    return null;
  }

  // Inside single quotes, only the four-character shell apostrophe `'\\''` may contain a quote.
  // Complete apostrophe tokens are skipped backward; any other quote is the only possible opener.
  let index = end - 2;
  let hasContent = false;
  while (index >= 0) {
    if (meter) meter.steps += 1;
    if (text.charAt(index) !== "'") {
      hasContent = true;
      index -= 1;
      continue;
    }
    if (
      index >= 3 &&
      text.charAt(index - 3) === "'" &&
      text.charAt(index - 2) === "\\" &&
      text.charAt(index - 1) === "'"
    ) {
      hasContent = true;
      index -= 4;
      continue;
    }
    if (!hasContent) return null;
    return {
      index,
      match: text.slice(index),
      singleQuoted: text.slice(index + 1, end - 1),
      doubleQuoted: undefined,
    };
  }
  return null;
}

// Finder and Explorer copy a path ready for a shell: `'/a b'`, `/a\'s\ b`, or `"C:\a b"`.
const SHELL_ESCAPE = /\\([\s'"\\()[\]{}<>|&;$`!*?#~^=])/g;

// Folder browsers only navigate `~/` home paths, so a pasted `~\` path is not a replacement.
function isPastedFolderPath(value: string): boolean {
  return isAbsolutePath(value) || value.startsWith("~/");
}

/**
 * What a folder box holds after a change. A full path pasted into it replaces the box, even after
 * the text already there, because `~/'/a b'` would create that nested folder.
 */
export function resolvePastedPath(previous: string, next: string): string {
  const isTyping = next.startsWith(previous)
    ? next.length === previous.length + 1
    : previous.startsWith(next);
  if (isTyping) return next;

  const match = quotedPathAtEnd(next);
  // Text before the quote that wasn't in the box is a search, not a folder to paste after.
  if (match && previous.startsWith(next.slice(0, match.index).trimEnd())) {
    const quoted = match.singleQuoted?.replaceAll("'\\''", "'") ?? match.doubleQuoted ?? "";
    if (isPastedFolderPath(quoted)) return quoted;
  }

  // Without a trailing separator, `/a` then `/a/b` is a longer path, not one pasted after a folder.
  const afterFolder = /[/\\]$/.test(previous) && next.startsWith(previous);
  const path = afterFolder ? next.slice(previous.length) : next;
  if (!isPastedFolderPath(path)) return next;
  // `\` separates folders in Windows paths, so it only escapes in `/` and `~/` paths.
  return isWindowsAbsolutePath(path) ? path : path.replace(SHELL_ESCAPE, "$1");
}

export function resolveWorkspaceFilePath(path: string, workspaceRoot: string): string {
  if (isAbsolutePath(path) || path.startsWith("~/") || path.startsWith("~\\")) return path;
  const isWindows = isWindowsAbsolutePath(workspaceRoot);
  const base = trimEndChars(workspaceRoot, isWindows ? "/\\" : "/");
  return isWindows ? `${base}\\${path.replaceAll("/", "\\")}` : `${base}/${path}`;
}
