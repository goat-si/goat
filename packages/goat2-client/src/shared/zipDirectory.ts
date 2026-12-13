import {
  assertNoArchivePathCollisions,
  decodeUtf8Strict,
  decodeZipEntryBytes,
  isZipRatioBomb,
  isZipUnixSymlinkOrSpecial,
  SAFE_ARCHIVE_MAX_BYTES,
  SAFE_ARCHIVE_MAX_ENTRIES,
  SAFE_ARCHIVE_MAX_PATH_LENGTH,
  validateArchiveEntryPath,
} from "./zipArchiveSafety.ts";

export {
  assertNoArchivePathCollisions,
  buildSafeArchiveTree,
  decodeUtf8Strict,
  decodeZipEntryBytes,
  flattenSafeArchiveTree,
  isNestedArchivePath,
  isZipRatioBomb,
  isZipUnixSymlinkOrSpecial,
  SAFE_ARCHIVE_ENTRY_MAX_BYTES,
  SAFE_ARCHIVE_MAX_BYTES,
  SAFE_ARCHIVE_MAX_DEPTH,
  SAFE_ARCHIVE_MAX_ENTRIES,
  SAFE_ARCHIVE_MAX_PATH_LENGTH,
  SAFE_ARCHIVE_MAX_RATIO,
  SAFE_ARCHIVE_RATIO_FLOOR,
  validateArchiveEntryPath,
  type ArchivePathValidationResult,
  type SafeArchiveEntry,
  type SafeArchiveTreeNode,
  type SafeArchiveTreeRow,
} from "./zipArchiveSafety.ts";

export interface CheckedZipDirectoryEntry {
  readonly rawName: string;
  readonly normalizedPath: string;
  readonly isDirectory: boolean;
  readonly isNestedArchive: boolean;
  readonly compressedSize: number;
  readonly uncompressedSize: number;
  readonly encrypted: boolean;
}

function parseEntryExtraFields(
  raw: Uint8Array,
  view: DataView,
  extraOffset: number,
  extraLength: number,
  rawUncompressed: number,
  rawCompressed: number,
): {
  readonly uncompressedSize: number;
  readonly compressedSize: number;
  readonly unicodePath: string | null;
} {
  let uncompressedSize = rawUncompressed;
  let compressedSize = rawCompressed;
  let unicodePath: string | null = null;
  const end = extraOffset + extraLength;
  let pos = extraOffset;
  while (pos + 4 <= end) {
    const headerId = view.getUint16(pos, true);
    const dataSize = view.getUint16(pos + 2, true);
    const dataStart = pos + 4;
    const dataEnd = dataStart + dataSize;
    if (dataEnd > end) {
      throw new Error("This ZIP directory is damaged.");
    }
    if (headerId === 0x0001) {
      // ZIP64 extended information extra field (APPNOTE 4.5.3): uncompressed first, then compressed.
      let cursor = dataStart;
      if (rawUncompressed === 0xffffffff) {
        if (cursor + 8 > dataEnd) throw new Error("This ZIP64 directory is too large or damaged.");
        const u64 = view.getBigUint64(cursor, true);
        if (u64 > BigInt(Number.MAX_SAFE_INTEGER)) {
          throw new Error("The expanded archive exceeds the preview size or compression ratio limit.");
        }
        uncompressedSize = Number(u64);
        cursor += 8;
      }
      if (rawCompressed === 0xffffffff) {
        if (cursor + 8 > dataEnd) throw new Error("This ZIP64 directory is too large or damaged.");
        const c64 = view.getBigUint64(cursor, true);
        if (c64 > BigInt(Number.MAX_SAFE_INTEGER)) {
          throw new Error("The expanded archive exceeds the preview size or compression ratio limit.");
        }
        compressedSize = Number(c64);
      }
    } else if (headerId === 0x7075) {
      // Info-ZIP Unicode Path Extra Field: 1-byte version (=1) + 4-byte NameCRC32 + UTF-8 path.
      if (dataSize < 5 || (raw[dataStart] ?? 0) !== 1) {
        throw new Error("This ZIP directory contains a malformed Unicode path.");
      }
      const utf8Bytes = raw.subarray(dataStart + 5, dataEnd);
      const decoded = decodeUtf8Strict(utf8Bytes);
      if (decoded === null) {
        throw new Error("This ZIP directory contains an invalid Unicode path.");
      }
      unicodePath = decoded;
    }
    pos = dataEnd;
  }
  return { uncompressedSize, compressedSize, unicodePath };
}

