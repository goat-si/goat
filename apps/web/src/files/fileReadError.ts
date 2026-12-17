import { ProjectReadFileError } from "@goat2/contracts";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";

const RAW_TAG_PATTERN = /^[a-z0-9]+(?:_[a-z0-9]+)+$/;
const GENERIC_READ_ERROR_PREFIX = "Failed to read workspace file ";

function readErrorMeta(error: unknown): {
  readonly failure?: string | undefined;
  readonly operation?: string | undefined;
  readonly code?: string | undefined;
  readonly reason?: string | undefined;
  readonly message?: string | undefined;
} {
  if (typeof error === "string") {
    const trimmed = error.trim();
    return RAW_TAG_PATTERN.test(trimmed) ? { reason: trimmed } : { message: trimmed };
  }
  if (error === null || typeof error !== "object") {
    return {};
  }
  const record = error as Record<string, unknown>;
  const cause =
    record["cause"] !== null && typeof record["cause"] === "object"
      ? (record["cause"] as Record<string, unknown>)
      : undefined;
  const pickString = (obj: Record<string, unknown> | undefined, key: string): string | undefined =>
    typeof obj?.[key] === "string" && (obj[key] as string).trim().length > 0
      ? (obj[key] as string).trim()
      : undefined;
  return {
    failure: pickString(record, "failure"),
    operation: pickString(record, "operation"),
    code: pickString(cause, "code") ?? pickString(record, "code"),
    reason: pickString(cause, "reason") ?? pickString(record, "reason"),
    message: pickString(cause, "message") ?? pickString(record, "message"),
  };
}

/**
 * Formats any workspace or host file-read failure into a clear user-facing sentence without ever
 * exposing raw failure tags or the generic `Failed to read workspace file '...' in '...'` fallback.
 */
export function formatWorkspaceFileReadError(error: unknown): string {
  const isReadFileError = error instanceof ProjectReadFileError;
  const meta = readErrorMeta(error);
  const tag = meta.reason ?? meta.failure;

  if (tag === "remote_unsupported" || tag === "remote_outdated" || tag === "thread_not_found") {
    if (
      meta.message &&
      !RAW_TAG_PATTERN.test(meta.message) &&
      !meta.message.startsWith(GENERIC_READ_ERROR_PREFIX)
    ) {
      return localizeHostError(meta.message);
    }
    return webT("files.readError.remoteUnreachable");
  }

  if (
    meta.failure === "deleted_on_disk" ||
    tag === "deleted_on_disk" ||
    tag === "not_found" ||
    tag === "workspace_root_not_found" ||
    meta.code === "not_found"
  ) {
    return webT("files.readError.notFound");
  }

  if (meta.failure === "binary_file" || tag === "binary_file") {
    return webT("files.readError.binary");
  }

  if (tag === "payload_too_large" || tag === "too_large" || meta.code === "payload_too_large") {
    return webT("files.readError.tooLarge");
  }

  if (tag === "unsupported_media") {
    return webT("files.readError.unsupportedMedia");
  }

  if (tag === "sensitive_path_blocked") {
    return webT("files.readError.sensitive");
  }

  if (
    meta.failure === "workspace_path_outside_root" ||
    meta.failure === "resolved_path_outside_root" ||
    tag === "workspace_path_outside_root" ||
    tag === "resolved_path_outside_root" ||
    tag === "outside_workspace"
  ) {
    return webT("files.readError.restricted");
  }

  if (
    tag === "permission_denied" ||
    tag === "not_authorized" ||
    tag === "not_allowed" ||
    meta.code === "permission_denied"
  ) {
    return webT("files.readError.permissionDenied");
  }

  if (meta.failure === "unsupported_text_format" || tag === "unsupported_text_format") {
    return webT("files.readError.encoding");
  }

  if (meta.failure === "changed_on_disk" || tag === "changed_on_disk") {
    return webT("files.readError.changedOnDisk");
  }

  if (
    meta.failure === "path_not_file" ||
    tag === "path_not_file" ||
    tag === "is_directory" ||
    tag === "not_a_file"
  ) {
    return webT("files.readError.notRegularFile");
  }

  if (meta.operation === "realpath-workspace-root") {
    return webT("files.readError.workspaceAccess");
  }

  if (isReadFileError || meta.failure === "operation_failed" || tag === "operation_failed") {
    return webT("files.readError.generic");
  }

  if (
    meta.message &&
    !RAW_TAG_PATTERN.test(meta.message) &&
    !meta.message.startsWith(GENERIC_READ_ERROR_PREFIX)
  ) {
    return localizeHostError(meta.message);
  }

  return webT("files.readError.generic");
}

function trimTrailingSlashes(path: string): string {
  if (/^\/+$/.test(path)) return "/";
  if (/^[A-Za-z]:[\\/]+$/.test(path)) {
    return path.replace(/\\+$/, "\\").replace(/\/+$/, "/");
  }
  return path.replace(/[\\/]+$/, "");
}

/** Returns true when a path starts with a POSIX root, Windows drive root, or UNC prefix. */
export function isAbsoluteWorkspacePath(path: string): boolean {
  return path.startsWith("/") || path.startsWith("\\") || /^[A-Za-z]:[\\/]/.test(path);
}

/** Joins a tree base directory (relative or absolute host path) with a child directory path. */
export function joinWorkspaceDirectoryPath(baseDir: string, childDir: string): string {
  const cleanBase = trimTrailingSlashes(baseDir.trim());
  const cleanChild = childDir.replace(/^[/\\]+/, "").replace(/[/\\]+$/, "");
  if (cleanBase.length === 0) return cleanChild;
  if (cleanChild.length === 0) return cleanBase;
  const separator = cleanBase.includes("\\") && !cleanBase.includes("/") ? "\\" : "/";
  const normalizedChild =
    separator === "\\" ? cleanChild.replaceAll("/", "\\") : cleanChild.replaceAll("\\", "/");
  return cleanBase.endsWith(separator)
    ? `${cleanBase}${normalizedChild}`
    : `${cleanBase}${separator}${normalizedChild}`;
}

/** Strips a base directory prefix from a returned entry path so tree views see folder-relative paths. */
export function stripWorkspaceDirectoryPrefix(entryPath: string, baseDir: string): string {
  const cleanBase = trimTrailingSlashes(baseDir.trim()).replaceAll("\\", "/");
  if (cleanBase.length === 0) return entryPath;
  const normalizedEntry = entryPath.replaceAll("\\", "/");
  const prefix = cleanBase.endsWith("/") ? cleanBase : `${cleanBase}/`;
  const isWindowsDrive = /^[A-Za-z]:\//.test(cleanBase);
  const matches = isWindowsDrive
    ? normalizedEntry.toLowerCase().startsWith(prefix.toLowerCase())
    : normalizedEntry.startsWith(prefix);
  return matches ? normalizedEntry.slice(prefix.length) : entryPath;
}
