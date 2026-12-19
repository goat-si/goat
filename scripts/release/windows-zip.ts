// CLR-safe Windows ZIP inspection and extraction helpers for verify-release-artifacts.ts.
// Primary path uses pwsh (preserving existing mock/runner contracts); on pwsh failure (such as
// .NET Internal CLR error 0x80131506 on Windows 11 ARM64 runners), inspection falls back to a
// hardened pure-Node ZIP/ZIP64 Central Directory + Local File Header validator and extraction
// validates the archive with that same parser, resets tempExtract, and falls back to Windows'
// built-in bsdtar (%SystemRoot%\System32\tar.exe -xf). Zero external dependencies.
import { lstat, open, readdir, type FileHandle } from "node:fs/promises";
import { join, win32 } from "node:path";
import type { CommandRunner } from "./release-types.ts";
import { removeTempTree } from "./temp-cleanup.ts";
import { validateWindowsZipListingLines } from "./verify-binary-format.ts";

const WIN_ZIP_LIST_PS =
  "Add-Type -AssemblyName System.IO.Compression.FileSystem; $z=[IO.Compression.ZipFile]::OpenRead($env:GOAT2_ZIP_PATH); try { foreach ($e in $z.Entries) { $m=(($e.ExternalAttributes -shr 16) -band 61440); $d=($e.ExternalAttributes -band 65535); $k=if ((($d -band 1024) -ne 0) -or ($m -eq 40960)) {'L'} elseif (($m -ne 0) -and ($m -ne 32768) -and ($m -ne 16384)) {'S'} elseif ($e.FullName.EndsWith('/') -or $e.FullName.EndsWith('\\')) {'D'} else {'F'}; Write-Output \"$k`t$($e.FullName)\" } } finally { $z.Dispose() }";
const WIN_ZIP_EXPAND_PS =
  "Expand-Archive -LiteralPath $env:GOAT2_ZIP_PATH -DestinationPath $env:GOAT2_ZIP_DEST -Force";

const EOCD_SIG = 0x06054b50;
const ZIP64_LOCATOR_SIG = 0x07064b50;
const ZIP64_EOCD_SIG = 0x06064b50;
const CD_ENTRY_SIG = 0x02014b50;
const LFH_SIG = 0x04034b50;
const EOCD_MIN_SIZE = 22;
const EOCD_MAX_COMMENT = 65_535;
const ZIP64_LOCATOR_SIZE = 20;
const ZIP64_EOCD_MIN_SIZE = 56;
const CD_ENTRY_FIXED_SIZE = 46;
const LFH_FIXED_SIZE = 30;
const MAX_CD_BYTES = 64 * 1024 * 1024;
const MAX_CD_ENTRIES = 500_000;
const DOS_ATTR_DIRECTORY = 0x0010;
const DOS_ATTR_REPARSE_POINT = 0x0400;
const UNIX_MODE_MASK = 0xf000;
const UNIX_MODE_DIR = 0x4000;
const UNIX_MODE_REG = 0x8000;
const UNIX_MODE_SYMLINK = 0xa000;
const GPBF_DATA_DESCRIPTOR = 0x0008;
const GPBF_UTF8 = 0x0800;
const EXTRA_ZIP64 = 0x0001;
const EXTRA_INFOZIP_UNICODE_PATH = 0x7075;

type ZipCentralDirectoryResult =
  | { readonly ok: true; readonly lines: readonly string[] }
  | { readonly ok: false; readonly error: string };

/** Resolves Windows' built-in bsdtar (%SystemRoot%\System32\tar.exe), avoiding Git Bash GNU tar. */
export function resolveWindowsBsdtarPath(
  hostPlatform: NodeJS.Platform = process.platform,
  env: Readonly<Record<string, string | undefined>> = process.env,
): string {
  if (hostPlatform === "win32") {
    const rawRoot = env["SystemRoot"] || env["SYSTEMROOT"] || env["WINDIR"] || "";
    const sysRoot = /^[A-Za-z]:[\\/]/u.test(rawRoot) ? rawRoot : "C:\\Windows";
    return win32.join(sysRoot, "System32", "tar.exe");
  }
  return "tar";
}

