// Electron `will-download` manager for the desktop preview browser (GOAT 2 Wave 2 Lane W2-H: S2-12).
// Pure TypeScript with injectable filesystem/clock ports so every path-sanitization, collision, progress,
// cancellation, and history-retention rule is unit-testable under `node:test`.
import { createHash, randomUUID } from "node:crypto";
import { rawFsSync } from "../updates/rawFs.ts";
const { existsSync, lstatSync, mkdirSync, realpathSync, rmSync } = rawFsSync;
import { tmpdir } from "node:os";
import { extname, isAbsolute, join, relative, sep } from "node:path";
import type { DesktopPreviewDownloadRecord, DesktopPreviewDownloadState } from "./previewContracts.ts";
import { stripPreviewUrlUserinfo } from "./previewUrl.ts";

export const DEFAULT_MAX_COMPLETED_DOWNLOADS = 200;
export const DEFAULT_MAX_CONCURRENT_PER_WEB_CONTENTS = 3;
export const DEFAULT_MAX_GLOBAL_ACTIVE_DOWNLOADS = 16;
export const DEFAULT_MAX_DOWNLOADS_PER_WINDOW = 10;
export const DEFAULT_RATE_WINDOW_MS = 60_000;
export const DEFAULT_PROGRESS_THROTTLE_MS = 250;
export const MAX_DOWNLOAD_URL_LENGTH = 2_048;
export const AGENT_DOWNLOADS_DIR_NAME = "agent-downloads";
/** The largest decoded `data:` URI payload any download may write (Part 4-2 2.9d). */
export const MAX_DATA_URI_DOWNLOAD_BYTES = 25 * 1024 * 1024;
const DEFAULT_MAX_AUTO_SAVE_BYTES = 100 * 1024 * 1024;
const MAX_FILENAME_UTF8_BYTES = 200;
const MAX_PRESERVED_EXT_UTF8_BYTES = 24;
const MAX_COLLISION_ATTEMPTS = 1_000;
const MAX_REFUSED_DOWNLOADS = 64;
const WINDOWS_RESERVED_BASENAME_RE = /^(?:con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;
/** The `data:` header (media type and parameters) must end with its comma within this many characters. */
const MAX_DATA_URI_HEADER_CHARS = 512;
const MIME_TOKEN_RE = /^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/;
const BASE64_PAYLOAD_RE = /^[A-Za-z0-9+/]*={0,2}$/;
/** Media types a page could use to drop an active document or a program through a `data:` download. */
const DANGEROUS_DATA_URI_MIME_TYPES: ReadonlySet<string> = new Set([
  "text/html", "application/xhtml+xml", "image/svg+xml", "application/x-msdownload", "application/x-msdos-program",
  "application/x-executable", "application/x-mach-binary", "application/x-elf", "application/x-sh", "application/x-shellscript",
  "application/x-csh", "application/x-bat", "application/x-apple-diskimage", "application/vnd.microsoft.portable-executable",
  "application/java-archive", "application/vnd.android.package-archive", "application/x-msi", "application/x-hta", "application/hta",
]);
/** Program and active web document extensions a `data:` download never gets. */
const DANGEROUS_DATA_URI_EXTENSIONS: ReadonlySet<string> = new Set([
  ".exe", ".msi", ".dmg", ".pkg", ".app", ".sh", ".bash", ".zsh", ".bat", ".cmd", ".ps1", ".vbs", ".vbe", ".js", ".mjs", ".cjs",
  ".jse", ".scr", ".jar", ".apk", ".hta", ".com", ".pif", ".cpl", ".reg", ".lnk", ".command", ".tool", ".workflow", ".desktop", ".appimage",
  ".html", ".htm", ".xhtml", ".svg", ".svgz", ".mhtml", ".mht",
]);
/**
 * Program extensions an agent/background auto-save never writes: every program entry of the data: list above (the
 * active web documents stay allowed) plus Linux launchers. `.bin` is data and stays allowed.
 */
const BLOCKED_AUTO_SAVE_EXTENSIONS: ReadonlySet<string> = new Set([
  ".exe", ".msi", ".dmg", ".pkg", ".app", ".sh", ".bash", ".zsh", ".bat", ".cmd", ".ps1", ".vbs", ".vbe", ".js", ".mjs", ".cjs",
  ".jse", ".scr", ".jar", ".apk", ".hta", ".com", ".pif", ".cpl", ".reg", ".lnk", ".command", ".tool", ".workflow", ".desktop", ".appimage",
]);

const isHexDigit = (code: number): boolean =>
  (code >= 0x30 && code <= 0x39) || (code >= 0x41 && code <= 0x46) || (code >= 0x61 && code <= 0x66);

/**
 * Bytes of a percent-encoded data: payload once decoded, in one pass that stops once it passes limit: each %XX is one
 * byte, every other character its UTF-8 length (a surrogate pair 4, a lone surrogate 3 as U+FFFD).
 */
const percentDecodedUtf8Bytes = (text: string, start: number, limit: number): number => {
  let bytes = 0;
  for (let i = start; i < text.length && bytes <= limit; ) {
    const code = text.charCodeAt(i);
    if (code === 0x25 && i + 2 < text.length && isHexDigit(text.charCodeAt(i + 1)) && isHexDigit(text.charCodeAt(i + 2))) {
      bytes += 1;
      i += 3;
    } else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length && (text.charCodeAt(i + 1) & 0xfc00) === 0xdc00) {
      bytes += 4;
      i += 2;
    } else {
      bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : 3;
      i += 1;
    }
  }
  return bytes;
};

