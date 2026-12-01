/**
 * Attachment validation, filename sanitization, and download-URL SSRF guard for Slack files.
 *
 * Enforces per-file size limits, batch count and total size caps, MIME allowlist + dangerous
 * payload blocklist, and strict HTTPS Slack host allowlisting so bot tokens are never sent
 * to untrusted hosts.
 */
import type {
  SlackFileObject,
  SlackRejectedAttachment,
  SlackSanitizedAttachment,
} from "./types.ts";

export const DEFAULT_MAX_ATTACHMENT_BYTES = 25 * 1024 * 1024;
export const DEFAULT_MAX_ATTACHMENTS_PER_MESSAGE = 10;
export const DEFAULT_MAX_TOTAL_ATTACHMENT_BYTES = 50 * 1024 * 1024;
export const MAX_SANITIZED_FILENAME_LENGTH = 180;

export interface SlackAttachmentPolicy {
  readonly maxBytesPerFile?: number;
  readonly maxAttachmentsPerMessage?: number;
  readonly maxTotalBytes?: number;
  readonly extraAllowedMimeTypes?: ReadonlySet<string>;
}

const ALLOWED_MIME_TYPES: ReadonlySet<string> = new Set([
  // Images (SVG intentionally excluded: scriptable XML payload)
  "image/png",
  "image/jpeg",
  "image/jpg",
  "image/gif",
  "image/webp",
  "image/bmp",
  "image/tiff",
  "image/avif",
  // Text, docs, structured data, and common source/log files
  "text/plain",
  "text/markdown",
  "text/x-markdown",
  "text/csv",
  "text/tab-separated-values",
  "text/yaml",
  "text/x-yaml",
  "text/css",
  "text/x-log",
  "text/x-diff",
  "text/x-patch",
  "text/x-python",
  "text/x-rust",
  "text/x-typescript",
  "text/x-go",
  "text/x-c",
  "text/x-c++",
  "text/x-java-source",
  "text/x-sql",
  "application/json",
  "application/pdf",
  "application/yaml",
  "application/x-yaml",
  "application/toml",
  "application/x-toml",
  "application/sql",
]);

const BLOCKED_MIME_TYPES: ReadonlySet<string> = new Set([
  "application/x-msdownload",
  "application/x-msdos-program",
  "application/x-dosexec",
  "application/vnd.microsoft.portable-executable",
  "application/x-executable",
  "application/x-mach-binary",
  "application/x-elf",
  "application/x-apple-diskimage",
  "application/x-msi",
  "application/x-sh",
  "application/x-shellscript",
  "application/x-csh",
  "application/x-bat",
  "application/x-powershell",
  "text/x-shellscript",
  "text/html",
  "application/xhtml+xml",
  "image/svg+xml",
  "text/javascript",
  "application/javascript",
  "application/ecmascript",
  "application/java-archive",
  "application/x-java-archive",
  "application/hta",
  "application/x-ms-shortcut",
  "application/x-iso9660-image",
  "application/vnd.ms-cab-compressed",
]);

const BLOCKED_EXTENSIONS: ReadonlySet<string> = new Set([
  ".exe",
  ".dll",
  ".com",
  ".scr",
  ".pif",
  ".dmg",
  ".pkg",
  ".mpkg",
  ".app",
  ".sh",
  ".bash",
  ".zsh",
  ".csh",
  ".ksh",
  ".bat",
  ".cmd",
  ".ps1",
  ".psm1",
  ".msi",
  ".msp",
  ".vbs",
  ".vbe",
  ".wsf",
  ".wsh",
  ".hta",
  ".jar",
  ".war",
  ".ear",
  ".html",
  ".htm",
  ".xhtml",
  ".svg",
  ".svgz",
  ".lnk",
  ".iso",
  ".cab",
  ".deb",
  ".rpm",
  ".apk",
  ".ipa",
  ".elf",
  ".so",
  ".dylib",
  ".sys",
  ".drv",
  ".reg",
]);

/** Safe plain-text / source extensions allowed when Slack reports `application/octet-stream`. */
const SAFE_TEXT_FALLBACK_EXTENSIONS: ReadonlySet<string> = new Set([
  ".txt",
  ".md",
  ".markdown",
  ".json",
  ".csv",
  ".tsv",
  ".log",
  ".yaml",
  ".yml",
  ".toml",
  ".ini",
  ".conf",
  ".diff",
  ".patch",
  ".ts",
  ".tsx",
  ".py",
  ".rs",
  ".go",
  ".java",
  ".c",
  ".h",
  ".cpp",
  ".hpp",
  ".sql",
  ".css",
  ".scss",
  ".rb",
]);

const VALID_DNS_HOSTNAME =
  /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*$/;
