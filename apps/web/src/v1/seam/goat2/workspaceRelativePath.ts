// A file path relative to a workspace root ("." for the root itself, null outside it or when it climbs out with ".."),
// as the file change diff, the Markdown file links and the turn diff summaries show it. Same rules and output as GOAT 1's
// workspaceRelativeFilePath in packages/shared/src/path.ts, with the path checks it uses from that file, kept local so
// the seam does not reach into the lifted v1 packages. A Windows or UNC root compares case-insensitively with "/" separators.
import { isWindowsAbsolutePath } from "./pathLinkTarget";

function isUncPath(value: string): boolean {
  return value.startsWith("\\\\");
}

// Any two leading separators name a UNC or device path on Windows.
function isNetworkPath(value: string): boolean {
  return /^[\\/]{2}/.test(value);
}

// Browser URL parsers write C:/foo as /C:/foo for file URLs.
const SLASH_PREFIXED_WINDOWS_DRIVE_PATTERN = /^\/[A-Za-z]:[\\/]/;

function stripSlashPrefixedWindowsDrive(path: string): string {
  return SLASH_PREFIXED_WINDOWS_DRIVE_PATTERN.test(path) ? path.slice(1) : path;
}

export function workspaceRelativeFilePath(
  path: string,
  workspaceRoot: string | null | undefined,
): string | null {
  if (!workspaceRoot) return null;
  const caseInsensitive =
    isWindowsAbsolutePath(stripSlashPrefixedWindowsDrive(workspaceRoot)) ||
    (isNetworkPath(workspaceRoot) && isUncPath(path));
  const normalizedPath = caseInsensitive
    ? stripSlashPrefixedWindowsDrive(path.replaceAll("\\", "/"))
    : path;
  const normalizedRoot = (
    caseInsensitive
      ? stripSlashPrefixedWindowsDrive(workspaceRoot.replaceAll("\\", "/"))
      : workspaceRoot
  ).replace(/\/+$/, "");
  const pathForCompare = caseInsensitive ? normalizedPath.toLowerCase() : normalizedPath;
  const rootForCompare = caseInsensitive ? normalizedRoot.toLowerCase() : normalizedRoot;
  if (pathForCompare.replace(/\/+$/, "") === rootForCompare) return ".";
  if (!pathForCompare.startsWith(`${rootForCompare}/`)) return null;
  const relativePath = normalizedPath.slice(normalizedRoot.length + 1);
  // /repo/../x starts with the root but leaves it; the host refuses that as a workspace path.
  let depth = 0;
  for (const segment of relativePath.split("/")) {
    if (segment === "..") depth -= 1;
    else if (segment.length > 0 && segment !== ".") depth += 1;
    if (depth < 0) return null;
  }
  return relativePath;
}
