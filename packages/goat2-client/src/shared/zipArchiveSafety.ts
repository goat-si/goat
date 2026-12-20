// Pure Zone-A (ESNext-only, zero external/DOM dependencies) ZIP archive security guards
// and read-only tree helpers shared across Web, Desktop, and Mobile.
import { trimEndChars } from "./linearText.ts";

export const SAFE_ARCHIVE_MAX_BYTES = 50 * 1024 * 1024;
export const SAFE_ARCHIVE_ENTRY_MAX_BYTES = 10 * 1024 * 1024;
export const SAFE_ARCHIVE_MAX_ENTRIES = 2048;
export const SAFE_ARCHIVE_MAX_RATIO = 200;
export const SAFE_ARCHIVE_RATIO_FLOOR = 64 * 1024;
export const SAFE_ARCHIVE_MAX_PATH_LENGTH = 1024;
export const SAFE_ARCHIVE_MAX_DEPTH = 32;

const CP437_HIGH_BYTES =
  "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒ" +
  "áíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐" +
  "└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀" +
  "αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u00a0";

const NESTED_ARCHIVE_EXTENSIONS = new Set([
  ".zip",
  ".jar",
  ".war",
  ".ear",
  ".tar",
  ".tgz",
  ".gz",
  ".bz2",
  ".xz",
  ".7z",
  ".rar",
  ".zst",
]);

const WINDOWS_RESERVED_BASES = new Set([
  "con",
  "prn",
  "aux",
  "nul",
  "conin$",
  "conout$",
  "com1",
  "com2",
  "com3",
  "com4",
  "com5",
  "com6",
  "com7",
  "com8",
  "com9",
  "com¹",
  "com²",
  "com³",
  "lpt1",
  "lpt2",
  "lpt3",
  "lpt4",
  "lpt5",
  "lpt6",
  "lpt7",
  "lpt8",
  "lpt9",
  "lpt¹",
  "lpt²",
  "lpt³",
]);

/** Pure ESNext strict UTF-8 decoder (no DOM `TextDecoder`); returns `null` on invalid UTF-8. */
export function decodeUtf8Strict(bytes: Uint8Array): string | null {
  const parts: string[] = [];
  let i = 0;
  const len = bytes.length;
  while (i < len) {
    const b0 = bytes[i] ?? 0;
    if (b0 < 0x80) {
      parts.push(String.fromCharCode(b0));
      i += 1;
    } else if ((b0 & 0xe0) === 0xc0) {
      if (i + 1 >= len) return null;
      const b1 = bytes[i + 1] ?? 0;
      if ((b1 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x1f) << 6) | (b1 & 0x3f);
      if (cp < 0x80) return null;
      parts.push(String.fromCodePoint(cp));
      i += 2;
    } else if ((b0 & 0xf0) === 0xe0) {
      if (i + 2 >= len) return null;
      const b1 = bytes[i + 1] ?? 0;
      const b2 = bytes[i + 2] ?? 0;
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f);
      if (cp < 0x800 || (cp >= 0xd800 && cp <= 0xdfff)) return null;
      parts.push(String.fromCodePoint(cp));
      i += 3;
    } else if ((b0 & 0xf8) === 0xf0) {
      if (i + 3 >= len) return null;
      const b1 = bytes[i + 1] ?? 0;
      const b2 = bytes[i + 2] ?? 0;
      const b3 = bytes[i + 3] ?? 0;
      if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80 || (b3 & 0xc0) !== 0x80) return null;
      const cp = ((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f);
      if (cp < 0x10000 || cp > 0x10ffff) return null;
      parts.push(String.fromCodePoint(cp));
      i += 4;
    } else {
      return null;
    }
  }
  return parts.join("");
}

/** Decodes raw ZIP entry name bytes as UTF-8, falling back to CP437 without collapsing distinct bytes. */
export function decodeZipEntryBytes(bytes: Uint8Array): string {
  const utf8 = decodeUtf8Strict(bytes);
  if (utf8 !== null) return utf8;
  const parts: string[] = [];
  for (let i = 0; i < bytes.length; i += 1) {
    const b = bytes[i] ?? 0;
    parts.push(b < 128 ? String.fromCharCode(b) : (CP437_HIGH_BYTES[b - 128] ?? "?"));
  }
  return parts.join("");
}

function hasForbiddenArchiveControlChar(text: string): boolean {
  for (let i = 0; i < text.length; ) {
    const cp = text.codePointAt(i);
    if (cp === undefined) break;
    i += cp > 0xffff ? 2 : 1;
    // Keep `\uFEFF` (UTF-8 BOM) intact for legacy archives; reject NUL, C0, DEL, C1,
    // bidi overrides/isolates, directional marks, and Unicode tag block.
    if (
      cp <= 0x1f ||
      cp === 0x7f ||
      (cp >= 0x80 && cp <= 0x9f) ||
      (cp >= 0x202a && cp <= 0x202e) ||
      (cp >= 0x2066 && cp <= 0x2069) ||
      cp === 0x200e ||
      cp === 0x200f ||
      cp === 0x061c ||
      (cp >= 0xe0000 && cp <= 0xe007f)
    ) {
      return true;
    }
  }
  return false;
}