// eslint-disable-next-line no-control-regex -- Intentional removal of ASCII control bytes from untrusted filenames.
const CONTROL_CHARS_PATTERN = /[\u0000-\u001f\u007f]/g;
const BIDI_CONTROL_CHARS_PATTERN = /[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/g;

function normalizeMimeType(raw: string | undefined): string {
  if (typeof raw !== "string") return "";
  const semi = raw.indexOf(";");
  const base = semi >= 0 ? raw.slice(0, semi) : raw;
  return base.trim().toLowerCase();
}

function extractExtension(filename: string): string {
  const dot = filename.lastIndexOf(".");
  if (dot <= 0 || dot === filename.length - 1) return "";
  return filename.slice(dot).toLowerCase();
}

function normalizeFiletype(filetype: string | undefined): string {
  if (typeof filetype !== "string") return "";
  const cleaned = filetype.trim().toLowerCase().replace(/^\.+/, "");
  return cleaned.length > 0 ? `.${cleaned}` : "";
}

/**
 * Verifies a Slack attachment download URL belongs strictly to HTTPS Slack file hosts
 * (`files.slack.com`, `*.slack.com`, `*.slack-files.com`), with no embedded credentials,
 * non-HTTPS scheme, or non-443 port.
 */
export function isAllowedSlackDownloadUrl(rawUrl: string): boolean {
  if (typeof rawUrl !== "string" || rawUrl.trim().length === 0) return false;
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    return false;
  }
  if (parsed.protocol !== "https:") return false;
  if (parsed.username !== "" || parsed.password !== "") return false;
  if (parsed.port !== "" && parsed.port !== "443") return false;
  const host = parsed.hostname.toLowerCase();
  if (!VALID_DNS_HOSTNAME.test(host)) return false;
  if (host === "files.slack.com") return true;
  if (host.endsWith(".slack.com") && host.length > ".slack.com".length) return true;
  if (host.endsWith(".slack-files.com") && host.length > ".slack-files.com".length) return true;
  return false;
}

/**
 * Strips path traversal (`../`, `..\`), directory components, trailing dots, and ASCII/bidi
 * control characters from a Slack filename, bounding total length while preserving a short
 * file extension.
 */
export function sanitizeSlackFilename(rawName: string | undefined, fallbackId?: string): string {
  const cleanedRaw = (rawName ?? "")
    .replace(CONTROL_CHARS_PATTERN, "")
    .replace(BIDI_CONTROL_CHARS_PATTERN, "")
    .trim();
  const normalizedSlashes = cleanedRaw.replaceAll("\\", "/");
  const segments = normalizedSlashes
    .split("/")
    .map((segment) => segment.trim())
    .filter((segment) => segment.length > 0 && !/^\.+$/.test(segment));
  let base = segments.at(-1) ?? "";
  // Strip leading/trailing dots first so trailing dots cannot disguise blocked extensions (e.g. `foo.exe..`).
  base = base
    .replace(/^\.+/, "")
    .replace(/[\s.]+$/, "")
    .replace(/\.{2,}/g, "_")
    .replace(/^\.+/, "")
    .replace(/[\s.]+$/, "")
    .trim();
  if (base.length === 0) {
    const safeId = (fallbackId ?? "").replace(/[^A-Za-z0-9_-]/g, "").slice(0, 32);
    return safeId.length > 0 ? `attachment-${safeId}` : "attachment";
  }
  if (base.length <= MAX_SANITIZED_FILENAME_LENGTH) {
    return base;
  }
  const ext = extractExtension(base);
  if (ext.length > 0 && ext.length <= 16) {
    const stemLimit = MAX_SANITIZED_FILENAME_LENGTH - ext.length;
    const stem = base.slice(0, Math.max(1, stemLimit)).replace(/[\s.]+$/, "") || "file";
    return `${stem}${ext}`;
  }
  const truncated = base.slice(0, MAX_SANITIZED_FILENAME_LENGTH).replace(/[\s.]+$/, "");
  if (truncated.length > 0) return truncated;
  const safeId = (fallbackId ?? "").replace(/[^A-Za-z0-9_-]/g, "").slice(0, 32);
  return safeId.length > 0 ? `attachment-${safeId}` : "attachment";
}

export type SlackAttachmentValidationResult =
  | { readonly ok: true; readonly attachment: SlackSanitizedAttachment }
  | { readonly ok: false; readonly rejected: SlackRejectedAttachment };