/**
 * Validates a ZIP archive's EOCD, ZIP64 directory, central-directory entry paths (including
 * Info-ZIP `0x7075` Unicode Path extra fields), symlink/special Unix modes, path collisions,
 * STORE/zero-compressed anomalies, and declared decompression size/ratio bounds BEFORE `JSZip`
 * allocates objects.
 */
export function checkZipDirectory(
  bytes: ArrayBuffer,
  entryLimit = SAFE_ARCHIVE_MAX_ENTRIES,
): ReadonlyArray<CheckedZipDirectoryEntry> {
  if (bytes.byteLength > SAFE_ARCHIVE_MAX_BYTES) {
    throw new Error("Preview limited to files under 50 MB.");
  }
  const raw = new Uint8Array(bytes);
  const view = new DataView(bytes);
  let directoryEnd = -1;
  let directorySize = 0;
  for (
    let offset = bytes.byteLength - 22;
    offset >= Math.max(0, bytes.byteLength - 65557);
    offset -= 1
  ) {
    if (view.getUint32(offset, true) !== 0x06054b50) continue;
    if (offset + 22 + view.getUint16(offset + 20, true) !== bytes.byteLength) {
      throw new Error("This is not a readable ZIP archive.");
    }
    let count = view.getUint16(offset + 10, true);
    directorySize = view.getUint32(offset + 12, true);
    let directoryOffset = view.getUint32(offset + 16, true);
    directoryEnd = offset;
    if (
      [4, 6, 8, 10].some((field) => view.getUint16(offset + field, true) === 0xffff) ||
      directorySize === 0xffffffff ||
      directoryOffset === 0xffffffff
    ) {
      const locator = offset - 20;
      const record = locator - 56;
      // JSZip uses the last locator, including signatures inside the archive comment.
      for (let candidate = bytes.byteLength - 4; candidate > locator; candidate -= 1) {
        if (view.getUint32(candidate, true) === 0x07064b50) {
          throw new Error("Unsupported ZIP64 directory.");
        }
      }
      if (
        record < 0 ||
        view.getUint32(locator, true) !== 0x07064b50 ||
        view.getUint32(record, true) !== 0x06064b50 ||
        view.getBigUint64(record + 4, true) !== 44n ||
        view.getUint32(record + 16, true) !== 0 ||
        view.getUint32(record + 20, true) !== 0 ||
        view.getUint32(locator + 4, true) !== 0 ||
        view.getUint32(locator + 16, true) !== 1 ||
        view.getBigUint64(locator + 8, true) !== BigInt(record)
      ) {
        throw new Error("Unsupported ZIP64 directory.");
      }
      const records = view.getBigUint64(record + 32, true);
      const size = view.getBigUint64(record + 40, true);
      const start = view.getBigUint64(record + 48, true);
      if (
        records > BigInt(entryLimit) ||
        size > BigInt(record) ||
        start > BigInt(record) ||
        view.getBigUint64(locator + 8, true) !== start + size ||
        view.getBigUint64(record + 24, true) !== records
      ) {
        throw new Error("This ZIP64 directory is too large or damaged.");
      }
      count = Number(records);
      directorySize = Number(size);
      directoryOffset = Number(start);
      directoryEnd = record;
    }
    if (count > entryLimit) throw new Error("This archive contains more than 2,048 entries.");
    if (directoryOffset > directoryEnd - directorySize) {
      throw new Error("This ZIP directory is damaged.");
    }
    break;
  }
  if (directoryEnd < 0 || directorySize > directoryEnd) {
    throw new Error("This is not a readable ZIP archive.");
  }

  let records = 0;
  let totalUncompressed = 0;
  const checked: CheckedZipDirectoryEntry[] = [];
  const collisionInputs: Array<{ readonly normalized: string; readonly isDirectory: boolean }> = [];

  for (let offset = directoryEnd - directorySize; offset < directoryEnd; ) {
    if (offset + 46 > directoryEnd || view.getUint32(offset, true) !== 0x02014b50) {
      throw new Error("This ZIP directory is damaged.");
    }
    records += 1;
    if (records > entryLimit) {
      throw new Error("This archive contains more than 2,048 entries.");
    }

    const flags = view.getUint16(offset + 8, true);
    const method = view.getUint16(offset + 10, true);
    const rawCompressed = view.getUint32(offset + 20, true);
    const rawUncompressed = view.getUint32(offset + 24, true);
    const nameLength = view.getUint16(offset + 28, true);
    const extraLength = view.getUint16(offset + 30, true);
    const commentLength = view.getUint16(offset + 32, true);
    const externalAttributes = view.getUint32(offset + 38, true);

    if (nameLength > SAFE_ARCHIVE_MAX_PATH_LENGTH) {
      throw new Error("An archive path is too long to preview.");
    }
    const nameStart = offset + 46;
    const extraStart = nameStart + nameLength;
    const nextOffset = extraStart + extraLength + commentLength;
    if (nextOffset > directoryEnd) {
      throw new Error("This ZIP directory is damaged.");
    }

    if (isZipUnixSymlinkOrSpecial(externalAttributes)) {
      throw new Error("Archive contains an unsupported symlink or special file entry.");
    }

    const extra = parseEntryExtraFields(
      raw,
      view,
      extraStart,
      extraLength,
      rawUncompressed,
      rawCompressed,
    );

    const rawName = decodeZipEntryBytes(raw.subarray(nameStart, extraStart));
    const rawCheck = validateArchiveEntryPath(rawName);
    if (!rawCheck.ok) {
      throw new Error(rawCheck.reason);
    }

    let effectiveCheck = rawCheck;
    let effectiveRawName = rawName;
    if (extra.unicodePath !== null) {
      const uniCheck = validateArchiveEntryPath(extra.unicodePath);
      if (!uniCheck.ok) {
        throw new Error(uniCheck.reason);
      }
      effectiveCheck = uniCheck;
      effectiveRawName = extra.unicodePath;
    }

    const encrypted = (flags & 0x0001) !== 0;
    if (method === 0 && extra.compressedSize !== extra.uncompressedSize) {
      throw new Error("This ZIP directory is damaged.");
    }
    if (extra.compressedSize === 0 && extra.uncompressedSize > 0) {
      throw new Error("The expanded archive exceeds the preview size or compression ratio limit.");
    }
    if (
      extra.uncompressedSize > SAFE_ARCHIVE_MAX_BYTES ||
      isZipRatioBomb(extra.compressedSize, extra.uncompressedSize)
    ) {
      throw new Error("The expanded archive exceeds the preview size or compression ratio limit.");
    }
    totalUncompressed += extra.uncompressedSize;
    if (
      totalUncompressed > SAFE_ARCHIVE_MAX_BYTES ||
      isZipRatioBomb(Math.max(1, bytes.byteLength), totalUncompressed)
    ) {
      throw new Error("The expanded archive exceeds the preview size or compression ratio limit.");
    }

    collisionInputs.push({
      normalized: effectiveCheck.normalized,
      isDirectory: effectiveCheck.isDirectory,
    });
    checked.push({
      rawName: effectiveRawName,
      normalizedPath: effectiveCheck.normalized,
      isDirectory: effectiveCheck.isDirectory,
      isNestedArchive: effectiveCheck.isNestedArchive,
      compressedSize: extra.compressedSize,
      uncompressedSize: extra.uncompressedSize,
      encrypted,
    });

    offset = nextOffset;
  }

  assertNoArchivePathCollisions(collisionInputs);
  return checked;
}