/**
 * Deterministic, traversal-safe directory path under `<dataDir>/agent-downloads/` for a thread's
 * isolated agent browser downloads. Mirrors `agent_downloads_bucket` in Rust `upload_guard.rs`.
 */
export const resolveAgentDownloadsDir = (dataDir: string, threadId?: string | null): string => {
  const base = join(dataDir, AGENT_DOWNLOADS_DIR_NAME);
  const trimmed = typeof threadId === "string" ? threadId.trim() : "";
  if (trimmed.length === 0) return join(base, "unscoped");
  const rawPrefix = [...trimmed]
    .slice(0, 16)
    .map((ch) => (/^[A-Za-z0-9_-]$/.test(ch) ? ch.toLowerCase() : "_"))
    .join("");
  const prefix = rawPrefix.replace(/^[_-]+|[_-]+$/g, "") || "thread";
  const hex = createHash("sha256").update(trimmed, "utf8").digest("hex").slice(0, 12);
  return join(base, `t-${prefix}-${hex}`);
};

export interface DownloadWebContentsLike {
  readonly id: number;
}

export interface DownloadItemLike {
  getURL(): string;
  getFilename(): string;
  getMimeType(): string;
  getSavePath(): string;
  setSavePath(path: string): void;
  getTotalBytes(): number;
  getReceivedBytes(): number;
  getState(): DesktopPreviewDownloadState;
  cancel(): void;
  on(event: "updated", listener: (event: unknown, state: "progressing" | "interrupted") => void): unknown;
  off(event: "updated", listener: (event: unknown, state: "progressing" | "interrupted") => void): unknown;
  once(
    event: "done",
    listener: (event: unknown, state: "completed" | "cancelled" | "interrupted") => void,
  ): unknown;
  off(
    event: "done",
    listener: (event: unknown, state: "completed" | "cancelled" | "interrupted") => void,
  ): unknown;
}

export interface DownloadSessionLike {
  on(
    event: "will-download",
    listener: (event: unknown, item: DownloadItemLike, webContents: DownloadWebContentsLike) => void,
  ): unknown;
  off(
    event: "will-download",
    listener: (event: unknown, item: DownloadItemLike, webContents: DownloadWebContentsLike) => void,
  ): unknown;
}

export type DownloadSaveDecision =
  | { readonly mode: "dialog" }
  | { readonly mode: "auto"; readonly dir: string }
  | { readonly mode: "cancel"; readonly reason: string };

export interface DownloadSaveContext {
  readonly webContents: DownloadWebContentsLike;
  readonly filename: string;
  readonly url: string;
}

export interface BrowserDownloadManagerDeps {
  /**
   * Optional save-target policy. Defaults to `{ mode: "dialog" }` (preserving Electron's native
   * Save dialog so untrusted pages cannot silently write into `~/Downloads` without consent).
   */
  readonly resolveSaveTarget?: (context: DownloadSaveContext) => DownloadSaveDecision;
  /** Returns true when the downloading WebContents belongs to an agent/background tab (BD-205 headless auto-save). */
  readonly isAgentOrBackground?: (webContents: DownloadWebContentsLike) => boolean;
  /** Target directory for headless agent/background downloads (falls back to getDownloadsDir or os.tmpdir()/goat2-downloads). */
  readonly getAgentDownloadsDir?: (webContents: DownloadWebContentsLike) => string;
  /** Optional containment base root that every auto-save target directory must remain inside after canonicalization. */
  readonly agentDownloadsBaseDir?: string;
  readonly getDownloadsDir?: () => string;
  readonly pathExists?: (filePath: string) => boolean;
  readonly mkdir?: (dir: string) => void;
  readonly isSymlink?: (filePath: string) => boolean;
  readonly realpath?: (filePath: string) => string;
  readonly removeFile?: (filePath: string) => void;
  readonly maxAutoSaveBytes?: number;
  /** Cap on a `data:` download's decoded size (default MAX_DATA_URI_DOWNLOAD_BYTES). */
  readonly maxDataUriBytes?: number;
  readonly now?: () => number;
  readonly maxCompletedHistory?: number;
  readonly maxConcurrentPerWebContents?: number;
  readonly maxGlobalActive?: number;
  readonly maxDownloadsPerWindow?: number;
  readonly rateWindowMs?: number;
  readonly progressThrottleMs?: number;
  readonly log?: (line: string) => void;
}