export function validateSlackAttachment(
  file: SlackFileObject,
  policy: SlackAttachmentPolicy = {},
): SlackAttachmentValidationResult {
  const maxBytesPerFile = policy.maxBytesPerFile ?? DEFAULT_MAX_ATTACHMENT_BYTES;
  const filename = sanitizeSlackFilename(file.name ?? file.title, file.id);
  const reject = (
    reason: SlackRejectedAttachment["reason"],
    detail: string,
  ): SlackAttachmentValidationResult => ({
    ok: false,
    rejected: { id: file.id, filename, reason, detail },
  });

  const downloadUrl = file.url_private_download ?? file.url_private ?? "";
  if (!isAllowedSlackDownloadUrl(downloadUrl)) {
    return reject("disallowed_url", "Attachment URL is not an allowed HTTPS Slack file host");
  }

  if (typeof file.size !== "number" || !Number.isFinite(file.size) || file.size < 0) {
    return reject("invalid_size", "Attachment size is missing or invalid");
  }
  if (file.size > maxBytesPerFile) {
    return reject(
      "size_exceeded",
      `Attachment size ${file.size} exceeds per-file limit ${maxBytesPerFile}`,
    );
  }

  const mimeType = normalizeMimeType(file.mimetype);
  const ext = extractExtension(filename);
  const filetypeExt = normalizeFiletype(file.filetype);

  if (
    BLOCKED_MIME_TYPES.has(mimeType) ||
    (ext.length > 0 && BLOCKED_EXTENSIONS.has(ext)) ||
    (filetypeExt.length > 0 && BLOCKED_EXTENSIONS.has(filetypeExt))
  ) {
    return reject(
      "blocked_type",
      `Blocked attachment type (mime=${mimeType || "unknown"}, ext=${ext || filetypeExt || "none"})`,
    );
  }

  const explicitlyAllowed =
    ALLOWED_MIME_TYPES.has(mimeType) ||
    (policy.extraAllowedMimeTypes !== undefined && policy.extraAllowedMimeTypes.has(mimeType));
  const safeOctetFallback =
    (mimeType === "" || mimeType === "application/octet-stream") &&
    ((ext.length > 0 && SAFE_TEXT_FALLBACK_EXTENSIONS.has(ext)) ||
      (filetypeExt.length > 0 && SAFE_TEXT_FALLBACK_EXTENSIONS.has(filetypeExt)));

  if (!explicitlyAllowed && !safeOctetFallback) {
    return reject("disallowed_mime", `MIME type "${mimeType || "unknown"}" is not allowed`);
  }

  const effectiveMime = explicitlyAllowed ? mimeType : "text/plain";
  const sanitizedTitle =
    typeof file.title === "string" && file.title.trim().length > 0
      ? sanitizeSlackFilename(file.title, file.id)
      : undefined;

  return {
    ok: true,
    attachment: {
      id: file.id,
      filename,
      mimeType: effectiveMime,
      sizeBytes: file.size,
      downloadUrl,
      ...(sanitizedTitle !== undefined ? { title: sanitizedTitle } : {}),
    },
  };
}

export interface SlackAttachmentFilterResult {
  readonly accepted: ReadonlyArray<SlackSanitizedAttachment>;
  readonly rejected: ReadonlyArray<SlackRejectedAttachment>;
  readonly totalAcceptedBytes: number;
}

/**
 * Validates a message's Slack file attachments under per-file size, MIME/extension,
 * host SSRF, per-message count, and total batch byte limits.
 */
export function filterSlackAttachments(
  files: ReadonlyArray<SlackFileObject> | undefined,
  policy: SlackAttachmentPolicy = {},
): SlackAttachmentFilterResult {
  if (!files || files.length === 0) {
    return { accepted: [], rejected: [], totalAcceptedBytes: 0 };
  }
  const maxCount = policy.maxAttachmentsPerMessage ?? DEFAULT_MAX_ATTACHMENTS_PER_MESSAGE;
  const maxTotalBytes = policy.maxTotalBytes ?? DEFAULT_MAX_TOTAL_ATTACHMENT_BYTES;

  const accepted: SlackSanitizedAttachment[] = [];
  const rejected: SlackRejectedAttachment[] = [];
  let totalAcceptedBytes = 0;

  for (const file of files) {
    if (accepted.length >= maxCount) {
      rejected.push({
        id: file.id,
        filename: sanitizeSlackFilename(file.name ?? file.title, file.id),
        reason: "count_exceeded",
        detail: `Exceeds maximum ${maxCount} attachments per message`,
      });
      continue;
    }

    const result = validateSlackAttachment(file, policy);
    if (!result.ok) {
      rejected.push(result.rejected);
      continue;
    }

    if (totalAcceptedBytes + result.attachment.sizeBytes > maxTotalBytes) {
      rejected.push({
        id: file.id,
        filename: result.attachment.filename,
        reason: "total_size_exceeded",
        detail: `Cumulative attachment size exceeds batch limit ${maxTotalBytes}`,
      });
      continue;
    }

    accepted.push(result.attachment);
    totalAcceptedBytes += result.attachment.sizeBytes;
  }

  return { accepted, rejected, totalAcceptedBytes };
}
