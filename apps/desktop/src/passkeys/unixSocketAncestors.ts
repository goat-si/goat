import { lstatSync, type Stats } from "node:fs";
import { dirname, isAbsolute, parse, resolve, sep } from "node:path";

export interface AncestorStatLike {
  isDirectory(): boolean;
  isSymbolicLink(): boolean;
  readonly uid: number;
  readonly mode: number;
}

/**
 * Verifies every existing ancestor directory from filesystem root down to `dir` (inclusive when `checkLeaf` is true):
 * - No symlink components
 * - Every component is a real directory
 * - Owned by root (uid 0) or current uid (`euid`)
 * - Not group/world-writable (`mode & 0o022 !== 0`) unless the sticky bit (`0o1000`) is set (e.g. `/tmp`)
 */
export function verifyUnixSocketAncestorChain(
  dir: string,
  options?: {
    readonly uid?: number;
    readonly checkLeaf?: boolean;
    readonly lstat?: (target: string) => AncestorStatLike;
  },
): void {
  if (process.platform === "win32") return;
  if (!isAbsolute(dir)) {
    throw new Error(`Unix socket directory must be an absolute path: ${dir}`);
  }
  const normalized = resolve(dir);
  const root = parse(normalized).root;
  const segments = normalized.slice(root.length).split(sep).filter((part) => part.length > 0);
  const checkSegments = options?.checkLeaf === false ? segments.slice(0, -1) : segments;
  const me = options?.uid ?? (typeof process.getuid === "function" ? process.getuid() : 0);
  const statFn: (target: string) => AncestorStatLike = options?.lstat ?? ((target) => lstatSync(target) as Stats);

  let current = root;
  for (const segment of checkSegments) {
    current = current === root ? `${root}${segment}` : `${current}${sep}${segment}`;
    let info: AncestorStatLike;
    try {
      info = statFn(current);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code === "ENOENT") {
        // Remaining segments do not exist yet; caller will create them with 0o700.
        break;
      }
      throw error;
    }
    if (info.isSymbolicLink() || !info.isDirectory()) {
      throw new Error(`Refusing Unix socket path with non-directory or symlink ancestor: ${current}`);
    }
    if (info.uid !== 0 && info.uid !== me) {
      throw new Error(`Refusing Unix socket path with untrusted ancestor owner: ${current}`);
    }
    const mode = info.mode & 0o7777;
    const isSticky = (mode & 0o1000) !== 0;
    if ((mode & 0o022) !== 0 && !isSticky) {
      throw new Error(`Refusing Unix socket path with writable non-sticky ancestor: ${current}`);
    }
  }
}

export function isVerifiedPrivateUnixDir(
  dir: string,
  options?: {
    readonly uid?: number;
    readonly lstat?: (target: string) => AncestorStatLike;
  },
): boolean {
  if (process.platform === "win32") return false;
  if (!isAbsolute(dir)) return false;
  const me = options?.uid ?? (typeof process.getuid === "function" ? process.getuid() : 0);
  const statFn: (target: string) => AncestorStatLike = options?.lstat ?? ((target) => lstatSync(target) as Stats);
  try {
    verifyUnixSocketAncestorChain(dirname(resolve(dir)), { uid: me, lstat: statFn });
    const leaf = statFn(resolve(dir));
    return (
      !leaf.isSymbolicLink() &&
      leaf.isDirectory() &&
      leaf.uid === me &&
      (leaf.mode & 0o077) === 0
    );
  } catch {
    return false;
  }
}