function toSafeNumber(value: bigint): number | null {
  if (value < 0n || value > BigInt(Number.MAX_SAFE_INTEGER)) return null;
  const num = Number(value);
  return Number.isSafeInteger(num) ? num : null;
}

async function readExact(handle: FileHandle, length: number, offset: number): Promise<Buffer | null> {
  if (length === 0) return Buffer.alloc(0);
  const buf = Buffer.allocUnsafe(length);
  let totalRead = 0;
  while (totalRead < length) {
    const { bytesRead } = await handle.read(buf, totalRead, length - totalRead, offset + totalRead);
    if (bytesRead === 0) return null;
    totalRead += bytesRead;
  }
  return buf;
}

function validateExtraFields(extra: Buffer, label: string): string | null {
  let pos = 0;
  while (pos < extra.length) {
    if (pos + 4 > extra.length) return `truncated extra field header in ${label}`;
    const headerId = extra.readUInt16LE(pos);
    const dataSize = extra.readUInt16LE(pos + 2);
    pos += 4;
    if (pos + dataSize > extra.length) return `truncated extra field 0x${headerId.toString(16)} in ${label}`;
    if (headerId === EXTRA_INFOZIP_UNICODE_PATH) {
      return `forbidden Info-ZIP Unicode Path (0x7075) extra field in ${label}`;
    }
    pos += dataSize;
  }
  return null;
}

function parseZip64Extra(
  extra: Buffer,
  needUncompressed: boolean,
  needCompressed: boolean,
  needOffset: boolean,
  needDisk: boolean,
): { readonly uncompressedSize?: bigint; readonly compressedSize?: bigint; readonly localHeaderOffset?: bigint; readonly diskStart?: number } | null {
  let pos = 0;
  while (pos + 4 <= extra.length) {
    const headerId = extra.readUInt16LE(pos);
    const dataSize = extra.readUInt16LE(pos + 2);
    pos += 4;
    if (pos + dataSize > extra.length) return null;
    if (headerId === EXTRA_ZIP64) {
      let cur = pos;
      const end = pos + dataSize;
      let uncompressedSize: bigint | undefined;
      let compressedSize: bigint | undefined;
      let localHeaderOffset: bigint | undefined;
      let diskStart: number | undefined;
      if (needUncompressed) {
        if (cur + 8 > end) return null;
        uncompressedSize = extra.readBigUInt64LE(cur);
        cur += 8;
      }
      if (needCompressed) {
        if (cur + 8 > end) return null;
        compressedSize = extra.readBigUInt64LE(cur);
        cur += 8;
      }
      if (needOffset) {
        if (cur + 8 > end) return null;
        localHeaderOffset = extra.readBigUInt64LE(cur);
        cur += 8;
      }
      if (needDisk) {
        if (cur + 4 > end) return null;
        diskStart = extra.readUInt32LE(cur);
        cur += 4;
      }
      if (cur !== end) return null;
      return {
        ...(uncompressedSize !== undefined ? { uncompressedSize } : {}),
        ...(compressedSize !== undefined ? { compressedSize } : {}),
        ...(localHeaderOffset !== undefined ? { localHeaderOffset } : {}),
        ...(diskStart !== undefined ? { diskStart } : {}),
      };
    }
    pos += dataSize;
  }
  return null;
}

function decodeZipEntryName(nameBytes: Buffer, flags: number, idx: number, utf8Strict: TextDecoder): { readonly ok: true; readonly name: string } | { readonly ok: false; readonly error: string } {
  let fullName: string;
  if ((flags & GPBF_UTF8) !== 0) {
    try {
      fullName = utf8Strict.decode(nameBytes);
    } catch {
      return { ok: false, error: `invalid UTF-8 filename in Central Directory entry ${idx}` };
    }
  } else {
    for (const byte of nameBytes) {
      if (byte >= 0x80) {
        return { ok: false, error: `non-ASCII filename without UTF-8 flag in Central Directory entry ${idx}` };
      }
    }
    fullName = nameBytes.toString("ascii");
  }
  if (/[\x00-\x1f\x7f]/u.test(fullName)) {
    return { ok: false, error: `forbidden control character in ZIP entry ${idx}` };
  }
  if (fullName.includes(":")) {
    return { ok: false, error: `forbidden ':' (drive letter or NTFS ADS) in ZIP entry ${idx}: ${fullName}` };
  }
  return { ok: true, name: fullName };
}

