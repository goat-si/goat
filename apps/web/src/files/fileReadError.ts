import { GENERIC_READ_ERROR_PREFIX, RAW_TAG_PATTERN, readWorkspaceFileErrorMeta } from "@goat2/client/workspace-file-read";
import { ProjectReadFileError } from "@goat2/contracts";
import { webT } from "../i18n/index.ts";
import { localizeHostError } from "../i18n/hostErrors.ts";

/**
 * Formats any workspace or host file-read failure into a clear user-facing sentence without ever
 * exposing raw failure tags or the generic `Failed to read workspace file '...' in '...'` fallback.
 */
export function formatWorkspaceFileReadError(error: unknown): string {
  const isReadFileError = error instanceof ProjectReadFileError;
  const meta = readWorkspaceFileErrorMeta(error);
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
