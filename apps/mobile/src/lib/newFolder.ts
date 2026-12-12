// New folder (Files viewer and Add project, #5382): the host's refusal as a sentence a person can act on, and a quick
// check for names the host refuses anyway. Same reasons and wording as the web (apps/web/src/files/newFolderErrors.ts).
import type { SafeGTFn } from "../i18n/safeGT";

export function newFolderErrorMessage(error: unknown, gt: SafeGTFn): string {
  const refusal =
    typeof error === "object" && error !== null
      ? (error as { readonly reason?: unknown; readonly message?: unknown })
      : {};
  switch (refusal.reason) {
    case "already_exists":
      return gt("A file or folder with this name already exists.");
    case "invalid_name":
      return gt("Use a plain folder name: no “..”, control characters or reserved names.");
    case "workspace_path_outside_root":
    case "resolved_path_outside_root":
      return gt("The folder has to stay inside this workspace.");
    case "permission_denied":
      return gt("Permission denied creating the folder.");
    case "parent_missing":
      return gt("The parent folder no longer exists.");
    case "protected_location":
      return gt("Folders cannot be created in this location.");
    case "not_connected":
      return gt("The environment is not connected.");
    case "unsupported":
    // A host before #5366 does not know the frame (bad_frame, unknown_frame) or refuses it (not_authorized).
    case "bad_frame":
    case "unknown_frame":
    case "not_authorized":
      return gt("This connection cannot make folders.");
    case "create_directory_failed":
      return gt("The folder could not be created.");
    default: {
      // Only a host refusal (it names a reason) carries a sentence meant for the person.
      const message =
        typeof refusal.reason === "string" && typeof refusal.message === "string"
          ? refusal.message.trim()
          : "";
      return message || gt("The folder could not be created.");
    }
  }
}

/**
 * A name the host refuses anyway: an absolute, home or drive path, or `..`. `nested` (Files viewer) takes `a/b`;
 * Add project takes one plain name, so any separator there is invalid. The host drops empty and `.` segments, so a
 * nested name made only of them (`.`, `./`) names no folder (#5648). Null leaves the decision to the host.
 */
export function newFolderNameProblem(name: string, nested: boolean, gt: SafeGTFn): string | null {
  const trimmed = name.trim();
  if (!trimmed) return null;
  const invalid = gt("Use a plain folder name: no “..”, control characters or reserved names.");
  if (!nested) return /[\\/]/u.test(trimmed) || trimmed === "." || trimmed === ".." ? invalid : null;
  if (/^[\\/~]/u.test(trimmed) || /^[A-Za-z]:/u.test(trimmed)) {
    return gt("The folder has to stay inside this workspace.");
  }
  const segments = folderSegments(trimmed);
  return segments.length === 0 || segments.some((segment) => segment === "..") ? invalid : null;
}

/** The folders a nested name names, as the host reads it: empty and `.` segments dropped. */
function folderSegments(name: string): ReadonlyArray<string> {
  return name
    .trim()
    .split(/[\\/]/u)
    .filter((segment) => segment !== "" && segment !== ".");
}

/**
 * Whether Create can send the name. In the Files viewer the field starts at an existing folder (`src/`), and that
 * name on its own is the folder that already exists, so Create waits for a folder name after it (#5648).
 */
export function newFolderNameReady(name: string, nested: boolean, startPath: string): boolean {
  if (!name.trim()) return false;
  if (!nested) return true;
  const start = folderSegments(startPath);
  if (start.length === 0) return true;
  return folderSegments(name).join("/") !== start.join("/");
}

/** The folders above a new workspace folder, outermost first (`src/a/b` -> `src`, `src/a`). */
export function newFolderParents(relativePath: string): ReadonlyArray<string> {
  const segments = relativePath.split("/").filter((segment) => segment.length > 0);
  return segments.slice(0, -1).map((_, index) => segments.slice(0, index + 1).join("/"));
}

/**
 * Where the Files viewer's New folder starts, as the web header button targets it: in the selected folder, in the
 * selected file's folder, or at the top of the workspace (empty).
 */
export function newFolderStartPath(
  selectedPath: string | null,
  entries: ReadonlyArray<{ readonly path: string; readonly kind: string }>,
): string {
  if (selectedPath === null || selectedPath.length === 0) return "";
  // A file opened from outside the workspace gives no place inside it.
  if (/^[\\/~]/u.test(selectedPath) || /^[A-Za-z]:/u.test(selectedPath)) return "";
  const selected = entries.find((entry) => entry.path === selectedPath);
  if (selected?.kind === "directory") return `${selectedPath}/`;
  const slash = selectedPath.lastIndexOf("/");
  return slash > 0 ? `${selectedPath.slice(0, slash)}/` : "";
}