function isWindowsReservedSegment(segment: string): boolean {
  const withoutStream = segment.split(":", 1)[0] ?? segment;
  // One backward pass replaces the unanchored trailing dot-or-space regex.
  const trimmed = trimEndChars(withoutStream, ". ");
  if (trimmed.length === 0) return false;
  const dot = trimmed.indexOf(".");
  const stem = (dot >= 0 ? trimmed.slice(0, dot) : trimmed).toLowerCase();
  return WINDOWS_RESERVED_BASES.has(stem);
}

export function isNestedArchivePath(path: string): boolean {
  const lower = path.toLowerCase();
  const slash = lower.lastIndexOf("/");
  const base = slash >= 0 ? lower.slice(slash + 1) : lower;
  const dot = base.lastIndexOf(".");
  if (dot <= 0) return false;
  return NESTED_ARCHIVE_EXTENSIONS.has(base.slice(dot));
}

export type ArchivePathValidationResult =
  | {
      readonly ok: true;
      readonly normalized: string;
      readonly isDirectory: boolean;
      readonly isNestedArchive: boolean;
    }
  | {
      readonly ok: false;
      readonly reason: string;
    };

/**
 * Validates one ZIP entry path against zip-slip traversal, absolute paths, Windows drives/streams,
 * reserved device names, control/bidi chars, and excessive length or nesting depth.
 */
export function validateArchiveEntryPath(rawPath: string): ArchivePathValidationResult {
  if (rawPath.length === 0) {
    return { ok: false, reason: "Archive contains an empty entry path." };
  }
  if (rawPath.length > SAFE_ARCHIVE_MAX_PATH_LENGTH) {
    return { ok: false, reason: "An archive path is too long to preview." };
  }
  if (hasForbiddenArchiveControlChar(rawPath)) {
    return { ok: false, reason: "Archive contains an unsafe control or directional character." };
  }
  if (rawPath.includes("\\")) {
    return { ok: false, reason: "Archive contains an unsafe backslash path." };
  }
  if (rawPath.startsWith("/")) {
    return { ok: false, reason: "Archive contains an unsafe absolute path." };
  }
  if (/^[A-Za-z]:/.test(rawPath) || rawPath.includes(":")) {
    return { ok: false, reason: "Archive contains an unsafe drive or stream path." };
  }

  const isDirectory = rawPath.endsWith("/");
  // The trailing slash run is removed in one backward pass.
  const withoutTrailingSlash = isDirectory ? trimEndChars(rawPath, "/") : rawPath;
  if (withoutTrailingSlash.length === 0) {
    return { ok: false, reason: "Archive contains an empty directory entry." };
  }

  const rawSegments = withoutTrailingSlash.split("/");
  if (rawSegments.length > SAFE_ARCHIVE_MAX_DEPTH) {
    return { ok: false, reason: "Archive directory nesting exceeds the safety limit." };
  }

  const cleanSegments: string[] = [];
  for (const segment of rawSegments) {
    if (segment.length === 0) {
      return { ok: false, reason: "Archive contains an empty path segment." };
    }
    if (segment === "." || segment === ".." || (/^[. ]+$/u.test(segment) && segment.includes(".."))) {
      return { ok: false, reason: "Archive contains a zip-slip path traversal entry." };
    }
    if (isWindowsReservedSegment(segment)) {
      return { ok: false, reason: "Archive contains a reserved device name." };
    }
    cleanSegments.push(segment);
  }

  const normalized = cleanSegments.join("/");
  return {
    ok: true,
    normalized,
    isDirectory,
    isNestedArchive: !isDirectory && isNestedArchivePath(normalized),
  };
}

/**
 * Returns true if ZIP central-directory `externalAttributes` encode a Unix symlink (`0o120000`)
 * or special device/socket/FIFO file regardless of `versionMadeBy`.
 */
export function isZipUnixSymlinkOrSpecial(externalAttributes: number): boolean {
  const mode = (externalAttributes >>> 16) & 0o170000;
  return (
    mode === 0o120000 ||
    mode === 0o010000 ||
    mode === 0o020000 ||
    mode === 0o060000 ||
    mode === 0o140000
  );
}

/** Returns true when `uncompressedBytes` exceeds the compression-ratio bomb threshold. */
export function isZipRatioBomb(
  compressedBytes: number,
  uncompressedBytes: number,
  ratioFloor = SAFE_ARCHIVE_RATIO_FLOOR,
): boolean {
  if (uncompressedBytes <= 0) return false;
  if (compressedBytes <= 0) return true;
  const ceiling = Math.max(ratioFloor, compressedBytes * SAFE_ARCHIVE_MAX_RATIO);
  return uncompressedBytes > ceiling;
}

/**
 * Rejects case-folded duplicate paths and file-vs-directory prefix collisions (e.g. file `a` and
 * nested entry `a/b.txt`) that can confuse read-only tree renderers or hide shadowed payloads.
 */
