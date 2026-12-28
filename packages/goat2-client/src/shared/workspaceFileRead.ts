import { decodeFilePreviewText, FILE_TEXT_PREVIEW_MAX_BYTES } from "./filePreview.ts";
import {
  trimEndChars,
  trimStartChars,
  trailingRunStart,
  type LinearScanMeter,
} from "./linearText.ts";

export const RAW_TAG_PATTERN = /^[a-z0-9]+(?:_[a-z0-9]+)+$/;
export const GENERIC_READ_ERROR_PREFIX = "Failed to read workspace file ";

/** The failure fields a workspace or host file read error carries, from the error itself or its cause. */
export function readWorkspaceFileErrorMeta(error: unknown): {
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
 * exposing raw failure tags (such as `path_not_file` or `deleted_on_disk`) or the generic
 * `Failed to read workspace file '...' in '...'` fallback.
 */
export function formatWorkspaceFileReadError(
  error: unknown,
  options?: { readonly readFileError?: boolean },
): string {
  const isReadFileError = options?.readFileError ?? false;
  const meta = readWorkspaceFileErrorMeta(error);
  const tag = meta.reason ?? meta.failure;

  if (tag === "remote_unsupported" || tag === "remote_outdated" || tag === "thread_not_found") {
    if (
      meta.message &&
      !RAW_TAG_PATTERN.test(meta.message) &&
      !meta.message.startsWith(GENERIC_READ_ERROR_PREFIX)
    ) {
      return meta.message;
    }
    return "This file belongs to another computer that is not currently reachable.";
  }

  if (
    meta.failure === "deleted_on_disk" ||
    tag === "deleted_on_disk" ||
    tag === "not_found" ||
    tag === "workspace_root_not_found" ||
    meta.code === "not_found"
  ) {
    return "This file does not exist on this computer.";
  }

  if (meta.failure === "binary_file" || tag === "binary_file") {
    return "This file is binary and cannot be shown as text.";
  }

  if (tag === "payload_too_large" || tag === "too_large" || meta.code === "payload_too_large") {
    return "This file is too large to display here.";
  }

  if (
    meta.failure === "workspace_path_outside_root" ||
    meta.failure === "resolved_path_outside_root" ||
    tag === "workspace_path_outside_root" ||
    tag === "resolved_path_outside_root" ||
    tag === "outside_workspace"
  ) {
    return "Access to this path is restricted.";
  }

  if (
    tag === "permission_denied" ||
    tag === "not_authorized" ||
    tag === "not_allowed" ||
    meta.code === "permission_denied"
  ) {
    return "You do not have permission to read this file.";
  }

  if (meta.failure === "unsupported_text_format" || tag === "unsupported_text_format") {
    return "This file uses a text encoding that cannot be displayed.";
  }

  if (meta.failure === "changed_on_disk" || tag === "changed_on_disk") {
    return "This file changed on disk. Refresh to reload it.";
  }

  if (
    meta.failure === "path_not_file" ||
    tag === "path_not_file" ||
    tag === "is_directory" ||
    tag === "not_a_file"
  ) {
    return "This path is a folder or special file, not a regular file.";
  }

  if (meta.operation === "realpath-workspace-root") {
    return "The workspace folder could not be accessed.";
  }

  if (isReadFileError || meta.failure === "operation_failed" || tag === "operation_failed") {
    return "This file could not be read on this computer.";
  }

  if (
    meta.message &&
    !RAW_TAG_PATTERN.test(meta.message) &&
    !meta.message.startsWith(GENERIC_READ_ERROR_PREFIX)
  ) {
    return meta.message;
  }

  return "This file could not be read on this computer.";
}

function replaceTrailingRunWithOne(path: string, char: string, meter?: LinearScanMeter): string {
  const start = trailingRunStart(path, char, meter);
  return start === path.length ? path : `${path.slice(0, start)}${char}`;
}

export function trimTrailingSlashes(path: string, meter?: LinearScanMeter): string {
  if (/^\/+$/.test(path)) return "/";
  if (/^[A-Za-z]:[\\/]+$/.test(path)) {
    // Preserve the ordered `\\+$` then `/+$` replacements, including mixed roots.
    return replaceTrailingRunWithOne(replaceTrailingRunWithOne(path, "\\", meter), "/", meter);
  }
  // One backward pass replaces the unanchored trailing-separator regex.
  return trimEndChars(path, "/\\");
}

/** Returns true when a path starts with a POSIX root, Windows drive root, or UNC prefix. */
export function isAbsoluteWorkspacePath(path: string): boolean {
  return path.startsWith("/") || path.startsWith("\\") || /^[A-Za-z]:[\\/]/.test(path);
}

/** Joins a tree base directory (relative or absolute host path) with a child directory path. */
export function joinWorkspaceDirectoryPath(baseDir: string, childDir: string): string {
  const cleanBase = trimTrailingSlashes(baseDir.trim());
  // Each edge is visited once, replacing the anchored separator-run regexes.
  const cleanChild = trimEndChars(trimStartChars(childDir, "/\\"), "/\\");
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

/** Limit streamed reads and decode only the preview prefix of already-buffered responses. */
export async function readFilePreviewResponse(
  response: {
    readonly ok: boolean;
    readonly arrayBuffer?: () => Promise<ArrayBuffer>;
    readonly body?: {
      cancel(): Promise<void>;
      getReader(): {
        read(): Promise<
          { done: true; value?: Uint8Array | undefined } | { done?: false; value: Uint8Array }
        >;
        cancel(): Promise<void>;
      };
    } | null | undefined;
  },
  signal: {
    readonly aborted: boolean;
    addEventListener(type: "abort", listener: () => void, options: { once: boolean }): void;
    removeEventListener(type: "abort", listener: () => void): void;
  },
) {
  if (!response.ok) {
    // A streamed error body holds the connection open until GC otherwise.
    void response.body?.cancel().catch(() => undefined);
    throw new Error("The file could not be loaded. Reconnect and try again.");
  }
  if (signal.aborted) throw new Error("Preview cancelled.");
  const limit = FILE_TEXT_PREVIEW_MAX_BYTES + 1;
  const reader = response.body?.getReader();
  if (!reader) {
    // React Native's whatwg-fetch buffers Pen GETs without exposing a body stream.
    // Ranged responses may end inside a UTF-8 sequence, so keep the bytes until preview decoding.
    if (!response.arrayBuffer) {
      throw new Error("Streaming file previews are unavailable in this runtime.");
    }
    const buffer = await response.arrayBuffer();
    if (signal.aborted) throw new Error("Preview cancelled.");
    return decodeFilePreviewText(new Uint8Array(buffer, 0, Math.min(buffer.byteLength, limit)));
  }
  const cancel = () => {
    void reader.cancel().catch(() => undefined);
  };
  signal.addEventListener("abort", cancel, { once: true });
  const chunks: Uint8Array[] = [];
  let length = 0;
  try {
    while (length < limit) {
      if (signal.aborted) throw new Error("Preview cancelled.");
      const next = await reader.read();
      if (next.done) break;
      const chunk = next.value.subarray(0, limit - length);
      chunks.push(chunk);
      length += chunk.length;
    }
  } finally {
    signal.removeEventListener("abort", cancel);
    await reader.cancel();
  }
  if (signal.aborted) throw new Error("Preview cancelled.");
  const bytes = new Uint8Array(length);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.length;
  }
  return decodeFilePreviewText(bytes);
}
