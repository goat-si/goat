// CLR-safe Windows ZIP inspection and extraction helpers for verify-release-artifacts.ts.
// Primary path uses pwsh (preserving existing mock/runner contracts); on pwsh failure (such as
// .NET Internal CLR error 0x80131506 on Windows 11 ARM64 runners), inspection falls back to a
// pure-Node ZIP/ZIP64 Central Directory parser and extraction resets tempExtract and falls back
// to Windows' built-in bsdtar (%SystemRoot%\System32\tar.exe -xf). Zero external dependencies.
import { lstat, open, readdir } from "node:fs/promises";
import { join, win32 } from "node:path";
import type { CommandRunner } from "./release-types.ts";
import { removeTempTree } from "./temp-cleanup.ts";
import { validateWindowsZipListingLines } from "./verify-binary-format.ts";

const WIN_ZIP_LIST_PS =
  "Add-Type -AssemblyName System.IO.Compression.FileSystem; $z=[IO.Compression.ZipFile]::OpenRead($env:GOAT2_ZIP_PATH); try { foreach ($e in $z.Entries) { $m=(($e.ExternalAttributes -shr 16) -band 61440); $k=if ($m -eq 40960) {'L'} elseif ($e.FullName.EndsWith('/') -or $e.FullName.EndsWith('\\')) {'D'} else {'F'}; Write-Output \"$k`t$($e.FullName)\" } } finally { $z.Dispose() }";
const WIN_ZIP_EXPAND_PS =
  "Expand-Archive -LiteralPath $env:GOAT2_ZIP_PATH -DestinationPath $env:GOAT2_ZIP_DEST -Force";

const EOCD_SIG = 0x06054b50;
const ZIP64_LOCATOR_SIG = 0x07064b50;
const ZIP64_EOCD_SIG = 0x06064b50;
const CD_ENTRY_SIG = 0x02014b50;
const EOCD_MIN_SIZE = 22;
const EOCD_MAX_COMMENT = 65_535;
const ZIP64_LOCATOR_SIZE = 20;
const ZIP64_EOCD_MIN_SIZE = 56;
const CD_ENTRY_FIXED_SIZE = 46;
const MAX_CD_BYTES = 64 * 1024 * 1024;
const MAX_CD_ENTRIES = 500_000;
const DOS_ATTR_DIRECTORY = 0x0010;
const DOS_ATTR_REPARSE_POINT = 0x0400;
const UNIX_MODE_MASK = 0xf000;
const UNIX_MODE_DIR = 0x4000;
const UNIX_MODE_REG = 0x8000;
const UNIX_MODE_SYMLINK = 0xa000;
const GPBF_UTF8 = 0x0800;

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