export function assertNoArchivePathCollisions(
  entries: ReadonlyArray<{ readonly normalized: string; readonly isDirectory: boolean }>,
): void {
  const seenFiles = new Set<string>();
  const seenDirs = new Set<string>();
  const seenAny = new Map<string, boolean>();

  for (const entry of entries) {
    const key = entry.normalized.toLowerCase();
    const prevDir = seenAny.get(key);
    if (prevDir !== undefined) {
      // Allow repeated explicit directory entries of the exact same folder, reject file collisions.
      if (!(prevDir && entry.isDirectory)) {
        throw new Error("Archive contains duplicate or colliding entry paths.");
      }
    } else {
      seenAny.set(key, entry.isDirectory);
    }

    if (entry.isDirectory) {
      seenDirs.add(key);
    } else {
      seenFiles.add(key);
    }

    // Check every ancestor prefix against existing files.
    const parts = key.split("/");
    for (let depth = 1; depth < parts.length; depth += 1) {
      const prefix = parts.slice(0, depth).join("/");
      if (seenFiles.has(prefix)) {
        throw new Error("Archive contains colliding file and directory paths.");
      }
      seenDirs.add(prefix);
    }
    if (!entry.isDirectory && seenDirs.has(key)) {
      throw new Error("Archive contains colliding file and directory paths.");
    }
  }
}

export interface SafeArchiveEntry {
  readonly path: string;
  readonly rawName: string;
  readonly name: string;
  readonly isDirectory: boolean;
  readonly sizeBytes: number;
  readonly compressedBytes: number;
  readonly encrypted: boolean;
  readonly isNestedArchive: boolean;
}

export interface SafeArchiveTreeNode {
  readonly path: string;
  readonly label: string;
  readonly entry: SafeArchiveEntry | null;
  readonly children: ReadonlyArray<SafeArchiveTreeNode>;
  readonly fileCount: number;
}

export interface SafeArchiveTreeRow {
  readonly node: SafeArchiveTreeNode;
  readonly depth: number;
}

interface MutableArchiveNode {
  path: string;
  name: string;
  entry: SafeArchiveEntry | null;
  children: Map<string, MutableArchiveNode>;
}

const treeCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

function freezeArchiveNode(node: MutableArchiveNode): SafeArchiveTreeNode {
  let current = node;
  let label = node.name;
  while (current.path !== "" && current.entry === null && current.children.size === 1) {
    const first = current.children.values().next().value;
    if (!first || first.entry !== null) break;
    current = first;
    label = `${label}/${first.name}`;
  }
  const children = [...current.children.values()]
    .sort((left, right) =>
      (left.entry === null) !== (right.entry === null)
        ? left.entry === null
          ? -1
          : 1
        : treeCollator.compare(left.name, right.name),
    )
    .map(freezeArchiveNode);
  return {
    path: current.path,
    label,
    entry: current.entry,
    children,
    fileCount:
      current.entry === null ? children.reduce((sum, child) => sum + child.fileCount, 0) : 1,
  };
}

export function buildSafeArchiveTree(
  entries: ReadonlyArray<SafeArchiveEntry>,
): ReadonlyArray<SafeArchiveTreeNode> {
  const root: MutableArchiveNode = { path: "", name: "", entry: null, children: new Map() };
  for (const entry of entries) {
    const parts = entry.path.split("/").filter(Boolean);
    let current = root;
    for (let index = 0; index < parts.length; index += 1) {
      const part = parts[index];
      if (!part) continue;
      const leaf = index === parts.length - 1 && !entry.isDirectory;
      const key = leaf ? part : `${part}/`;
      let child = current.children.get(key);
      if (!child) {
        child = {
          path: parts.slice(0, index + 1).join("/"),
          name: part,
          entry: leaf ? entry : null,
          children: new Map(),
        };
        current.children.set(key, child);
      }
      current = child;
    }
  }
  return freezeArchiveNode(root).children;
}

function flattenArchiveNode(
  output: SafeArchiveTreeRow[],
  node: SafeArchiveTreeNode,
  depth: number,
  collapsed: ReadonlySet<string>,
  query: string,
): boolean {
  if (node.entry) {
    if (query && !node.entry.path.toLowerCase().includes(query)) return false;
    output.push({ node, depth });
    return true;
  }
  const children: SafeArchiveTreeRow[] = [];
  let visible = !query;
  if (query || !collapsed.has(node.path)) {
    for (const child of node.children) {
      if (flattenArchiveNode(children, child, depth + 1, collapsed, query)) visible = true;
    }
  }
  if (!visible) return false;
  output.push({ node, depth }, ...children);
  return true;
}

export function flattenSafeArchiveTree(
  nodes: ReadonlyArray<SafeArchiveTreeNode>,
  collapsed: ReadonlySet<string>,
  query: string,
): ReadonlyArray<SafeArchiveTreeRow> {
  const output: SafeArchiveTreeRow[] = [];
  const normalized = query.trim().toLowerCase();
  for (const node of nodes) {
    flattenArchiveNode(output, node, 0, collapsed, normalized);
  }
  return output;
}
