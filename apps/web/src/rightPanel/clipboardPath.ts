// The text the right panel's "copy path" puts on the clipboard. When the path on the file's host is a Windows path
// (a drive letter or a UNC share), forward slashes become backslashes; anything else is copied unchanged. Same rule
// as GOAT 1's formatFilePathForClipboard in packages/client-runtime/src/mediaActions.ts, kept local so the seam
// does not call into the lifted v1 packages.
import { isWindowsAbsolutePath } from "../pathLinkTarget";

export function formatFilePathForClipboard(path: string, hostPath = path): string {
  return isWindowsAbsolutePath(hostPath) ? path.replaceAll("/", "\\") : path;
}
