// Pure platform-neutral composer attachment deduplication, local/temp/remote drop path routing,
// and context budget classification shared across Web, Desktop, and Mobile.

export const COMPOSER_CONTEXT_WARNING_PERCENT = 80;
export const COMPOSER_CONTEXT_DANGER_PERCENT = 90;
export const COMPOSER_DEFAULT_MAX_INPUT_CHARS = 120_000;
export const COMPOSER_DEFAULT_NEAR_LIMIT_CHARS = 96_000;

/**
 * Fast synchronous 53-bit non-cryptographic hash for strings (works over plain HTTP without WebCrypto).
 */
export function cyrb53(text: string, seed = 0): string {
  let h1 = 0xdeadbeef ^ seed;
  let h2 = 0x41c6ce57 ^ seed;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507);
  h1 ^= Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507);
  h2 ^= Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  const combined = 4294967296 * (2097151 & h2) + (h1 >>> 0);
  return combined.toString(36);
}

/** Fast synchronous 53-bit hash for raw byte buffers. */
export function cyrb53Bytes(bytes: Uint8Array, seed = 0): string {
  let h1 = 0xdeadbeef ^ seed;
  let h2 = 0x41c6ce57 ^ seed;
  for (let i = 0; i < bytes.length; i += 1) {
    const b = bytes[i] ?? 0;
    h1 = Math.imul(h1 ^ b, 2654435761);
    h2 = Math.imul(h2 ^ b, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507);
  h1 ^= Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507);
  h2 ^= Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  const combined = 4294967296 * (2097151 & h2) + (h1 >>> 0);
  return combined.toString(36);
}

export interface ComposerAttachmentFingerprint {
  readonly type: "image" | "file";
  readonly name: string;
  readonly mimeType: string;
  readonly sizeBytes: number;
  readonly lastModified?: number | undefined;
  readonly contentHash?: string | undefined;
  readonly fileUri?: string | undefined;
  readonly dataUrl?: string | undefined;
  readonly uploadedAttachmentId?: string | undefined;
  readonly uploadEnvironmentId?: string | undefined;
}

/**
 * Produces normalized deduplication keys for an attachment across Web and Mobile.
 * Multiple keys may be emitted (e.g., uploaded ID + file URI + content hash) so any matching identity dedups.
 */
export function composerAttachmentDedupKeys(item: ComposerAttachmentFingerprint): string[] {
  const keys: string[] = [];
  if (item.contentHash && item.contentHash.length > 0) {
    keys.push(`hash:${item.type}:${item.sizeBytes}:${item.contentHash}`);
  }
  if (item.fileUri && item.fileUri.length > 0) {
    keys.push(`uri:${item.fileUri}`);
  }
  if (
    item.uploadedAttachmentId &&
    item.uploadedAttachmentId.length > 0 &&
    item.uploadEnvironmentId &&
    item.uploadEnvironmentId.length > 0
  ) {
    keys.push(`uploaded:${item.uploadEnvironmentId}:${item.uploadedAttachmentId}`);
  }
  if (item.type === "image" && item.dataUrl && item.dataUrl.length > 0) {
    keys.push(
      `dataurl:${item.name}\0${item.mimeType.toLowerCase()}\0${item.sizeBytes}\0${cyrb53(item.dataUrl)}`,
    );
  }
  // Metadata stands in for content identity only when no content hash is known: a file with a hash is never
  // dropped because another file shares its name, type, size and modification time.
  if (
    !item.contentHash &&
    typeof item.lastModified === "number" &&
    Number.isFinite(item.lastModified) &&
    item.lastModified > 0
  ) {
    keys.push(
      `meta:${item.type}\0${item.name}\0${item.mimeType.toLowerCase()}\0${item.sizeBytes}\0${item.lastModified}`,
    );
  }
  return keys;
}

/**
 * Deduplicates an incoming attachment batch against existing staged items and within the incoming batch itself.
 */
export function deduplicateAttachmentBatch<T, E = T>(
  existing: ReadonlyArray<E>,
  incoming: ReadonlyArray<T>,
  getIncomingKeys: (item: T) => ReadonlyArray<string>,
  getExistingKeys: (item: E) => ReadonlyArray<string> = getIncomingKeys as unknown as (
    item: E,
  ) => ReadonlyArray<string>,
): { readonly accepted: T[]; readonly duplicates: T[] } {
  const seen = new Set<string>();
  for (const item of existing) {
    for (const key of getExistingKeys(item)) {
      if (key.length > 0) seen.add(key);
    }
  }
  const accepted: T[] = [];
  const duplicates: T[] = [];
  for (const item of incoming) {
    const keys = getIncomingKeys(item).filter((key) => key.length > 0);
    if (keys.length > 0 && keys.some((key) => seen.has(key))) {
      duplicates.push(item);
      continue;
    }
    for (const key of keys) seen.add(key);
    accepted.push(item);
  }
  return { accepted, duplicates };
}

const MACOS_DRAG_TEMP_RE =
  /(?:^|\/)(?:private\/)?var\/folders\/[^/]+\/[^/]+\/T\/TemporaryItems(?:\/|$)|(?:^|\/)TemporaryItems\/NSIRD_/i;

