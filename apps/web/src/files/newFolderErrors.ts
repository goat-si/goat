// New folder (Files tree and Add project): the host's refusal reason as a sentence a person can act on.
import { webT } from "../i18n/index";

type HostError = { readonly code?: string; readonly reason?: string; readonly message?: string } | undefined;

export function newFolderErrorMessage(error: HostError): string {
  switch (error?.reason) {
    case "already_exists":
      return webT("files.newFolder.exists");
    case "invalid_name":
      return webT("files.newFolder.invalid");
    case "workspace_path_outside_root":
    case "resolved_path_outside_root":
      return webT("files.newFolder.outside");
    case "permission_denied":
      return webT("files.newFolder.permission");
    case "parent_missing":
      return webT("files.newFolder.parentMissing");
    case "protected_location":
      return webT("files.newFolder.protected");
    default:
      return error?.message?.trim() || webT("files.newFolder.failed");
  }
}

/** A quick check before asking the host: a name the host refuses anyway ("..", an absolute or home path). */
export function newFolderNameProblem(name: string, nested: boolean): string | null {
  const trimmed = name.trim();
  if (!trimmed) return null;
  if (/^[\\/~]/u.test(trimmed) || /^[A-Za-z]:/u.test(trimmed)) return webT("files.newFolder.outside");
  const segments = nested ? trimmed.split(/[\\/]/u).filter((s) => s !== "" && s !== ".") : [trimmed];
  if (segments.length === 0 || segments.some((s) => s === ".." || (!nested && /[\\/]/u.test(s)))) {
    return webT("files.newFolder.invalid");
  }
  return null;
}