function parseZip64Extra(
  extra: Buffer,
  needUncompressed: boolean,
  needCompressed: boolean,
  needOffset: boolean,
  needDisk: boolean,
): { readonly uncompressedSize?: bigint; readonly localHeaderOffset?: bigint; readonly diskStart?: number } | null {
  let pos = 0;
  while (pos + 4 <= extra.length) {
    const headerId = extra.readUInt16LE(pos);
    const dataSize = extra.readUInt16LE(pos + 2);
    pos += 4;
    if (pos + dataSize > extra.length) return null;
    if (headerId === 0x0001) {
      let cur = pos;
      const end = pos + dataSize;
      let uncompressedSize: bigint | undefined;
      let localHeaderOffset: bigint | undefined;
      let diskStart: number | undefined;
      if (needUncompressed) {
        if (cur + 8 > end) return null;
        uncompressedSize = extra.readBigUInt64LE(cur);
        cur += 8;
      }
      if (needCompressed) {
        if (cur + 8 > end) return null;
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
      return {
        ...(uncompressedSize !== undefined ? { uncompressedSize } : {}),
        ...(localHeaderOffset !== undefined ? { localHeaderOffset } : {}),
        ...(diskStart !== undefined ? { diskStart } : {}),
      };
    }
    pos += dataSize;
  }
  return null;
}

/** Pure-Node ZIP/ZIP64 Central Directory reader emitting `<kind>\t<fullName>` lines for validateWindowsZipListingLines. */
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
    const tail = Buffer.allocUnsafe(tailLen);
    const tailRead = await handle.read(tail, 0, tailLen, tailStart);
    if (tailRead.bytesRead < EOCD_MIN_SIZE) return { ok: false, error: "truncated ZIP tail" };

    let eocdPosInTail = -1;
    for (let i = tailRead.bytesRead - EOCD_MIN_SIZE; i >= 0; i -= 1) {
      if (tail.readUInt32LE(i) === EOCD_SIG && i + EOCD_MIN_SIZE + tail.readUInt16LE(i + 20) === tailRead.bytesRead) {
        eocdPosInTail = i;
        break;
      }
    }
    if (eocdPosInTail < 0) return { ok: false, error: "missing ZIP End of Central Directory record" };

    const eocdOffset = tailStart + eocdPosInTail;
    let diskNumber = tail.readUInt16LE(eocdPosInTail + 4);
    let cdStartDisk = tail.readUInt16LE(eocdPosInTail + 6);
    let diskEntries = tail.readUInt16LE(eocdPosInTail + 8);
    let totalEntries = tail.readUInt16LE(eocdPosInTail + 10);
    let cdSize = tail.readUInt32LE(eocdPosInTail + 12);
    let cdOffset = tail.readUInt32LE(eocdPosInTail + 16);
    let cdEndLimit = eocdOffset;

    const needsZip64 =
      diskNumber === 0xffff || cdStartDisk === 0xffff || diskEntries === 0xffff ||
      totalEntries === 0xffff || cdSize === 0xffffffff || cdOffset === 0xffffffff;
    if (needsZip64) {
      if (eocdOffset < ZIP64_LOCATOR_SIZE) return { ok: false, error: "truncated ZIP64 EOCD locator" };
      const locatorBuf = Buffer.allocUnsafe(ZIP64_LOCATOR_SIZE);
      const locRead = await handle.read(locatorBuf, 0, ZIP64_LOCATOR_SIZE, eocdOffset - ZIP64_LOCATOR_SIZE);
      if (locRead.bytesRead !== ZIP64_LOCATOR_SIZE || locatorBuf.readUInt32LE(0) !== ZIP64_LOCATOR_SIG) {
        return { ok: false, error: "missing ZIP64 EOCD locator" };
      }
      const zip64Disk = locatorBuf.readUInt32LE(4);
      const zip64OffsetBig = locatorBuf.readBigUInt64LE(8);
      const zip64TotalDisks = locatorBuf.readUInt32LE(16);
      const zip64Offset = toSafeNumber(zip64OffsetBig);
      if (zip64Disk !== 0 || zip64TotalDisks > 1 || zip64Offset === null || zip64Offset + ZIP64_EOCD_MIN_SIZE > eocdOffset - ZIP64_LOCATOR_SIZE) {
        return { ok: false, error: "invalid ZIP64 EOCD locator" };
      }
      const z64 = Buffer.allocUnsafe(ZIP64_EOCD_MIN_SIZE);
      const z64Read = await handle.read(z64, 0, ZIP64_EOCD_MIN_SIZE, zip64Offset);
      if (z64Read.bytesRead !== ZIP64_EOCD_MIN_SIZE || z64.readUInt32LE(0) !== ZIP64_EOCD_SIG) {
        return { ok: false, error: "invalid ZIP64 EOCD record" };
      }
      const recordSize = z64.readBigUInt64LE(4);
      if (recordSize < 44n || zip64OffsetBig + 12n + recordSize > BigInt(eocdOffset - ZIP64_LOCATOR_SIZE)) {
        return { ok: false, error: "corrupt ZIP64 EOCD size" };
      }
      diskNumber = z64.readUInt32LE(16);
      cdStartDisk = z64.readUInt32LE(20);
      const diskEntriesNum = toSafeNumber(z64.readBigUInt64LE(24));
      const totalEntriesNum = toSafeNumber(z64.readBigUInt64LE(32));
      const cdSizeNum = toSafeNumber(z64.readBigUInt64LE(40));
      const cdOffsetNum = toSafeNumber(z64.readBigUInt64LE(48));
      if (diskEntriesNum === null || totalEntriesNum === null || cdSizeNum === null || cdOffsetNum === null) {
        return { ok: false, error: "ZIP64 Central Directory bounds exceed safe integer range" };
      }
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

    const cdBuf = Buffer.allocUnsafe(cdSize);
    if (cdSize > 0) {
      const cdRead = await handle.read(cdBuf, 0, cdSize, cdOffset);
      if (cdRead.bytesRead !== cdSize) return { ok: false, error: "truncated ZIP Central Directory" };
    }

    const utf8Strict = new TextDecoder("utf-8", { fatal: true });
    const utf8Loose = new TextDecoder("utf-8", { fatal: false });
    const lines: string[] = [];
    let pos = 0;
    for (let idx = 0; idx < totalEntries; idx += 1) {
      if (pos + CD_ENTRY_FIXED_SIZE > cdBuf.length) {
        return { ok: false, error: `truncated Central Directory header at entry ${idx}` };
      }
      if (cdBuf.readUInt32LE(pos) !== CD_ENTRY_SIG) {
        return { ok: false, error: `invalid Central Directory signature at entry ${idx}` };
      }
      const flags = cdBuf.readUInt16LE(pos + 8);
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
      let fullName: string;
      try {
        fullName = (flags & GPBF_UTF8) !== 0 ? utf8Strict.decode(nameBytes) : utf8Loose.decode(nameBytes);
      } catch {
        return { ok: false, error: `invalid UTF-8 filename in Central Directory entry ${idx}` };
      }
      if (/[\0\r\n]/u.test(fullName)) {
        return { ok: false, error: `forbidden control character in ZIP entry ${idx}` };
      }

      const needZ64Uncomp = uncompressedSize32 === 0xffffffff;
      const needZ64Comp = compressedSize32 === 0xffffffff;
      const needZ64Offset = localHeaderOffset32 === 0xffffffff;
      const needZ64Disk = diskStart16 === 0xffff;
      let uncompressedSize = BigInt(uncompressedSize32);
      let localHeaderOffset = BigInt(localHeaderOffset32);
      let entryDiskStart = diskStart16;
      if (needZ64Uncomp || needZ64Comp || needZ64Offset || needZ64Disk) {
        const extraBuf = cdBuf.subarray(pos + CD_ENTRY_FIXED_SIZE + nameLen, pos + CD_ENTRY_FIXED_SIZE + nameLen + extraLen);
        const z64Extra = parseZip64Extra(extraBuf, needZ64Uncomp, needZ64Comp, needZ64Offset, needZ64Disk);
        if (z64Extra === null) return { ok: false, error: `missing ZIP64 extra field in entry ${idx}` };
        if (z64Extra.uncompressedSize !== undefined) uncompressedSize = z64Extra.uncompressedSize;
        if (z64Extra.localHeaderOffset !== undefined) localHeaderOffset = z64Extra.localHeaderOffset;
        if (z64Extra.diskStart !== undefined) entryDiskStart = z64Extra.diskStart;
      }
      if (entryDiskStart !== 0 || localHeaderOffset >= BigInt(cdOffset)) {
        return { ok: false, error: `invalid local header offset in ZIP entry ${idx}` };
      }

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
}): Promise<boolean> {
  const { cliPath, cliName, cliStem, runner, problems, checks } = params;
  const listRes = await runner("pwsh", ["-NoProfile", "-NonInteractive", "-Command", WIN_ZIP_LIST_PS], {
    env: { GOAT2_ZIP_PATH: cliPath },
  });
  if (listRes.exitCode === 0) {
    const lines = listRes.stdout.split(/\r?\n/u).filter((l) => l.length > 0);
    const safeToExtract = validateWindowsZipListingLines(lines, cliName, cliStem, problems);
    if (safeToExtract) checks.push(`${cliName}: zip entry types and paths`);
    return safeToExtract;
  }
  const pwshDetail = (listRes.stderr || listRes.stdout).trim() || `exit ${listRes.exitCode}`;
  const fallback = await listZipEntriesFromCentralDirectory(cliPath);
  if (!fallback.ok) {
    problems.push(`${cliName}: zip inspection failed: ${pwshDetail}; pure-Node ZIP fallback failed: ${fallback.error}`);
    return false;
  }
  const safeToExtract = validateWindowsZipListingLines(fallback.lines, cliName, cliStem, problems);
  if (safeToExtract) {
    checks.push(`${cliName}: zip entry types and paths (Node Central Directory fallback after pwsh failure)`);
  }
  return safeToExtract;
}

export async function extractWindowsZip(params: {
  readonly cliPath: string;
  readonly cliName: string;
  readonly tempExtract: string;
  readonly runner: CommandRunner;
  readonly problems: string[];
  readonly checks: string[];
}): Promise<boolean> {
  const { cliPath, cliName, tempExtract, runner, problems, checks } = params;
  const extractRes = await runner("pwsh", ["-NoProfile", "-NonInteractive", "-Command", WIN_ZIP_EXPAND_PS], {
    env: { GOAT2_ZIP_PATH: cliPath, GOAT2_ZIP_DEST: tempExtract },
  });
  if (extractRes.exitCode === 0) return true;

  const pwshDetail = (extractRes.stderr || extractRes.stdout).trim() || `exit ${extractRes.exitCode}`;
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