export interface BrowserDownloadManager {
  readonly installOnSession: (session: DownloadSessionLike) => void;
  readonly listDownloads: () => ReadonlyArray<DesktopPreviewDownloadRecord>;
  /** The latest downloads refused before they started (a limit, a policy, a blocked type), as cancelled records. */
  readonly listRefusedDownloads: () => ReadonlyArray<DesktopPreviewDownloadRecord>;
  readonly getDownload: (id: string) => DesktopPreviewDownloadRecord | undefined;
  readonly cancelDownload: (id: string) => boolean;
  readonly onUpdate: (listener: (record: DesktopPreviewDownloadRecord) => void) => () => void;
  readonly dispose: () => void;
}

/** Slices `value` to at most `maxBytes` UTF-8 bytes without splitting multi-byte code points or surrogate pairs. */
const sliceUtf8Bytes = (value: string, maxBytes: number): string => {
  if (maxBytes <= 0 || value.length === 0) return "";
  if (Buffer.byteLength(value, "utf8") <= maxBytes) return value;
  let bytes = 0;
  let end = 0;
  for (const ch of value) {
    const chBytes = Buffer.byteLength(ch, "utf8");
    if (bytes + chBytes > maxBytes) break;
    bytes += chBytes;
    end += ch.length;
  }
  return value.slice(0, end);
};

/**
 * Sanitizes a download URL for in-memory retention and IPC forwarding:
 * keeps only the scheme for `data:` / `blob:` URLs (avoiding multi-MB base64 payloads)
 * removes URL userinfo and caps all other URLs at `MAX_DOWNLOAD_URL_LENGTH` characters.
 */
export const sanitizeDownloadUrl = (raw: string): string => {
  const cleaned = raw.replace(/[\u0000-\u001f\u007f]/g, "").trim();
  const schemeMatch = /^(data|blob):/i.exec(cleaned);
  const scheme = schemeMatch?.[1];
  if (scheme !== undefined) {
    return `${scheme.toLowerCase()}:`;
  }
  const url = stripPreviewUrlUserinfo(cleaned);
  if (url.length <= MAX_DOWNLOAD_URL_LENGTH) return url;
  return `${url.slice(0, MAX_DOWNLOAD_URL_LENGTH - 1)}…`;
};

/**
 * Sanitizes a browser-supplied download filename: strips path components (`/` and `\`), control/NUL/bidi
 * characters, Windows-illegal characters, and leading/trailing dots and spaces; prefixes Windows reserved
 * device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`); prevents `..` traversal;
 * caps length by UTF-8 bytes (safe for 255-byte filesystems with CJK/emoji) while preserving the file
 * extension; falls back to `"download"` if empty.
 */
