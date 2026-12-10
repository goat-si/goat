// Moved to @goat2/client (Cut 2A): the web seam imports it from there; v1 callers keep this path.
export * from "@goat2/client/file-preview";
import { binaryPreviewKind, isWorkspaceBrowserPreviewPath, isWorkspaceFontPreviewPath, isWorkspaceImagePreviewPath, officePreviewKind } from "@goat2/client/file-preview";

// Only v1 tests call these, so they stay with v1 instead of shipping in @goat2/client without a caller.
export function isWorkspacePreviewEntryPath(path: string): boolean {
  return (
    isWorkspaceBrowserPreviewPath(path) ||
    isWorkspaceImagePreviewPath(path) ||
    isWorkspaceFontPreviewPath(path) ||
    officePreviewKind({ name: path }) !== null ||
    binaryPreviewKind({ name: path }) !== null
  );
}
