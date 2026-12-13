import { OFFICE_PREVIEW_MAX_BYTES, type OpenXmlKind } from "./officePreviewProtocol";
import { PreviewError } from "./previewFailure";

const MAX_ENTRIES = 2048;
const MAX_PATH_LENGTH = 1024;
const MAX_RATIO = 200;
const XLSX_MAX_EXPANDED_BYTES = 128 * 1024 * 1024;
const XLSX_RATIO_FLOOR = 8 * 1024 * 1024;
const DEFAULT_RATIO_FLOOR = 64 * 1024;

const utf8Decoder = new TextDecoder("utf-8", { fatal: false });

function normalizeEntryPath(raw: string): string {
  if (raw.length === 0 || raw.length > MAX_PATH_LENGTH) {
    throw new PreviewError({ code: "archive-path-too-long" });
  }
  if (raw.includes("\0") || raw.includes("\\") || raw.startsWith("/")) {
    throw new PreviewError({ code: "word-limited-archive-paths" });
  }
  const trimmed = raw.endsWith("/") ? raw.slice(0, -1) : raw;
  if (trimmed.length === 0) return "";
  for (const segment of trimmed.split("/")) {
    if (segment === ".." || segment === ".") {
      throw new PreviewError({ code: "word-limited-archive-paths" });
    }
  }
  return trimmed;
}

/**
 * Validates an OpenXML ZIP central directory before JSZip allocates entry objects.
 * Enforces per-kind expanded byte/ratio caps, ZIP64 & EOCD integrity, safe ZIP entry names,
 * symlink rejection, and encrypted ZIP rejection with localized PreviewFailureCodes.
 */
export function checkOfficeZipDirectory(bytes: ArrayBuffer, kind: OpenXmlKind): void {
  const maxExpanded = kind === "xlsx" ? XLSX_MAX_EXPANDED_BYTES : OFFICE_PREVIEW_MAX_BYTES;
  const ratioFloor = kind === "xlsx" ? XLSX_RATIO_FLOOR : DEFAULT_RATIO_FLOOR;
  const ratioCap = Math.max(ratioFloor, Math.max(1, bytes.byteLength) * MAX_RATIO);

  const view = new DataView(bytes);
  let directoryEnd = -1;
  let directorySize = 0;
  for (
    let offset = bytes.byteLength - 22;
    offset >= Math.max(0, bytes.byteLength - 65_557);
    offset--
  ) {
    if (view.getUint32(offset, true) !== 0x06054b50) continue;
    if (offset + 22 + view.getUint16(offset + 20, true) !== bytes.byteLength) {
      throw new PreviewError({ code: "zip-unreadable" });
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
      for (let candidate = bytes.byteLength - 4; candidate > locator; candidate--) {
        if (view.getUint32(candidate, true) === 0x07064b50) {
          throw new PreviewError({ code: "zip64-unsupported" });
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
        throw new PreviewError({ code: "zip64-unsupported" });
      }
      const records = view.getBigUint64(record + 32, true);
      const size = view.getBigUint64(record + 40, true);
      const start = view.getBigUint64(record + 48, true);
      if (
        records > BigInt(MAX_ENTRIES) ||
        size > BigInt(record) ||
        start > BigInt(record) ||
        view.getBigUint64(locator + 8, true) !== start + size ||
        view.getBigUint64(record + 24, true) !== records
      ) {
        throw new PreviewError({ code: "zip64-damaged" });
      }
      count = Number(records);
      directorySize = Number(size);
      directoryOffset = Number(start);
      directoryEnd = record;
    }
    if (count > MAX_ENTRIES) throw new PreviewError({ code: "office-too-many-entries" });
    if (directoryOffset > directoryEnd - directorySize) {
      throw new PreviewError({ code: "zip-directory-damaged" });
    }
    break;
  }

  if (directoryEnd < 0 || directorySize > directoryEnd) {
    throw new PreviewError({ code: "zip-unreadable" });
  }

  let records = 0;
  let declaredExpanded = 0;
  const seenFiles = new Set<string>();
  const bytesView = new Uint8Array(bytes);
  for (let offset = directoryEnd - directorySize; offset < directoryEnd; ) {
    if (offset + 46 > directoryEnd || view.getUint32(offset, true) !== 0x02014b50) {
      throw new PreviewError({ code: "zip-directory-damaged" });
    }
    if (++records > MAX_ENTRIES) {
      throw new PreviewError({ code: "office-too-many-entries" });
    }
    if ((view.getUint16(offset + 8, true) & 1) !== 0) {
      throw new PreviewError({ code: "encryption-unsupported" });
    }
    const versionMadeBy = view.getUint16(offset + 4, true) >>> 8;
    const externalAttr = view.getUint32(offset + 38, true);
    if (versionMadeBy === 3 && ((externalAttr >>> 16) & 0xf000) === 0xa000) {
      throw new PreviewError({ code: "word-limited-archive-paths" });
    }
    const nameLength = view.getUint16(offset + 28, true);
    const extraLength = view.getUint16(offset + 30, true);
    const commentLength = view.getUint16(offset + 32, true);
    if (nameLength > MAX_PATH_LENGTH) {
      throw new PreviewError({ code: "archive-path-too-long" });
    }
    const nextOffset = offset + 46 + nameLength + extraLength + commentLength;
    if (nextOffset > directoryEnd) {
      throw new PreviewError({ code: "zip-directory-damaged" });
    }
    const rawName = utf8Decoder.decode(bytesView.subarray(offset + 46, offset + 46 + nameLength));
    const isDirectory = rawName.endsWith("/");
    const normalized = normalizeEntryPath(rawName);
    if (!isDirectory && normalized.length > 0) {
      const collisionKey = normalized.toLowerCase();
      if (seenFiles.has(collisionKey)) {
        throw new PreviewError({ code: "word-limited-archive-paths" });
      }
      seenFiles.add(collisionKey);
    }
    const uncompressed = view.getUint32(offset + 24, true);
    if (uncompressed !== 0xffffffff) {
      declaredExpanded += uncompressed;
      if (declaredExpanded > maxExpanded || declaredExpanded > ratioCap) {
        throw new PreviewError({ code: "office-too-large-expanded" });
      }
    }
    offset = nextOffset;
  }
}