/** Pure-Node ZIP/ZIP64 Central Directory + Local File Header validator emitting `<kind>\t<fullName>` lines. */
export async function listZipEntriesFromCentralDirectory(zipPath: string): Promise<ZipCentralDirectoryResult> {
  let fileSize: number;
  try {
    const st = await lstat(zipPath);
    if (st.isSymbolicLink() || !st.isFile()) return { ok: false, error: "expected regular non-symlink zip file" };
    fileSize = st.size;
  } catch {
    return { ok: false, error: "zip file missing or unreadable" };
  }
  if (fileSize < EOCD_MIN_SIZE) return { ok: false, error: `file too small for ZIP EOCD (${fileSize} bytes)` };

  const handle = await open(zipPath, "r");
  try {
    const tailLen = Math.min(fileSize, EOCD_MIN_SIZE + EOCD_MAX_COMMENT);
    const tailStart = fileSize - tailLen;
    const tail = await readExact(handle, tailLen, tailStart);
    if (tail === null) return { ok: false, error: "truncated ZIP tail" };

    let eocdPosInTail = -1;
    for (let i = tail.length - EOCD_MIN_SIZE; i >= 0; i -= 1) {
      if (tail.readUInt32LE(i) === EOCD_SIG && i + EOCD_MIN_SIZE + tail.readUInt16LE(i + 20) === tail.length) {
        eocdPosInTail = i;
        break;
      }
    }
    if (eocdPosInTail < 0) return { ok: false, error: "missing ZIP End of Central Directory record" };

    const eocdOffset = tailStart + eocdPosInTail;
    const stdDiskNumber = tail.readUInt16LE(eocdPosInTail + 4);
    const stdCdStartDisk = tail.readUInt16LE(eocdPosInTail + 6);
    const stdDiskEntries = tail.readUInt16LE(eocdPosInTail + 8);
    const stdTotalEntries = tail.readUInt16LE(eocdPosInTail + 10);
    const stdCdSize = tail.readUInt32LE(eocdPosInTail + 12);
    const stdCdOffset = tail.readUInt32LE(eocdPosInTail + 16);

    let diskNumber = stdDiskNumber;
    let cdStartDisk = stdCdStartDisk;
    let diskEntries = stdDiskEntries;
    let totalEntries = stdTotalEntries;
    let cdSize = stdCdSize;
    let cdOffset = stdCdOffset;
    let cdEndLimit = eocdOffset;

    const needsZip64 =
      stdDiskNumber === 0xffff || stdCdStartDisk === 0xffff || stdDiskEntries === 0xffff ||
      stdTotalEntries === 0xffff || stdCdSize === 0xffffffff || stdCdOffset === 0xffffffff;
    const locatorBuf = eocdOffset >= ZIP64_LOCATOR_SIZE
      ? await readExact(handle, ZIP64_LOCATOR_SIZE, eocdOffset - ZIP64_LOCATOR_SIZE)
      : null;
    const hasZip64Locator = locatorBuf !== null && locatorBuf.readUInt32LE(0) === ZIP64_LOCATOR_SIG;

    if (needsZip64 || hasZip64Locator) {
      if (locatorBuf === null || !hasZip64Locator) {
        return { ok: false, error: "missing ZIP64 EOCD locator" };
      }
      const zip64Disk = locatorBuf.readUInt32LE(4);
      const zip64OffsetBig = locatorBuf.readBigUInt64LE(8);
      const zip64TotalDisks = locatorBuf.readUInt32LE(16);
      const zip64Offset = toSafeNumber(zip64OffsetBig);
      if (zip64Disk !== 0 || zip64TotalDisks > 1 || zip64Offset === null || zip64Offset + ZIP64_EOCD_MIN_SIZE > eocdOffset - ZIP64_LOCATOR_SIZE) {
        return { ok: false, error: "invalid ZIP64 EOCD locator" };
      }
      const z64 = await readExact(handle, ZIP64_EOCD_MIN_SIZE, zip64Offset);
      if (z64 === null || z64.readUInt32LE(0) !== ZIP64_EOCD_SIG) {
        return { ok: false, error: "invalid ZIP64 EOCD record" };
      }
      const recordSize = z64.readBigUInt64LE(4);
      if (recordSize < 44n || zip64OffsetBig + 12n + recordSize > BigInt(eocdOffset - ZIP64_LOCATOR_SIZE)) {
        return { ok: false, error: "corrupt ZIP64 EOCD size" };
      }
      const z64DiskNumber = z64.readUInt32LE(16);
      const z64CdStartDisk = z64.readUInt32LE(20);
      const z64DiskEntriesBig = z64.readBigUInt64LE(24);
      const z64TotalEntriesBig = z64.readBigUInt64LE(32);
      const z64CdSizeBig = z64.readBigUInt64LE(40);
      const z64CdOffsetBig = z64.readBigUInt64LE(48);

      // Every non-sentinel standard EOCD field must agree with ZIP64 EOCD to block dual-CD smuggling.
      if (
        (stdDiskNumber !== 0xffff && stdDiskNumber !== z64DiskNumber) ||
        (stdCdStartDisk !== 0xffff && stdCdStartDisk !== z64CdStartDisk) ||
        (stdDiskEntries !== 0xffff && BigInt(stdDiskEntries) !== z64DiskEntriesBig) ||
        (stdTotalEntries !== 0xffff && BigInt(stdTotalEntries) !== z64TotalEntriesBig) ||
        (stdCdSize !== 0xffffffff && BigInt(stdCdSize) !== z64CdSizeBig) ||
        (stdCdOffset !== 0xffffffff && BigInt(stdCdOffset) !== z64CdOffsetBig)
      ) {
        return { ok: false, error: "ZIP64 EOCD disagrees with standard EOCD fields" };
      }

      const diskEntriesNum = toSafeNumber(z64DiskEntriesBig);
      const totalEntriesNum = toSafeNumber(z64TotalEntriesBig);
      const cdSizeNum = toSafeNumber(z64CdSizeBig);
      const cdOffsetNum = toSafeNumber(z64CdOffsetBig);
      if (diskEntriesNum === null || totalEntriesNum === null || cdSizeNum === null || cdOffsetNum === null) {
        return { ok: false, error: "ZIP64 Central Directory bounds exceed safe integer range" };
      }
      diskNumber = z64DiskNumber;
      cdStartDisk = z64CdStartDisk;
      diskEntries = diskEntriesNum;
      totalEntries = totalEntriesNum;
      cdSize = cdSizeNum;
      cdOffset = cdOffsetNum;
      cdEndLimit = zip64Offset;
    }

    if (diskNumber !== 0 || cdStartDisk !== 0 || diskEntries !== totalEntries) {
      return { ok: false, error: "multi-disk or spanned ZIP archives are not supported" };
    }
    if (totalEntries > MAX_CD_ENTRIES) return { ok: false, error: `ZIP entry count exceeds limit (${totalEntries})` };
    if (cdSize > MAX_CD_BYTES) return { ok: false, error: `ZIP Central Directory size exceeds limit (${cdSize} bytes)` };
    if (cdOffset < 0 || cdOffset + cdSize > cdEndLimit) {
      return { ok: false, error: "ZIP Central Directory extends past EOCD boundary" };
    }

    const cdBuf = await readExact(handle, cdSize, cdOffset);
    if (cdBuf === null) return { ok: false, error: "truncated ZIP Central Directory" };

    const utf8Strict = new TextDecoder("utf-8", { fatal: true });
    const lines: string[] = [];
    const seenPaths = new Map<string, string>();
    const seenFiles = new Set<string>();
    const seenDirs = new Set<string>();
    let pos = 0;

    for (let idx = 0; idx < totalEntries; idx += 1) {
      if (pos + CD_ENTRY_FIXED_SIZE > cdBuf.length) {
        return { ok: false, error: `truncated Central Directory header at entry ${idx}` };
      }
      if (cdBuf.readUInt32LE(pos) !== CD_ENTRY_SIG) {
        return { ok: false, error: `invalid Central Directory signature at entry ${idx}` };
      }
      const flags = cdBuf.readUInt16LE(pos + 8);
      const method = cdBuf.readUInt16LE(pos + 10);
      const compressedSize32 = cdBuf.readUInt32LE(pos + 20);
      const uncompressedSize32 = cdBuf.readUInt32LE(pos + 24);
      const nameLen = cdBuf.readUInt16LE(pos + 28);
      const extraLen = cdBuf.readUInt16LE(pos + 30);
      const commentLen = cdBuf.readUInt16LE(pos + 32);
      const diskStart16 = cdBuf.readUInt16LE(pos + 34);
      const externalAttr = cdBuf.readUInt32LE(pos + 38);
      const localHeaderOffset32 = cdBuf.readUInt32LE(pos + 42);
      const entryEnd = pos + CD_ENTRY_FIXED_SIZE + nameLen + extraLen + commentLen;
      if (entryEnd > cdBuf.length) return { ok: false, error: `truncated Central Directory entry ${idx}` };
      if (nameLen === 0) return { ok: false, error: `empty filename in Central Directory entry ${idx}` };

      const nameBytes = cdBuf.subarray(pos + CD_ENTRY_FIXED_SIZE, pos + CD_ENTRY_FIXED_SIZE + nameLen);
      const decoded = decodeZipEntryName(nameBytes, flags, idx, utf8Strict);
      if (!decoded.ok) return decoded;
      const fullName = decoded.name;

      const cdExtraBuf = cdBuf.subarray(pos + CD_ENTRY_FIXED_SIZE + nameLen, pos + CD_ENTRY_FIXED_SIZE + nameLen + extraLen);
      const cdExtraErr = validateExtraFields(cdExtraBuf, `Central Directory entry ${idx}`);
      if (cdExtraErr !== null) return { ok: false, error: cdExtraErr };

      const needZ64Uncomp = uncompressedSize32 === 0xffffffff;
      const needZ64Comp = compressedSize32 === 0xffffffff;
      const needZ64Offset = localHeaderOffset32 === 0xffffffff;
      const needZ64Disk = diskStart16 === 0xffff;
      let uncompressedSize = BigInt(uncompressedSize32);
      let compressedSize = BigInt(compressedSize32);
      let localHeaderOffset = BigInt(localHeaderOffset32);
      let entryDiskStart = diskStart16;
      if (needZ64Uncomp || needZ64Comp || needZ64Offset || needZ64Disk) {
        const z64Extra = parseZip64Extra(cdExtraBuf, needZ64Uncomp, needZ64Comp, needZ64Offset, needZ64Disk);
        if (z64Extra === null) return { ok: false, error: `missing ZIP64 extra field in entry ${idx}` };
        if (z64Extra.uncompressedSize !== undefined) uncompressedSize = z64Extra.uncompressedSize;
        if (z64Extra.compressedSize !== undefined) compressedSize = z64Extra.compressedSize;
        if (z64Extra.localHeaderOffset !== undefined) localHeaderOffset = z64Extra.localHeaderOffset;
        if (z64Extra.diskStart !== undefined) entryDiskStart = z64Extra.diskStart;
      }
      const lfhOffsetNum = toSafeNumber(localHeaderOffset);
      if (entryDiskStart !== 0 || lfhOffsetNum === null || lfhOffsetNum + LFH_FIXED_SIZE > cdOffset) {
        return { ok: false, error: `invalid local header offset in ZIP entry ${idx}` };
      }

      // Verify Local File Header matches Central Directory (blocks LFH-vs-CD path & 0x7075 smuggling).
      const lfh = await readExact(handle, LFH_FIXED_SIZE, lfhOffsetNum);
      if (lfh === null || lfh.readUInt32LE(0) !== LFH_SIG) {
        return { ok: false, error: `invalid Local File Header signature at entry ${idx}` };
      }
      const lfhFlags = lfh.readUInt16LE(6);
      const lfhMethod = lfh.readUInt16LE(8);
      const lfhNameLen = lfh.readUInt16LE(26);
      const lfhExtraLen = lfh.readUInt16LE(28);
      const lfhDataStart = BigInt(lfhOffsetNum + LFH_FIXED_SIZE + lfhNameLen + lfhExtraLen);
      if (lfhDataStart > BigInt(cdOffset) || ((lfhFlags & GPBF_DATA_DESCRIPTOR) === 0 && lfhDataStart + compressedSize > BigInt(cdOffset))) {
        return { ok: false, error: `Local File Header bounds exceed Central Directory at entry ${idx}` };
      }
      if ((lfhFlags & GPBF_UTF8) !== (flags & GPBF_UTF8) || lfhMethod !== method || lfhNameLen !== nameLen) {
        return { ok: false, error: `Local File Header metadata mismatch at entry ${idx}` };
      }
      const lfhTail = await readExact(handle, lfhNameLen + lfhExtraLen, lfhOffsetNum + LFH_FIXED_SIZE);
      if (lfhTail === null) return { ok: false, error: `truncated Local File Header at entry ${idx}` };
      if (Buffer.compare(lfhTail.subarray(0, lfhNameLen), nameBytes) !== 0) {
        return { ok: false, error: `Local File Header filename disagrees with Central Directory at entry ${idx}` };
      }
      const lfhExtraErr = validateExtraFields(lfhTail.subarray(lfhNameLen), `Local File Header entry ${idx}`);
      if (lfhExtraErr !== null) return { ok: false, error: lfhExtraErr };

      const dosAttr = externalAttr & 0xffff;
      const unixMode = (externalAttr >>> 16) & UNIX_MODE_MASK;
      let kind: "F" | "D" | "L" | "S";
      if ((dosAttr & DOS_ATTR_REPARSE_POINT) !== 0 || unixMode === UNIX_MODE_SYMLINK) {
        kind = "L";
      } else if (unixMode !== 0 && unixMode !== UNIX_MODE_REG && unixMode !== UNIX_MODE_DIR) {
        kind = "S";
      } else if (fullName.endsWith("/") || fullName.endsWith("\\") || unixMode === UNIX_MODE_DIR || (dosAttr & DOS_ATTR_DIRECTORY) !== 0) {
        if (uncompressedSize > 0n) {
          return { ok: false, error: `directory entry ${fullName} has non-zero uncompressed size` };
        }
        kind = "D";
      } else {
        kind = "F";
      }

      // Reject duplicate, slash-variant, Windows case-colliding, and file-vs-directory conflicting entries.
      const normalized = fullName.replaceAll("\\", "/").replace(/\/+$/u, "");
      if (normalized.length === 0 || normalized.includes("//")) {
        return { ok: false, error: `malformed ZIP entry path at entry ${idx}: ${fullName}` };
      }
      const lowerKey = normalized.toLowerCase();
      const prior = seenPaths.get(lowerKey);
      if (prior !== undefined) {
        return { ok: false, error: `duplicate or colliding ZIP entry ${fullName} conflicts with ${prior}` };
      }
      seenPaths.set(lowerKey, fullName);
      if (kind === "D") {
        if (seenFiles.has(lowerKey)) return { ok: false, error: `directory entry ${fullName} conflicts with file entry` };
        seenDirs.add(lowerKey);
      } else {
        if (seenDirs.has(lowerKey)) return { ok: false, error: `file entry ${fullName} conflicts with directory entry` };
        seenFiles.add(lowerKey);
      }
      const segments = lowerKey.split("/");
      for (let s = 1; s < segments.length; s += 1) {
        const ancestor = segments.slice(0, s).join("/");
        if (seenFiles.has(ancestor)) {
          return { ok: false, error: `ZIP entry ${fullName} traverses through file entry ${ancestor}` };
        }
        seenDirs.add(ancestor);
      }

      lines.push(`${kind}\t${fullName}`);
      pos = entryEnd;
    }
    if (pos !== cdBuf.length) {
      return { ok: false, error: `unexpected trailing bytes in ZIP Central Directory (${cdBuf.length - pos} bytes)` };
    }
    return { ok: true, lines };
  } finally {
    await handle.close();
  }
}