export const sanitizeDownloadFilename = (raw: string): string => {
  const withoutTrailingSep = raw.replace(/[\\/]+$/g, "");
  const segments = withoutTrailingSep.split(/[\\/]/);
  const base = segments[segments.length - 1] ?? "";
  let cleaned = base
    .replace(/[\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, "")
    .replace(/[<>:"|?*]/g, "_")
    .replace(/^[.\s]+/, "")
    .replace(/[.\s]+$/, "");

  if (cleaned.length === 0 || cleaned === "." || cleaned === "..") {
    return "download";
  }

  const firstDot = cleaned.indexOf(".");
  const baseStem = firstDot > 0 ? cleaned.slice(0, firstDot) : cleaned;
  if (WINDOWS_RESERVED_BASENAME_RE.test(baseStem)) {
    cleaned = `_${cleaned}`;
  }

  if (Buffer.byteLength(cleaned, "utf8") > MAX_FILENAME_UTF8_BYTES) {
    const dot = cleaned.lastIndexOf(".");
    const ext = dot > 0 ? cleaned.slice(dot) : "";
    const extBytes = Buffer.byteLength(ext, "utf8");
    if (extBytes > 0 && extBytes <= MAX_PRESERVED_EXT_UTF8_BYTES && extBytes < MAX_FILENAME_UTF8_BYTES) {
      const stem = sliceUtf8Bytes(cleaned.slice(0, dot), MAX_FILENAME_UTF8_BYTES - extBytes).replace(
        /[.\s]+$/,
        "",
      );
      cleaned = `${stem.length > 0 ? stem : "download"}${ext}`;
    } else {
      cleaned = sliceUtf8Bytes(cleaned, MAX_FILENAME_UTF8_BYTES).replace(/[.\s]+$/, "") || "download";
    }
  }

  return cleaned;
};

/**
 * Picks a non-colliding path inside `dir` for `filename` (`report.pdf` -> `report (1).pdf`, etc.),
 * falling back to a random UUID suffix after a bounded number of collision checks.
 */
export const resolveUniqueSavePath = (
  dir: string,
  filename: string,
  exists: (filePath: string) => boolean,
): string => {
  const safeName = sanitizeDownloadFilename(filename);
  const initial = join(dir, safeName);
  if (!exists(initial)) return initial;

  const ext = extname(safeName);
  const hasExt = ext.length > 0 && ext.length < safeName.length;
  const stem = hasExt ? safeName.slice(0, safeName.length - ext.length) : safeName;
  const suffix = hasExt ? ext : "";

  for (let index = 1; index <= MAX_COLLISION_ATTEMPTS; index += 1) {
    const candidate = join(dir, `${stem} (${index})${suffix}`);
    if (!exists(candidate)) return candidate;
  }

  return join(dir, `${stem}-${randomUUID().slice(0, 8)}${suffix}`);
};

/** The lowercased extension of the name a download would be saved under (after sanitizing: trailing dots, ADS colons). */
const savedExtension = (rawFilename: string): string => extname(sanitizeDownloadFilename(rawFilename)).toLowerCase();

/** Whether an agent/background auto-save would write a program (`Payload.EXE` included); `.bin` is data. */
export const isBlockedAutoSaveExecutable = (filename: string): boolean =>
  BLOCKED_AUTO_SAVE_EXTENSIONS.has(savedExtension(filename));

const baseMimeType = (raw: string): string => (raw.split(";")[0] ?? "").trim().toLowerCase();

const isDangerousMimeType = (mime: string): boolean =>
  DANGEROUS_DATA_URI_MIME_TYPES.has(mime) || mime.includes("javascript") || mime.includes("ecmascript");

export type DataUriDownloadVerdict =
  | { readonly ok: true; readonly mimeType: string; readonly base64: boolean; readonly decodedBytes: number }
  | { readonly ok: false; readonly reason: "malformed_data_uri" | "dangerous_data_uri" | "data_uri_too_large" };

/**
 * Fail-closed check of a `data:` download (RFC 2397) on its raw URL, before sanitizeDownloadUrl shortens it to "data:".
 * Refuses a header without a comma in its first 512 characters, with control characters or a malformed media type; a
 * base64 payload whose length is not a multiple of 4 or that holds other characters; a decoded size over maxBytes; and
 * an active document or program by its header media type, the browser-reported type or the saved file's extension.
 */
export const validateDataUriDownload = (
  rawUrl: string,
  rawFilename: string,
  reportedMime: string,
  maxBytes: number,
): DataUriDownloadVerdict => {
  if (!/^data:/i.test(rawUrl)) return { ok: false, reason: "malformed_data_uri" };
  const comma = rawUrl.indexOf(",", 5);
  if (comma < 0 || comma - 5 > MAX_DATA_URI_HEADER_CHARS) return { ok: false, reason: "malformed_data_uri" };
  const header = rawUrl.slice(5, comma);
  if (/[\u0000-\u001f\u007f]/.test(header)) return { ok: false, reason: "malformed_data_uri" };
  const params = header.split(";").map((part) => part.trim());
  const base64 = params.length > 1 && params[params.length - 1]?.toLowerCase() === "base64";
  const declared = (params[0] ?? "").toLowerCase();
  if (declared.length > 0 && !MIME_TOKEN_RE.test(declared)) return { ok: false, reason: "malformed_data_uri" };
  const mimeType = declared.length > 0 ? declared : "text/plain";
  const payloadLength = rawUrl.length - comma - 1;
  let decodedBytes: number;
  if (base64) {
    if (payloadLength % 4 !== 0) return { ok: false, reason: "malformed_data_uri" };
    const pad = rawUrl.endsWith("==") ? 2 : rawUrl.endsWith("=") ? 1 : 0;
    decodedBytes = (payloadLength / 4) * 3 - pad;
  } else {
    decodedBytes = percentDecodedUtf8Bytes(rawUrl, comma + 1, maxBytes);
  }
  // Size before the base64 alphabet scan, so an oversized payload is refused without scanning it.
  if (decodedBytes > maxBytes) return { ok: false, reason: "data_uri_too_large" };
  if (base64 && !BASE64_PAYLOAD_RE.test(rawUrl.slice(comma + 1))) return { ok: false, reason: "malformed_data_uri" };
  if (isDangerousMimeType(mimeType) || isDangerousMimeType(baseMimeType(reportedMime))) {
    return { ok: false, reason: "dangerous_data_uri" };
  }
  if (DANGEROUS_DATA_URI_EXTENSIONS.has(savedExtension(rawFilename))) return { ok: false, reason: "dangerous_data_uri" };
  return { ok: true, mimeType, base64, decodedBytes };
};

/** Why a download was refused before it started. */
type DownloadRefusal =
  | "download_limit" | "policy" | "program_blocked" | "too_large" | "save_folder_unavailable"
  | Extract<DataUriDownloadVerdict, { readonly ok: false }>["reason"];

interface ActiveDownloadEntry {
  readonly item: DownloadItemLike;
  readonly savePath: string;
  readonly webContentsId: number | null;
  readonly autoSave: boolean;
  readonly detach: () => void;
}

const isContainedInside = (baseDir: string, candidate: string): boolean => {
  const rel = relative(baseDir, candidate);
  return rel !== ".." && !rel.startsWith(`..${sep}`) && !rel.startsWith("../") && !rel.startsWith("..\\") && !isAbsolute(rel);
};

export function createBrowserDownloadManager(deps: BrowserDownloadManagerDeps = {}): BrowserDownloadManager {
  const pathExists = deps.pathExists ?? existsSync;
  const mkdir =
    deps.mkdir ??
    ((dir: string) => {
      mkdirSync(dir, { recursive: true, mode: 0o700 });
    });
  const usesRealFs = deps.mkdir === undefined && deps.pathExists === undefined;
  const isSymlink =
    deps.isSymlink ??
    (usesRealFs
      ? (filePath: string) => {
          try {
            return lstatSync(filePath).isSymbolicLink();
          } catch {
            return false;
          }
        }
      : undefined);
  const realpath = deps.realpath ?? (usesRealFs ? (filePath: string) => realpathSync(filePath) : undefined);
  const removeFile =
    deps.removeFile ??
    (usesRealFs
      ? (filePath: string) => {
          try {
            rmSync(filePath, { force: true });
          } catch {
            // best-effort cleanup of oversized auto-saved download
          }
        }
      : undefined);
  const maxAutoSaveBytes = Math.max(1, deps.maxAutoSaveBytes ?? DEFAULT_MAX_AUTO_SAVE_BYTES);
  const maxDataUriBytes = Math.max(1, deps.maxDataUriBytes ?? MAX_DATA_URI_DOWNLOAD_BYTES);
  const now = deps.now ?? (() => Date.now());
  const maxCompletedHistory = Math.max(1, deps.maxCompletedHistory ?? DEFAULT_MAX_COMPLETED_DOWNLOADS);
  const maxConcurrentPerWebContents = Math.max(
    1,
    deps.maxConcurrentPerWebContents ?? DEFAULT_MAX_CONCURRENT_PER_WEB_CONTENTS,
  );
  const maxGlobalActive = Math.max(1, deps.maxGlobalActive ?? DEFAULT_MAX_GLOBAL_ACTIVE_DOWNLOADS);
  const maxDownloadsPerWindow = Math.max(1, deps.maxDownloadsPerWindow ?? DEFAULT_MAX_DOWNLOADS_PER_WINDOW);
  const rateWindowMs = Math.max(1_000, deps.rateWindowMs ?? DEFAULT_RATE_WINDOW_MS);
  const progressThrottleMs = Math.max(0, deps.progressThrottleMs ?? DEFAULT_PROGRESS_THROTTLE_MS);
  const resolveSaveTarget =
    deps.resolveSaveTarget ??
    ((context: DownloadSaveContext): DownloadSaveDecision => {
      if (deps.isAgentOrBackground?.(context.webContents) === true) {
        const dir =
          deps.getAgentDownloadsDir?.(context.webContents) ||
          deps.getDownloadsDir?.() ||
          join(tmpdir(), "goat2-downloads");
        return { mode: "auto", dir };
      }
      return { mode: "dialog" };
    });

  const prepareAutoSaveDir = (rawDir: string): string | null => {
    if (
      rawDir.length === 0 ||
      /[\u0000-\u001f\u007f]/.test(rawDir) ||
      !isAbsolute(rawDir) ||
      rawDir.split(/[\\/]/).includes("..")
    ) {
      return null;
    }
    if (deps.agentDownloadsBaseDir !== undefined) {
      const base = deps.agentDownloadsBaseDir;
      if (!isAbsolute(base) || /[\u0000-\u001f\u007f]/.test(base) || base.split(/[\\/]/).includes("..")) {
        return null;
      }
      if (isSymlink?.(base) === true) return null;
      try {
        mkdir(base);
      } catch (error) {
        deps.log?.(`download base directory creation failed (${base}): ${String(error)}`);
        return null;
      }
      if (isSymlink?.(base) === true) return null;
    }
    if (isSymlink?.(rawDir) === true) return null;
    try {
      mkdir(rawDir);
    } catch (error) {
      deps.log?.(`download directory creation failed (${rawDir}): ${String(error)}`);
      return null;
    }
    if (isSymlink?.(rawDir) === true) return null;
    let canonicalDir = rawDir;
    if (realpath !== undefined) {
      try {
        canonicalDir = realpath(rawDir);
      } catch (error) {
        deps.log?.(`download directory realpath failed (${rawDir}): ${String(error)}`);
        return null;
      }
    }
    if (deps.agentDownloadsBaseDir !== undefined) {
      let canonicalBase = deps.agentDownloadsBaseDir;
      if (realpath !== undefined) {
        try {
          canonicalBase = realpath(deps.agentDownloadsBaseDir);
        } catch (error) {
          deps.log?.(`download base realpath failed (${deps.agentDownloadsBaseDir}): ${String(error)}`);
          return null;
        }
      }
      if (canonicalDir === canonicalBase || !isContainedInside(canonicalBase, canonicalDir)) return null;
    }
    return canonicalDir;
  };

  let disposed = false;
  const installedSessions = new WeakSet<DownloadSessionLike>();
  const sessionCleanups = new Set<() => void>();
  const records = new Map<string, DesktopPreviewDownloadRecord>();
  const activeDownloads = new Map<string, ActiveDownloadEntry>();
  const reservedPaths = new Set<string>();
  /** Downloads refused before they started, oldest first; kept apart so a page cannot push out the person's history. */
  const refused: DesktopPreviewDownloadRecord[] = [];
  const recentStartsByContents = new Map<number, Array<number>>();
  const listeners = new Set<(record: DesktopPreviewDownloadRecord) => void>();

  const activeCountForContents = (webContentsId: number): number => {
    let count = 0;
    for (const active of activeDownloads.values()) {
      if (active.webContentsId === webContentsId) count += 1;
    }
    return count;
  };

  const checkAndRecordRateLimit = (webContentsId: number | null, timestamp: number): string | null => {
    if (activeDownloads.size >= maxGlobalActive) {
      return `global active download cap (${maxGlobalActive}) reached`;
    }
    if (webContentsId === null) return null;
    if (activeCountForContents(webContentsId) >= maxConcurrentPerWebContents) {
      return `per-tab concurrent download cap (${maxConcurrentPerWebContents}) reached`;
    }
    const cutoff = timestamp - rateWindowMs;
    const recent = (recentStartsByContents.get(webContentsId) ?? []).filter((t) => t > cutoff);
    if (recent.length >= maxDownloadsPerWindow) {
      recentStartsByContents.set(webContentsId, recent);
      return `per-tab download rate limit (${maxDownloadsPerWindow}/${rateWindowMs}ms) reached`;
    }
    recent.push(timestamp);
    recentStartsByContents.set(webContentsId, recent);
    // Keep the rate-limit map bounded across closed tabs.
    if (recentStartsByContents.size > 256) {
      for (const [key, times] of recentStartsByContents) {
        if (times.every((t) => t <= cutoff)) recentStartsByContents.delete(key);
      }
    }
    return null;
  };

  const emit = (record: DesktopPreviewDownloadRecord): void => {
    for (const listener of [...listeners]) {
      try {
        listener(record);
      } catch (error) {
        deps.log?.(`download listener error: ${String(error)}`);
      }
    }
  };

  const pruneCompletedHistory = (): void => {
    let terminalCount = 0;
    for (const [id, record] of records) {
      if (!activeDownloads.has(id) && record.state !== "progressing") {
        terminalCount += 1;
      }
    }
    if (terminalCount <= maxCompletedHistory) return;
    let toRemove = terminalCount - maxCompletedHistory;
    for (const [id, record] of records) {
      if (toRemove <= 0) break;
      if (activeDownloads.has(id) || record.state === "progressing") continue;
      records.delete(id);
      toRemove -= 1;
    }
  };

  const finalizeDownload = (
    id: string,
    terminalState: "completed" | "cancelled" | "interrupted",
  ): DesktopPreviewDownloadRecord | undefined => {
    const active = activeDownloads.get(id);
    if (active !== undefined) {
      active.detach();
      activeDownloads.delete(id);
      reservedPaths.delete(active.savePath);
    }
    const current = records.get(id);
    if (current === undefined) return undefined;
    const updated: DesktopPreviewDownloadRecord = {
      ...current,
      receivedBytes: active ? active.item.getReceivedBytes() : current.receivedBytes,
      totalBytes: active ? active.item.getTotalBytes() : current.totalBytes,
      savePath: (active ? active.item.getSavePath() : "") || current.savePath,
      state: terminalState,
      completedAt: now(),
    };
    records.set(id, updated);
    pruneCompletedHistory();
    emit(updated);
    return updated;
  };

  const installOnSession = (session: DownloadSessionLike): void => {
    if (disposed || installedSessions.has(session)) return;
    installedSessions.add(session);

    const onWillDownload = (
      _event: unknown,
      item: DownloadItemLike,
      webContents: DownloadWebContentsLike,
    ): void => {
      if (disposed) return;
      if (typeof item.getState === "function" && item.getState() !== "progressing") return;
      const webContentsId = typeof webContents?.id === "number" ? webContents.id : null;
      const startedAt = now();
      const id = randomUUID();
      const filename = sanitizeDownloadFilename(item.getFilename());
      const rawUrl = item.getURL();
      const url = sanitizeDownloadUrl(rawUrl);
      /** Cancels before anything is written and keeps a record, so whoever waits for this download learns its end. */
      const refuse = (refusedReason: DownloadRefusal, line: string): void => {
        deps.log?.(line);
        refused.push({
          id, url, filename, mimeType: item.getMimeType(), savePath: "", totalBytes: item.getTotalBytes(), receivedBytes: 0,
          state: "cancelled", startedAt, completedAt: startedAt, webContentsId, refusedReason,
        });
        item.cancel();
        if (refused.length > MAX_REFUSED_DOWNLOADS) refused.shift();
      };
      const limitReason = checkAndRecordRateLimit(webContentsId, startedAt);
      if (limitReason !== null) {
        refuse("download_limit", `download refused (${limitReason}): ${filename}`);
        return;
      }

      // Part 4-2 2.9d: a data: download is checked on its raw URL, also when Electron already has a save path.
      let dataUriBytes = 0;
      if (url === "data:") {
        const verdict = validateDataUriDownload(rawUrl.replace(/^[\u0000-\u0020]+/, ""), item.getFilename(), item.getMimeType(), maxDataUriBytes);
        if (!verdict.ok) {
          refuse(verdict.reason, `download cancelled (${verdict.reason}): ${filename}`);
          return;
        }
        dataUriBytes = verdict.decodedBytes;
      }
      let savePath = item.getSavePath();
      let isAutoSave = false;
      // An agent/background download Electron already has a save path for is still an auto-save: no program, ever.
      if (
        savePath.length > 0 &&
        deps.isAgentOrBackground?.(webContents) === true &&
        (isBlockedAutoSaveExecutable(filename) || isBlockedAutoSaveExecutable(savePath))
      ) {
        refuse("program_blocked", `download cancelled: auto-save never writes a program (${filename})`);
        return;
      }
      if (savePath.length === 0) {
        const decision = resolveSaveTarget({ webContents, filename, url });
        if (decision.mode === "cancel") {
          refuse("policy", `download cancelled by policy (${decision.reason}): ${filename}`);
          return;
        }
        if (decision.mode === "auto") {
          isAutoSave = true;
          if (isBlockedAutoSaveExecutable(filename)) {
            refuse("program_blocked", `download cancelled: auto-save never writes a program (${filename})`);
            return;
          }
          const expectedBytes = Math.max(item.getTotalBytes(), dataUriBytes);
          if (expectedBytes > maxAutoSaveBytes) {
            refuse("too_large", `download cancelled: size (${expectedBytes}) exceeds auto-save cap (${maxAutoSaveBytes}) for ${filename}`);
            return;
          }
          const rawTargetDir = decision.dir || deps.getDownloadsDir?.() || "";
          const targetDir = prepareAutoSaveDir(rawTargetDir);
          if (targetDir === null) {
            refuse("save_folder_unavailable", `download cancelled: unsafe or unavailable auto-save directory for ${filename}`);
            return;
          }
          const candidatePath = resolveUniqueSavePath(
            targetDir,
            filename,
            (candidate) => reservedPaths.has(candidate) || pathExists(candidate),
          );
          const relLeaf = relative(targetDir, candidatePath);
          if (
            relLeaf.length === 0 ||
            !isContainedInside(targetDir, candidatePath) ||
            relLeaf.includes(sep) ||
            relLeaf.includes("/") ||
            relLeaf.includes("\\") ||
            isSymlink?.(candidatePath) === true
          ) {
            refuse("save_folder_unavailable", `download cancelled: resolved path escaped auto-save directory for ${filename}`);
            return;
          }
          savePath = candidatePath;
          reservedPaths.add(savePath);
          item.setSavePath(savePath);
        }
        // mode === "dialog": leave savePath unset so Electron prompts the user with its native Save dialog.
      }

      const initial: DesktopPreviewDownloadRecord = {
        id,
        url,
        filename,
        mimeType: item.getMimeType(),
        savePath,
        totalBytes: item.getTotalBytes(),
        receivedBytes: item.getReceivedBytes(),
        state: "progressing",
        startedAt,
        completedAt: null,
        webContentsId,
      };
      records.set(id, initial);

      let lastEmittedAt = startedAt;
      const onUpdated = (_updateEvent: unknown, state: "progressing" | "interrupted"): void => {
        if (disposed || !activeDownloads.has(id)) return;
        const current = records.get(id);
        if (current === undefined) return;
        const receivedBytes = item.getReceivedBytes();
        const totalBytes = item.getTotalBytes();
        if (isAutoSave && (receivedBytes > maxAutoSaveBytes || totalBytes > maxAutoSaveBytes)) {
          deps.log?.(`download cancelled mid-stream: exceeded auto-save cap (${maxAutoSaveBytes}) for ${filename}`);
          cancelDownload(id);
          return;
        }
        const nextState = state === "interrupted" ? "interrupted" : "progressing";
        const nextSavePath = item.getSavePath() || current.savePath;
        const updated: DesktopPreviewDownloadRecord = {
          ...current,
          receivedBytes,
          totalBytes,
          savePath: nextSavePath,
          state: nextState,
        };
        records.set(id, updated);
        const timestamp = now();
        const significantChange = nextState !== current.state || nextSavePath !== current.savePath;
        if (significantChange || progressThrottleMs === 0 || timestamp - lastEmittedAt >= progressThrottleMs) {
          lastEmittedAt = timestamp;
          emit(updated);
        }
      };

      const onDone = (_doneEvent: unknown, state: "completed" | "cancelled" | "interrupted"): void => {
        if (disposed || !activeDownloads.has(id)) return;
        if (
          isAutoSave &&
          state === "completed" &&
          (item.getReceivedBytes() > maxAutoSaveBytes || item.getTotalBytes() > maxAutoSaveBytes)
        ) {
          deps.log?.(`download cancelled on completion: exceeded auto-save cap (${maxAutoSaveBytes}) for ${filename}`);
          const writtenPath = item.getSavePath() || savePath;
          if (writtenPath.length > 0) removeFile?.(writtenPath);
          finalizeDownload(id, "cancelled");
          return;
        }
        finalizeDownload(id, state);
      };

      const detach = (): void => {
        item.off("updated", onUpdated);
        item.off("done", onDone);
      };

      activeDownloads.set(id, { item, savePath, webContentsId, autoSave: isAutoSave, detach });
      item.on("updated", onUpdated);
      item.once("done", onDone);
      emit(initial);
    };

    session.on("will-download", onWillDownload);
    sessionCleanups.add(() => {
      session.off("will-download", onWillDownload);
    });
  };

  const cancelDownload = (id: string): boolean => {
    const active = activeDownloads.get(id);
    const current = records.get(id);
    if (active === undefined || current === undefined || current.state !== "progressing") {
      return false;
    }
    active.item.cancel();
    // If `item.cancel()` did not synchronously trigger `"done"`, finalize immediately and detach listeners.
    if (activeDownloads.has(id)) {
      finalizeDownload(id, "cancelled");
    }
    return true;
  };

  const onUpdate = (listener: (record: DesktopPreviewDownloadRecord) => void): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };

  const dispose = (): void => {
    if (disposed) return;
    disposed = true;
    for (const cleanup of sessionCleanups) {
      cleanup();
    }
    sessionCleanups.clear();
    for (const active of activeDownloads.values()) {
      active.detach();
    }
    activeDownloads.clear();
    reservedPaths.clear();
    refused.length = 0;
    recentStartsByContents.clear();
    listeners.clear();
  };

  return {
    installOnSession,
    listDownloads: () => [...records.values()],
    listRefusedDownloads: () => [...refused],
    getDownload: (id) => records.get(id),
    cancelDownload,
    onUpdate,
    dispose,
  };
}