/**
 * Returns true for macOS ephemeral drag-and-drop temp directories (e.g. Preview/Safari/Mail NSIRD_* items).
 * Detached subprocesses often fail to read these TCC-scoped temp files with EPERM, so they must be copied/uploaded.
 */
export function isMacOsEphemeralDragTempPath(filePath: string): boolean {
  if (filePath.length === 0) return false;
  const normalized = filePath.replaceAll("\\", "/");
  return MACOS_DRAG_TEMP_RE.test(normalized);
}

/**
 * True when every clipboard line is an absolute local ephemeral path or file URL. With `fileNames`,
 * each path must also name one of those files (the pasted files the paths stand for).
 */
export function isOnlyMacOsEphemeralTempPaths(text: string, fileNames?: ReadonlyArray<string>): boolean {
  if (!text.trim()) return false;
  const names = fileNames === undefined ? null : new Set(fileNames);
  return text.trim().split(/\r?\n/).every((line) => {
    let path = line.trim();
    if (/^file:/i.test(path)) {
      try {
        if (!/^file:\/\/\//i.test(path) || /[?#]/.test(path)) return false;
        path = decodeURIComponent(path.slice(7));
      } catch {
        return false;
      }
    }
    if (names !== null && !names.has(path.slice(path.lastIndexOf("/") + 1))) return false;
    return path.startsWith("/") && !path.startsWith("//") &&
      normalizeSafeAbsolutePath(path) !== null &&
      /\/TemporaryItems\/NSIRD_[^/]+(?:\/|$)/i.test(path) && isMacOsEphemeralDragTempPath(path);
  });
}

/** Returns true for Windows UNC (`\\host\share`) or POSIX SMB (`//host/share`) network paths. */
export function isUncOrNetworkPath(filePath: string): boolean {
  const trimmed = filePath.trim();
  return trimmed.startsWith("\\\\") || trimmed.startsWith("//");
}

const CONTROL_CHAR_RE = /[\u0000-\u001f\u007f]/;
const WINDOWS_DRIVE_ABS_RE = /^[A-Za-z]:\//;

function normalizeSafeAbsolutePath(rawPath: string): string | null {
  const trimmed = rawPath.trim();
  if (trimmed.length === 0 || CONTROL_CHAR_RE.test(trimmed) || trimmed.startsWith("~")) return null;
  if (isUncOrNetworkPath(trimmed)) return null;
  const replaced = trimmed.replaceAll("\\", "/");
  const isWindows = WINDOWS_DRIVE_ABS_RE.test(replaced);
  if (!isWindows && !replaced.startsWith("/")) return null;
  const rootPrefix = isWindows ? `${replaced.slice(0, 2).toLowerCase()}/` : "/";
  const remainder = replaced.slice(rootPrefix.length);
  const segments: string[] = [];
  for (const segment of remainder.split("/")) {
    if (segment.length === 0) continue;
    // Reject dot/traversal segments rather than collapsing them silently.
    if (segment === "." || (/^[. ]+$/.test(segment) && (segment.match(/\./g)?.length ?? 0) >= 2)) {
      return null;
    }
    segments.push(segment);
  }
  return segments.length === 0 ? rootPrefix : `${rootPrefix}${segments.join("/")}`;
}

export type LocalDropPathDecision =
  | { readonly kind: "workspace_reference"; readonly relativePath: string; readonly reason: "workspace_file" | "local_folder" }
  | { readonly kind: "copy_upload"; readonly reason: "ephemeral_drag_temp" | "network_path" | "media_attachment" | "outside_workspace" | "missing_path" }
  | { readonly kind: "remote_draft_upload"; readonly reason: "remote_thread" }
  | { readonly kind: "blocked_ephemeral_folder"; readonly reason: "ephemeral_drag_temp" }
  | { readonly kind: "blocked_remote_folder"; readonly reason: "remote_folder_unsupported" };

/**
 * Classifies a dropped file or folder path into zero-copy workspace reference vs copy-upload vs remote draft upload.
 */
export function classifyLocalDropPath(input: {
  readonly filePath: string | null;
  readonly workspaceCwd: string | null;
  readonly isRemoteThread: boolean;
  readonly isDirectory?: boolean | undefined;
  readonly isMedia?: boolean | undefined;
}): LocalDropPathDecision {
  if (input.isDirectory) {
    if (input.isRemoteThread) {
      return { kind: "blocked_remote_folder", reason: "remote_folder_unsupported" };
    }
    if (!input.filePath || input.filePath.trim().length === 0) {
      return { kind: "copy_upload", reason: "missing_path" };
    }
    if (isMacOsEphemeralDragTempPath(input.filePath)) {
      return { kind: "blocked_ephemeral_folder", reason: "ephemeral_drag_temp" };
    }
    if (isUncOrNetworkPath(input.filePath)) {
      return { kind: "copy_upload", reason: "network_path" };
    }
    const normalizedFolder = normalizeSafeAbsolutePath(input.filePath);
    if (normalizedFolder === null) {
      return { kind: "copy_upload", reason: "missing_path" };
    }
    return { kind: "workspace_reference", relativePath: input.filePath.trim(), reason: "local_folder" };
  }

  if (input.isRemoteThread) {
    return { kind: "remote_draft_upload", reason: "remote_thread" };
  }
  if (!input.filePath || input.filePath.trim().length === 0) {
    return { kind: "copy_upload", reason: "missing_path" };
  }
  if (isMacOsEphemeralDragTempPath(input.filePath)) {
    return { kind: "copy_upload", reason: "ephemeral_drag_temp" };
  }
  if (isUncOrNetworkPath(input.filePath)) {
    return { kind: "copy_upload", reason: "network_path" };
  }
  if (input.isMedia) {
    return { kind: "copy_upload", reason: "media_attachment" };
  }
  if (!input.workspaceCwd || input.workspaceCwd.trim().length === 0) {
    return { kind: "copy_upload", reason: "outside_workspace" };
  }

  const normalizedFile = normalizeSafeAbsolutePath(input.filePath);
  const normalizedWorkspace = normalizeSafeAbsolutePath(input.workspaceCwd);
  if (normalizedFile === null || normalizedWorkspace === null) {
    return { kind: "copy_upload", reason: "outside_workspace" };
  }
  const prefix = normalizedWorkspace.endsWith("/") ? normalizedWorkspace : `${normalizedWorkspace}/`;
  if (!normalizedFile.startsWith(prefix)) {
    return { kind: "copy_upload", reason: "outside_workspace" };
  }
  const relativePath = normalizedFile.slice(prefix.length);
  if (relativePath.length === 0) {
    return { kind: "copy_upload", reason: "outside_workspace" };
  }
  return { kind: "workspace_reference", relativePath, reason: "workspace_file" };
}

export type ComposerContextBudgetTier = "normal" | "warning" | "danger";

export interface ComposerContextBudgetSummary {
  readonly tier: ComposerContextBudgetTier;
  readonly usedPercentage: number | null;
  readonly draftChars: number;
  readonly maxInputChars: number;
  readonly draftNearLimit: boolean;
  readonly draftOverLimit: boolean;
  readonly pastedTextBytes: number;
  readonly estimatedPastedTokens: number;
  readonly attachmentBytes: number;
  readonly totalPayloadBytes: number;
  readonly attachmentCount: number;
}

/**
 * Computes 3-tier context ring status (<80% normal, 80-89% warning, >=90% danger) plus draft/attachment payload hints.
 */
export function summarizeComposerContextBudget(input: {
  readonly usedTokens?: number | null | undefined;
  readonly maxTokens?: number | null | undefined;
  readonly draftChars?: number | undefined;
  readonly pastedTextBytes?: number | undefined;
  readonly attachmentBytes?: number | undefined;
  readonly attachmentCount?: number | undefined;
  readonly maxInputChars?: number | undefined;
  readonly nearLimitChars?: number | undefined;
}): ComposerContextBudgetSummary {
  const usedTokens =
    typeof input.usedTokens === "number" && Number.isFinite(input.usedTokens) && input.usedTokens >= 0
      ? input.usedTokens
      : null;
  const maxTokens =
    typeof input.maxTokens === "number" && Number.isFinite(input.maxTokens) && input.maxTokens > 0
      ? input.maxTokens
      : null;
  const usedPercentage =
    usedTokens !== null && maxTokens !== null
      ? Math.min(100, Math.max(0, (usedTokens / maxTokens) * 100))
      : null;
  const tier: ComposerContextBudgetTier =
    usedPercentage !== null && usedPercentage >= COMPOSER_CONTEXT_DANGER_PERCENT
      ? "danger"
      : usedPercentage !== null && usedPercentage >= COMPOSER_CONTEXT_WARNING_PERCENT
        ? "warning"
        : "normal";

  const maxInputChars = input.maxInputChars ?? COMPOSER_DEFAULT_MAX_INPUT_CHARS;
  const nearLimitChars = input.nearLimitChars ?? COMPOSER_DEFAULT_NEAR_LIMIT_CHARS;
  const draftChars = Math.max(0, Math.floor(input.draftChars ?? 0));
  const pastedTextBytes = Math.max(0, Math.floor(input.pastedTextBytes ?? 0));
  const attachmentBytes = Math.max(0, Math.floor(input.attachmentBytes ?? 0));
  const attachmentCount = Math.max(0, Math.floor(input.attachmentCount ?? 0));
  const estimatedPastedTokens = pastedTextBytes <= 0 ? 0 : Math.max(1, Math.ceil(pastedTextBytes / 4));

  return {
    tier,
    usedPercentage,
    draftChars,
    maxInputChars,
    draftNearLimit: draftChars >= nearLimitChars,
    draftOverLimit: draftChars > maxInputChars,
    pastedTextBytes,
    estimatedPastedTokens,
    attachmentBytes,
    totalPayloadBytes: pastedTextBytes + attachmentBytes,
    attachmentCount,
  };
}