async function resetEmptyExtractDir(dir: string): Promise<void> {
  for (const entry of await readdir(dir)) {
    await removeTempTree(join(dir, entry));
  }
}

export async function inspectWindowsZip(params: {
  readonly cliPath: string;
  readonly cliName: string;
  readonly cliStem: string;
  readonly runner: CommandRunner;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<{ readonly safeToExtract: boolean; readonly validatedByNode: boolean }> {
  const { cliPath, cliName, cliStem, runner, problems, checks } = params;
  const listRes = await runner("pwsh", ["-NoProfile", "-NonInteractive", "-Command", WIN_ZIP_LIST_PS], {
    env: { GOAT2_ZIP_PATH: cliPath },
  });
  if (listRes.exitCode === 0) {
    const lines = listRes.stdout.split(/\r?\n/u).filter((l) => l.length > 0);
    const safeToExtract = validateWindowsZipListingLines(lines, cliName, cliStem, problems);
    if (safeToExtract) checks.push(`${cliName}: zip entry types and paths`);
    return { safeToExtract, validatedByNode: false };
  }
  const pwshDetail = (listRes.stderr || listRes.stdout).trim() || `exit ${listRes.exitCode}`;
  const fallback = await listZipEntriesFromCentralDirectory(cliPath);
  if (!fallback.ok) {
    problems.push(`${cliName}: zip inspection failed: ${pwshDetail}; pure-Node ZIP fallback failed: ${fallback.error}`);
    return { safeToExtract: false, validatedByNode: true };
  }
  const safeToExtract = validateWindowsZipListingLines(fallback.lines, cliName, cliStem, problems);
  if (safeToExtract) {
    checks.push(`${cliName}: zip entry types and paths (Node Central Directory fallback after pwsh failure)`);
  }
  return { safeToExtract, validatedByNode: true };
}

export async function extractWindowsZip(params: {
  readonly cliPath: string;
  readonly cliName: string;
  readonly cliStem: string;
  readonly tempExtract: string;
  readonly validatedByNode: boolean;
  readonly runner: CommandRunner;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<boolean> {
  const { cliPath, cliName, cliStem, tempExtract, validatedByNode, runner, problems, checks } = params;
  const extractRes = await runner("pwsh", ["-NoProfile", "-NonInteractive", "-Command", WIN_ZIP_EXPAND_PS], {
    env: { GOAT2_ZIP_PATH: cliPath, GOAT2_ZIP_DEST: tempExtract },
  });
  if (extractRes.exitCode === 0) return true;

  const pwshDetail = (extractRes.stderr || extractRes.stdout).trim() || `exit ${extractRes.exitCode}`;
  // Never hand an archive to bsdtar without passing the hardened pure-Node ZIP/LFH validator first
  // (closes any cross-parser differential if pwsh listing succeeded and Expand-Archive later crashed).
  if (!validatedByNode) {
    const precheck = await listZipEntriesFromCentralDirectory(cliPath);
    if (!precheck.ok) {
      problems.push(`${cliName}: extraction failed: pwsh: ${pwshDetail}; pre-bsdtar ZIP validation failed: ${precheck.error}`);
      return false;
    }
    if (!validateWindowsZipListingLines(precheck.lines, cliName, cliStem, problems)) {
      return false;
    }
  }

  try {
    await resetEmptyExtractDir(tempExtract);
  } catch (error) {
    const resetDetail = error instanceof Error ? error.message : String(error);
    problems.push(`${cliName}: extraction failed: pwsh: ${pwshDetail}; failed to reset temp extract dir before tar fallback: ${resetDetail}`);
    return false;
  }

  const bsdtar = resolveWindowsBsdtarPath();
  const tarRes = await runner(bsdtar, ["-xf", cliPath, "-C", tempExtract]);
  if (tarRes.exitCode !== 0) {
    const tarDetail = (tarRes.stderr || tarRes.stdout).trim() || `exit ${tarRes.exitCode}`;
    problems.push(`${cliName}: extraction failed: pwsh: ${pwshDetail}; tar fallback (${bsdtar}): ${tarDetail}`);
    return false;
  }
  checks.push(`${cliName}: extracted via Windows bsdtar fallback after pwsh failure`);
  return true;
}
