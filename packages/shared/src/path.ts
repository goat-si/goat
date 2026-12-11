// Moved to @goat2/client (Cut 2A): the web seam imports it from there; v1 callers keep this path.
export * from "@goat2/client/path";
import { normalizeProjectPathForDispatch, toWindowsHostPath } from "@goat2/client/path";

// Only v1 tests call these, so they stay with v1 instead of shipping in @goat2/client without a caller.
/** A `\\wsl.localhost\<distro>` or `\\wsl$\<distro>` share: a WSL distro's files seen from Windows over 9P. */
export function isWslSharePath(value: string): boolean {
  return /^[\\/]{2}(?:[?.][\\/]UNC[\\/])?wsl(?:\.localhost|\$)[\\/]/i.test(value.trim());
}

/** `uname -s` of a Windows host whose shell is Git Bash, MSYS2, or Cygwin. */
export function isWindowsShellOs(os: string | null | undefined): boolean {
  return os != null && /^(?:MINGW|MSYS|CYGWIN)/iu.test(os);
}

/** Compares paths on a Windows host: either shell form, any slash, any case (NTFS default). */
export function windowsHostPathKey(value: string): string {
  return normalizeProjectPathForDispatch(toWindowsHostPath(value))
    .replaceAll("/", "\\")
    .toLowerCase();
}
