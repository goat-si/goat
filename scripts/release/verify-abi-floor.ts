// Pure-Node fail-closed ABI floor and import-table verifiers for GOAT 2 release artifacts
// (zero external dependencies; uses targeted header/section reads so 200+ MB binaries never load into RAM).
import { lstat, open, readdir, stat, type FileHandle } from "node:fs/promises";
import { join, relative, sep } from "node:path";

export type ElfArch = "x64" | "arm64";
export type PeMachine = "x86" | "x64" | "arm64";
export type MachOArch = "arm64" | "x64" | "unknown";

export const LINUX_MAX_GLIBC_VERSION: readonly [number, number] = [2, 28];
export const LINUX_MAX_GLIBC_VERSION_STRING = "2.28";
export const LINUX_MAX_GLIBCXX_VERSION: readonly [number, number, number] = [3, 4, 25];
export const LINUX_MAX_GLIBCXX_VERSION_STRING = "3.4.25";
export const LINUX_MAX_CXXABI_VERSION: readonly [number, number, number] = [1, 3, 11];
export const LINUX_MAX_CXXABI_VERSION_STRING = "1.3.11";
export const MACOS_MAX_MINOS_VERSION: readonly [number, number] = [13, 5];
export const MACOS_MAX_MINOS_VERSION_STRING = "13.5";
// Upstream Node.js v26.x darwin-arm64 official binary ships with LC_BUILD_VERSION minos 13.5 (sdk 15.5);
// The desktop app declares the same minimum, so every bundled binary must run on macOS 13.5.
export const MACOS_SERVER_NODE_MAX_MINOS_VERSION: readonly [number, number] = [13, 5];
export const MACOS_SERVER_NODE_MAX_MINOS_VERSION_STRING = "13.5";

export const WINDOWS_RUST_FORBIDDEN_HARD_IMPORTS: readonly string[] = [
  "vcruntime140.dll", "vcruntime140_1.dll", "msvcp140.dll", "msvcp140_1.dll",
  "concrt140.dll", "directml.dll", "d3d12.dll", "dxgi.dll",
] as const;
export const WINDOWS_ORT_FORBIDDEN_HARD_IMPORTS: readonly string[] = ["directml.dll", "d3d12.dll"] as const;

const ALLOWED_MACHO_DYLIB_PREFIXES = ["/System/", "/usr/lib/", "@rpath/", "@loader_path/", "@executable_path/"] as const;
const MAX_METADATA_READ_BYTES = 32 * 1024 * 1024;
const MACHO_CPU_TYPE_ARM64 = 0x0100000c;
const MACHO_CPU_TYPE_X86_64 = 0x01000007;
const KNOWN_MACHO_CPU_TYPES = new Set([MACHO_CPU_TYPE_ARM64, MACHO_CPU_TYPE_X86_64, 0x0200000c, 0x7, 0xc, 0x12, 0x01000012]);

/** Compare dotted numeric version tuples, treating omitted trailing components as 0. */
export function compareVersionTuples(a: readonly number[], b: readonly number[]): number {
  const len = Math.max(a.length, b.length);
  for (let i = 0; i < len; i += 1) {
    const av = a[i] ?? 0;
    const bv = b[i] ?? 0;
    if (av !== bv) return av < bv ? -1 : 1;
  }
  return 0;
}

/** Parse a symbol version tag such as "GLIBC_2.28" with prefix "GLIBC_" into a numeric tuple, or null if invalid. */
export function parseSymbolVersion(versionStr: string, prefix: string): number[] | null {
  if (!versionStr.startsWith(prefix)) return null;
  const raw = versionStr.slice(prefix.length);
  if (!/^\d+(?:\.\d+)*$/u.test(raw)) return null;
  const parts = raw.split(".").map((s) => Number.parseInt(s, 10));
  return parts.some((p) => !Number.isSafeInteger(p) || p < 0) ? null : parts;
}

async function statRegularNonSymlink(filePath: string): Promise<{ readonly ok: true; readonly size: number } | { readonly ok: false; readonly error: string }> {
  try {
    const st = await lstat(filePath);
    if (st.isSymbolicLink() || !st.isFile()) return { ok: false, error: "expected regular non-symlink file" };
    return { ok: true, size: st.size };
  } catch {
    return { ok: false, error: "file missing or unreadable" };
  }
}

async function readExactAt(handle: FileHandle, offset: number, length: number, fileSize: number, label: string): Promise<{ readonly ok: true; readonly buf: Buffer } | { readonly ok: false; readonly error: string }> {
  if (!Number.isSafeInteger(offset) || !Number.isSafeInteger(length) || offset < 0 || length < 0) return { ok: false, error: `invalid read bounds for ${label}` };
  if (length > MAX_METADATA_READ_BYTES) return { ok: false, error: `${label} exceeds metadata read limit (${length} bytes)` };
  if (offset + length > fileSize) return { ok: false, error: `truncated ${label} (need ${offset + length} bytes, file size ${fileSize})` };
  const buf = Buffer.alloc(length);
  let totalRead = 0;
  while (totalRead < length) {
    const { bytesRead } = await handle.read(buf, totalRead, length - totalRead, offset + totalRead);
    if (bytesRead === 0) return { ok: false, error: `unexpected EOF reading ${label}` };
    totalRead += bytesRead;
  }
  return { ok: true, buf };
}

function readCString(buf: Buffer, offset: number, maxLen = 4096): string | null {
  if (!Number.isSafeInteger(offset) || offset < 0 || offset >= buf.length) return null;
  const end = buf.indexOf(0, offset);
  return end === -1 || end > Math.min(buf.length, offset + maxLen) ? null : buf.subarray(offset, end).toString("utf8");
}

function toSafeOffset(value: bigint, maxVal: number): number | null {
  return value < 0n || value > BigInt(maxVal) ? null : Number(value);
}

async function collectMatchingFiles(
  rootDir: string, label: string, problems: string[], minSize: number, peekBytes: number,
  matchesHeader: (hdr: Buffer, size: number) => boolean,
): Promise<Array<{ readonly filePath: string; readonly relPath: string }> | null> {
  try {
    if (!(await stat(rootDir)).isDirectory()) throw new Error(`expected directory at ${rootDir}`);
  } catch (error) {
    problems.push(`${label}: cannot scan directory ${rootDir}: ${error instanceof Error ? error.message : String(error)}`);
    return null;
  }
  const files: string[] = [];
  async function visit(dir: string): Promise<void> {
    const entries = await readdir(dir, { withFileTypes: true });
    entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    for (const entry of entries) {
      if (entry.isSymbolicLink()) continue;
      const fullPath = join(dir, entry.name);
      if (entry.isDirectory()) await visit(fullPath);
      else if (entry.isFile()) files.push(fullPath);
    }
  }
  await visit(rootDir);
  const matched: Array<{ readonly filePath: string; readonly relPath: string }> = [];
  const peekBuf = Buffer.alloc(peekBytes);
  for (const filePath of files) {
    const st = await statRegularNonSymlink(filePath);
    if (!st.ok || st.size < minSize) continue;
    const handle = await open(filePath, "r");
    let ok = false;
    try {
      const { bytesRead } = await handle.read(peekBuf, 0, Math.min(st.size, peekBytes), 0);
      ok = bytesRead >= minSize && matchesHeader(peekBuf.subarray(0, bytesRead), st.size);
    } finally {
      await handle.close();
    }
    if (ok) matched.push({ filePath, relPath: relative(rootDir, filePath).split(sep).join("/") });
  }
  return matched;
}

// --- Linux ELF64 ABI Floor Inspector ---

const PT_LOAD = 1;
const PT_DYNAMIC = 2;
const SHT_STRTAB = 3;
const SHT_DYNAMIC = 6;
const SHT_NOBITS = 8;
const SHT_GNU_VERNEED = 0x6ffffffe;
const DT_NULL = 0n;
const DT_NEEDED = 1n;
const DT_STRTAB = 5n;
const DT_STRSZ = 10n;
const DT_VERNEED = 0x6ffffffen;
const DT_VERNEEDNUM = 0x6fffffffn;

export interface ElfAbiSuccess {
  readonly ok: true; readonly arch: ElfArch; readonly neededLibs: readonly string[];
  readonly versionsByLib: Readonly<Record<string, readonly string[]>>;
  readonly maxGlibc: string | null; readonly maxGlibcxx: string | null; readonly maxCxxabi: string | null;
}
export type ElfAbiResult = ElfAbiSuccess | { readonly ok: false; readonly error: string };
export interface LinuxAbiLimits { readonly maxGlibc?: readonly number[] | undefined; readonly maxGlibcxx?: readonly number[] | undefined; readonly maxCxxabi?: readonly number[] | undefined; }
export type ElfFloorCheckResult = ElfAbiSuccess | { readonly ok: false; readonly error: string; readonly arch?: ElfArch | undefined; readonly maxGlibc?: string | null | undefined; readonly maxGlibcxx?: string | null | undefined; readonly maxCxxabi?: string | null | undefined };
export interface ElfFloorAuditEntry { readonly relPath: string; readonly arch: ElfArch; readonly maxGlibc: string | null; readonly maxGlibcxx: string | null; readonly maxCxxabi: string | null; readonly ok: boolean; readonly error?: string | undefined; }

function parseVerneedBuffer(verneedBuf: Buffer, strtab: Buffer, verneedCount: number, versionsByLib: Map<string, string[]>): string | null {
  let cur = 0;
  const maxEntries = verneedCount > 0 ? verneedCount : Math.floor(verneedBuf.length / 16) + 1;
  for (let i = 0; i < maxEntries; i += 1) {
    if (cur + 16 > verneedBuf.length) return "truncated ELF verneed entry";
    const vnVersion = verneedBuf.readUInt16LE(cur);
    const vnCnt = verneedBuf.readUInt16LE(cur + 2);
    const vnFile = verneedBuf.readUInt32LE(cur + 4);
    const vnAux = verneedBuf.readUInt32LE(cur + 8);
    const vnNext = verneedBuf.readUInt32LE(cur + 12);
    if (vnVersion !== 1) return `unsupported ELF verneed entry version ${vnVersion}`;
    const libName = readCString(strtab, vnFile);
    if (libName === null) return `invalid ELF verneed library string offset ${vnFile}`;
    let list = versionsByLib.get(libName);
    if (list === undefined) { list = []; versionsByLib.set(libName, list); }
    if (vnCnt > 0) {
      if (vnAux < 16) return `invalid ELF verneed vn_aux offset ${vnAux}`;
      let aux = cur + vnAux;
      for (let j = 0; j < vnCnt; j += 1) {
        if (aux + 16 > verneedBuf.length) return "truncated ELF vernaux entry";
        const vnaName = verneedBuf.readUInt32LE(aux + 8);
        const vnaNext = verneedBuf.readUInt32LE(aux + 12);
        const verName = readCString(strtab, vnaName);
        if (verName === null) return `invalid ELF vernaux string offset ${vnaName}`;
        if (!list.includes(verName)) list.push(verName);
        if (j < vnCnt - 1) {
          if (vnaNext === 0 || aux + vnaNext <= aux || aux + vnaNext > verneedBuf.length) return "invalid ELF vernaux vna_next chain";
          aux += vnaNext;
        }
      }
    }
    if (verneedCount > 0 ? i < verneedCount - 1 : vnNext !== 0) {
      if (vnNext === 0 || cur + vnNext <= cur || cur + vnNext > verneedBuf.length) return "invalid ELF verneed vn_next chain";
      cur += vnNext;
    } else if (verneedCount === 0) break;
  }
  return null;
}

function summarizeElfMaxVersions(versionsByLib: ReadonlyMap<string, readonly string[]>) {
  let glibc: { tuple: number[]; tag: string } | null = null;
  let glibcxx: { tuple: number[]; tag: string } | null = null;
  let cxxabi: { tuple: number[]; tag: string } | null = null;
  for (const versions of versionsByLib.values()) {
    for (const ver of versions) {
      const g = parseSymbolVersion(ver, "GLIBC_");
      if (g !== null && (glibc === null || compareVersionTuples(g, glibc.tuple) > 0)) glibc = { tuple: g, tag: ver.slice(6) };
      const gx = parseSymbolVersion(ver, "GLIBCXX_");
      if (gx !== null && (glibcxx === null || compareVersionTuples(gx, glibcxx.tuple) > 0)) glibcxx = { tuple: gx, tag: ver.slice(8) };
      const cx = parseSymbolVersion(ver, "CXXABI_");
      if (cx !== null && (cxxabi === null || compareVersionTuples(cx, cxxabi.tuple) > 0)) cxxabi = { tuple: cx, tag: ver.slice(7) };
    }
  }
  return { maxGlibc: glibc?.tag ?? null, maxGlibcxx: glibcxx?.tag ?? null, maxCxxabi: cxxabi?.tag ?? null };
}

function scanDynamicTable(dynBuf: Buffer) {
  const neededOffs: bigint[] = [];
  let strtabVa: bigint | null = null;
  let strsz = 0;
  let verneedVa: bigint | null = null;
  let verneedNum = 0;
  for (let off = 0; off + 16 <= dynBuf.length; off += 16) {
    const dTag = dynBuf.readBigInt64LE(off);
    const dVal = dynBuf.readBigUInt64LE(off + 8);
    if (dTag === DT_NULL) break;
    if (dTag === DT_NEEDED) neededOffs.push(dVal);
    else if (dTag === DT_STRTAB) strtabVa = dVal;
    else if (dTag === DT_STRSZ) strsz = dVal <= BigInt(Number.MAX_SAFE_INTEGER) ? Number(dVal) : -1;
    else if (dTag === DT_VERNEED) verneedVa = dVal;
    else if (dTag === DT_VERNEEDNUM) verneedNum = Number(dVal);
  }
  return { neededOffs, strtabVa, strsz, verneedVa, verneedNum };
}

function extractNeededFromOffsets(offsets: readonly bigint[], strtab: Buffer, neededLibs: string[]): string | null {
  for (const off of offsets) {
    const strOff = toSafeOffset(off, strtab.length);
    const libName = strOff === null ? null : readCString(strtab, strOff);
    if (libName === null) return `invalid DT_NEEDED string offset ${off.toString()}`;
    if (!neededLibs.includes(libName)) neededLibs.push(libName);
  }
  return null;
}

async function parseElfFromSections(handle: FileHandle, fileSize: number, shoff: number, shentsize: number, shnum: number) {
  if (shentsize < 64) return { ok: false as const, error: `invalid ELF64 e_shentsize ${shentsize}` };
  let realShnum = shnum;
  if (realShnum === 0) {
    const sh0 = await readExactAt(handle, shoff, 64, fileSize, "ELF section 0");
    if (!sh0.ok) return sh0;
    const ext = toSafeOffset(sh0.buf.readBigUInt64LE(32), 65536);
    if (ext === null || ext === 0) return { ok: false as const, error: "invalid extended ELF section count" };
    realShnum = ext;
  }
  if (realShnum > 65535) return { ok: false as const, error: `excessive ELF section count ${realShnum}` };
  const shTable = await readExactAt(handle, shoff, realShnum * shentsize, fileSize, "ELF section header table");
  if (!shTable.ok) return shTable;

  const sections: Array<{ readonly shType: number; readonly shOffset: number; readonly shSize: number; readonly shLink: number; readonly shInfo: number }> = [];
  for (let i = 0; i < realShnum; i += 1) {
    const off = i * shentsize;
    const shType = shTable.buf.readUInt32LE(off + 4);
    // SHT_NOBITS holds no file bytes, so its offset may lie past EOF (Go's static .noptrbss in goat2-pen).
    const shOffset = shType === SHT_NOBITS ? 0 : toSafeOffset(shTable.buf.readBigUInt64LE(off + 24), fileSize);
    const rawSize = shTable.buf.readBigUInt64LE(off + 32);
    const shSize = shType === SHT_NOBITS ? 0 : toSafeOffset(rawSize, fileSize);
    if (shOffset === null || shSize === null) return { ok: false as const, error: `ELF section ${i} offset/size exceeds file size` };
    sections.push({ shType, shOffset, shSize, shLink: shTable.buf.readUInt32LE(off + 40), shInfo: shTable.buf.readUInt32LE(off + 44) });
  }
  const strtabCache = new Map<number, Buffer>();
  const loadStrtab = async (idx: number, ctx: string) => {
    const cached = strtabCache.get(idx);
    if (cached !== undefined) return { ok: true as const, buf: cached };
    const sec = sections[idx];
    if (sec === undefined || sec.shType !== SHT_STRTAB) return { ok: false as const, error: `${ctx} sh_link ${idx} does not reference SHT_STRTAB` };
    const read = await readExactAt(handle, sec.shOffset, sec.shSize, fileSize, `${ctx} string table`);
    if (!read.ok) return read;
    strtabCache.set(idx, read.buf);
    return { ok: true as const, buf: read.buf };
  };
  const neededLibs: string[] = [];
  const versionsByLib = new Map<string, string[]>();
  let hasDtVerneed = false;
  let hasVerneedSection = false;
  for (const sec of sections) {
    if (sec.shType === SHT_DYNAMIC && sec.shSize > 0) {
      const dynRead = await readExactAt(handle, sec.shOffset, sec.shSize, fileSize, "ELF SHT_DYNAMIC");
      if (!dynRead.ok) return dynRead;
      const strRes = await loadStrtab(sec.shLink, "SHT_DYNAMIC");
      if (!strRes.ok) return strRes;
      const dyn = scanDynamicTable(dynRead.buf);
      if (dyn.verneedVa !== null) hasDtVerneed = true;
      const err = extractNeededFromOffsets(dyn.neededOffs, strRes.buf, neededLibs);
      if (err !== null) return { ok: false as const, error: err };
    } else if (sec.shType === SHT_GNU_VERNEED && sec.shSize > 0) {
      hasVerneedSection = true;
      const vnRead = await readExactAt(handle, sec.shOffset, sec.shSize, fileSize, "ELF SHT_GNU_verneed");
      if (!vnRead.ok) return vnRead;
      const strRes = await loadStrtab(sec.shLink, "SHT_GNU_verneed");
      if (!strRes.ok) return strRes;
      const err = parseVerneedBuffer(vnRead.buf, strRes.buf, sec.shInfo, versionsByLib);
      if (err !== null) return { ok: false as const, error: err };
    }
  }
  if (hasDtVerneed && !hasVerneedSection) return { ok: false as const, error: "ELF references DT_VERNEED without SHT_GNU_verneed section" };
  return { ok: true as const, neededLibs, versionsByLib };
}

async function parseElfFromProgramHeaders(handle: FileHandle, fileSize: number, phoff: number, phentsize: number, phnum: number) {
  if (phnum === 0 || phoff === 0) return { ok: true as const, neededLibs: [] as string[], versionsByLib: new Map<string, string[]>() };
  if (phentsize < 56 || phnum > 1024) return { ok: false as const, error: `invalid ELF64 program header table (${phentsize}x${phnum})` };
  const phRead = await readExactAt(handle, phoff, phnum * phentsize, fileSize, "ELF program header table");
  if (!phRead.ok) return phRead;

  const loads: Array<{ readonly pVaddr: bigint; readonly pOffset: bigint; readonly pFilesz: bigint }> = [];
  let dynOff: number | null = null;
  let dynSz = 0;
  for (let i = 0; i < phnum; i += 1) {
    const off = i * phentsize;
    const pType = phRead.buf.readUInt32LE(off);
    const pOffset = phRead.buf.readBigUInt64LE(off + 8);
    const pVaddr = phRead.buf.readBigUInt64LE(off + 16);
    const pFilesz = phRead.buf.readBigUInt64LE(off + 32);
    if (pType === PT_LOAD) loads.push({ pVaddr, pOffset, pFilesz });
    else if (pType === PT_DYNAMIC) {
      dynOff = toSafeOffset(pOffset, fileSize);
      dynSz = toSafeOffset(pFilesz, fileSize) ?? -1;
      if (dynOff === null || dynSz < 0) return { ok: false as const, error: "ELF PT_DYNAMIC exceeds file size" };
    }
  }
  if (dynOff === null || dynSz === 0) return { ok: true as const, neededLibs: [] as string[], versionsByLib: new Map<string, string[]>() };
  const dynRead = await readExactAt(handle, dynOff, dynSz, fileSize, "ELF PT_DYNAMIC");
  if (!dynRead.ok) return dynRead;
  const dyn = scanDynamicTable(dynRead.buf);
  if (dyn.strtabVa === null || dyn.strsz <= 0 || dyn.strsz > fileSize) {
    if (dyn.neededOffs.length > 0 || dyn.verneedVa !== null) return { ok: false as const, error: "ELF PT_DYNAMIC missing DT_STRTAB/DT_STRSZ" };
    return { ok: true as const, neededLibs: [] as string[], versionsByLib: new Map<string, string[]>() };
  }
  const vaddrToOff = (va: bigint) => {
    for (const seg of loads) if (va >= seg.pVaddr && va < seg.pVaddr + seg.pFilesz) return toSafeOffset(seg.pOffset + (va - seg.pVaddr), fileSize);
    return null;
  };
  const strOff = vaddrToOff(dyn.strtabVa);
  if (strOff === null) return { ok: false as const, error: "invalid ELF DT_STRTAB vaddr" };
  const strRead = await readExactAt(handle, strOff, dyn.strsz, fileSize, "ELF DT_STRTAB");
  if (!strRead.ok) return strRead;
  const neededLibs: string[] = [];
  const neededErr = extractNeededFromOffsets(dyn.neededOffs, strRead.buf, neededLibs);
  if (neededErr !== null) return { ok: false as const, error: neededErr };
  const versionsByLib = new Map<string, string[]>();
  if (dyn.verneedVa !== null && dyn.verneedNum > 0) {
    const vnOff = vaddrToOff(dyn.verneedVa);
    if (vnOff === null) return { ok: false as const, error: "invalid ELF DT_VERNEED vaddr" };
    const vnRead = await readExactAt(handle, vnOff, Math.min(fileSize - vnOff, MAX_METADATA_READ_BYTES), fileSize, "ELF DT_VERNEED");
    if (!vnRead.ok) return vnRead;
    const err = parseVerneedBuffer(vnRead.buf, strRead.buf, dyn.verneedNum, versionsByLib);
    if (err !== null) return { ok: false as const, error: err };
  }
  return { ok: true as const, neededLibs, versionsByLib };
}

/** Inspect an ELF64 little-endian binary's architecture, DT_NEEDED libs, and SHT_GNU_verneed symbol versions. */
export async function inspectElfAbi(filePath: string): Promise<ElfAbiResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  if (st.size < 64) return { ok: false, error: `file too small for ELF64 header (${st.size} bytes)` };
  const handle = await open(filePath, "r");
  try {
    const hdrRead = await readExactAt(handle, 0, 64, st.size, "ELF64 header");
    if (!hdrRead.ok) return hdrRead;
    const hdr = hdrRead.buf;
    if (hdr.readUInt8(0) !== 0x7f || hdr.readUInt8(1) !== 0x45 || hdr.readUInt8(2) !== 0x4c || hdr.readUInt8(3) !== 0x46) return { ok: false, error: "missing ELF magic (\\x7fELF)" };
    if (hdr.readUInt8(4) !== 2) return { ok: false, error: `unsupported ELF class ${hdr.readUInt8(4)} (expected 64-bit class 2)` };
    if (hdr.readUInt8(5) !== 1) return { ok: false, error: `unsupported ELF endianness ${hdr.readUInt8(5)} (expected little-endian 1)` };
    const machine = hdr.readUInt16LE(18);
    const arch: ElfArch | null = machine === 0x3e ? "x64" : machine === 0xb7 ? "arm64" : null;
    if (arch === null) return { ok: false, error: `unsupported ELF e_machine 0x${machine.toString(16)}` };
    const phoff = toSafeOffset(hdr.readBigUInt64LE(32), st.size);
    const shoff = toSafeOffset(hdr.readBigUInt64LE(40), st.size);
    if (phoff === null || shoff === null) return { ok: false, error: "ELF header table offset exceeds file size" };
    const parsed = shoff > 0
      ? await parseElfFromSections(handle, st.size, shoff, hdr.readUInt16LE(58), hdr.readUInt16LE(60))
      : await parseElfFromProgramHeaders(handle, st.size, phoff, hdr.readUInt16LE(54), hdr.readUInt16LE(56));
    if (!parsed.ok) return parsed;
    const versionsObj: Record<string, readonly string[]> = {};
    for (const [lib, vers] of parsed.versionsByLib.entries()) versionsObj[lib] = vers;
    return { ok: true, arch, neededLibs: parsed.neededLibs, versionsByLib: versionsObj, ...summarizeElfMaxVersions(parsed.versionsByLib) };
  } finally {
    await handle.close();
  }
}

/** Fail-closed ELF64 ABI floor check against GLIBC, GLIBCXX, CXXABI ceilings and expected architecture. */
export async function checkElfAbiFloor(filePath: string, expectedArch?: ElfArch, limits?: LinuxAbiLimits): Promise<ElfFloorCheckResult> {
  const abi = await inspectElfAbi(filePath);
  if (!abi.ok) return { ok: false, error: abi.error };
  const failures: string[] = [];
  if (expectedArch !== undefined && abi.arch !== expectedArch) failures.push(`ELF arch mismatch (expected ${expectedArch}, got ${abi.arch})`);
  const specs = [
    { prefix: "GLIBC_", label: "GLIBC", limit: limits?.maxGlibc ?? LINUX_MAX_GLIBC_VERSION },
    { prefix: "GLIBCXX_", label: "GLIBCXX", limit: limits?.maxGlibcxx ?? LINUX_MAX_GLIBCXX_VERSION },
    { prefix: "CXXABI_", label: "CXXABI", limit: limits?.maxCxxabi ?? LINUX_MAX_CXXABI_VERSION },
  ] as const;
  for (const [lib, versions] of Object.entries(abi.versionsByLib)) {
    for (const ver of versions) {
      for (const spec of specs) {
        if (!ver.startsWith(spec.prefix)) continue;
        const parsed = parseSymbolVersion(ver, spec.prefix);
        if (parsed === null) failures.push(`unparseable ${spec.label} version tag ${JSON.stringify(ver)} (required by ${lib})`);
        else if (compareVersionTuples(parsed, spec.limit) > 0) failures.push(`${ver} (${lib}) exceeds max ${spec.label} ${spec.limit.join(".")}`);
      }
    }
  }
  return failures.length > 0
    ? { ok: false, error: failures.join("; "), arch: abi.arch, maxGlibc: abi.maxGlibc, maxGlibcxx: abi.maxGlibcxx, maxCxxabi: abi.maxCxxabi }
    : abi;
}

/** Walk a Linux artifact tree, inspecting every ELF found (skipping symlinks) and failing closed if 0 ELFs exist. */
export async function auditLinuxTreeElfFloors(params: {
  readonly rootDir: string; readonly label: string; readonly arch: ElfArch;
  readonly problems: string[]; readonly checks: string[]; readonly limits?: LinuxAbiLimits | undefined;
}): Promise<readonly ElfFloorAuditEntry[]> {
  const candidates = await collectMatchingFiles(params.rootDir, params.label, params.problems, 4, 4,
    (h) => h.readUInt8(0) === 0x7f && h.readUInt8(1) === 0x45 && h.readUInt8(2) === 0x4c && h.readUInt8(3) === 0x46);
  if (candidates === null) return [];
  const entries: ElfFloorAuditEntry[] = [];
  for (const { filePath, relPath } of candidates) {
    const res = await checkElfAbiFloor(filePath, params.arch, params.limits);
    if (res.ok) {
      entries.push({ relPath, arch: res.arch, maxGlibc: res.maxGlibc, maxGlibcxx: res.maxGlibcxx, maxCxxabi: res.maxCxxabi, ok: true });
      const cxx = res.maxCxxabi !== null ? `, CXXABI=${res.maxCxxabi}` : "";
      params.checks.push(`${params.label}: ELF floor OK (${relPath}: GLIBC=${res.maxGlibc ?? "static"}, GLIBCXX=${res.maxGlibcxx ?? "none"}${cxx})`);
    } else {
      entries.push({ relPath, arch: res.arch ?? params.arch, maxGlibc: res.maxGlibc ?? null, maxGlibcxx: res.maxGlibcxx ?? null, maxCxxabi: res.maxCxxabi ?? null, ok: false, error: res.error });
      params.problems.push(`${params.label}: ${relPath}: ${res.error}`);
    }
  }
  if (entries.length === 0) params.problems.push(`${params.label}: no ELF binaries found under ${params.rootDir}`);
  return entries;
}

// --- macOS Mach-O ABI Floor & Dylib Inspector ---

const LC_LOAD_DYLIB = 0x0c;
const LC_LOAD_WEAK_DYLIB = 0x80000018;
const LC_RPATH = 0x8000001c;
const LC_REEXPORT_DYLIB = 0x8000001f;
const LC_LOAD_UPWARD_DYLIB = 0x80000023;
const LC_VERSION_MIN_MACOSX = 0x24;
const LC_BUILD_VERSION = 0x32;
const DYLIB_LOAD_COMMANDS = new Set([LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB, LC_LOAD_UPWARD_DYLIB]);

export interface MachOSliceAbi { readonly arch: MachOArch; readonly cputype: number; readonly platform: number | null; readonly minos: string | null; readonly sdk: string | null; readonly dylibs: readonly string[]; readonly rpaths: readonly string[]; }
export type MachOAbiResult =
  | { readonly ok: true; readonly format: "macho64" | "fat"; readonly slices: readonly MachOSliceAbi[]; readonly maxMinos: string | null; readonly dylibs: readonly string[]; readonly rpaths: readonly string[] }
  | { readonly ok: false; readonly error: string };
export interface MachOFloorAuditEntry { readonly relPath: string; readonly format: "macho64" | "fat"; readonly maxMinos: string | null; readonly dylibs: readonly string[]; readonly ok: boolean; readonly error?: string | undefined; }

const readU32 = (buf: Buffer, off: number, le: boolean) => (le ? buf.readUInt32LE(off) : buf.readUInt32BE(off));
const readU64 = (buf: Buffer, off: number, le: boolean) => (le ? buf.readBigUInt64LE(off) : buf.readBigUInt64BE(off));
const parseDottedVersion = (s: string) => (/^\d+(?:\.\d+)*$/u.test(s) ? s.split(".").map((n) => Number.parseInt(n, 10)) : null);

function decodeMachOPackedVersion(packed: number): { readonly str: string; readonly tuple: number[] } {
  const major = (packed >>> 16) & 0xffff;
  const minor = (packed >>> 8) & 0xff;
  const patch = packed & 0xff;
  const tuple = patch === 0 ? [major, minor] : [major, minor, patch];
  return { str: tuple.join("."), tuple };
}

async function parseMachO64Slice(handle: FileHandle, sliceOff: number, sliceLimit: number, fileSize: number, expectedCpu?: number) {
  const endBound = Math.min(fileSize, sliceOff + sliceLimit);
  if (sliceOff + 32 > endBound) return { ok: false as const, error: "truncated Mach-O 64-bit header" };
  const hdrRead = await readExactAt(handle, sliceOff, 32, endBound, "Mach-O 64-bit header");
  if (!hdrRead.ok) return hdrRead;
  const hdr = hdrRead.buf;
  const magicLe = hdr.readUInt32LE(0);
  const magicBe = hdr.readUInt32BE(0);
  if (magicLe !== 0xfeedfacf && magicBe !== 0xfeedfacf) return { ok: false as const, error: `unsupported Mach-O slice magic 0x${magicBe.toString(16).padStart(8, "0")}` };
  const isLe = magicLe === 0xfeedfacf;
  const cputype = readU32(hdr, 4, isLe);
  if (expectedCpu !== undefined && cputype !== expectedCpu) return { ok: false as const, error: `Mach-O fat arch cputype 0x${expectedCpu.toString(16)} mismatches slice cputype 0x${cputype.toString(16)}` };
  const ncmds = readU32(hdr, 16, isLe);
  const sizeofcmds = readU32(hdr, 20, isLe);
  if (ncmds > 16384 || sizeofcmds > MAX_METADATA_READ_BYTES || sliceOff + 32 + sizeofcmds > endBound) return { ok: false as const, error: "invalid or truncated Mach-O load commands" };
  const lcRead = await readExactAt(handle, sliceOff + 32, sizeofcmds, endBound, "Mach-O load commands");
  if (!lcRead.ok) return lcRead;
  const lc = lcRead.buf;

  let platform: number | null = null;
  let minos: { str: string; tuple: number[] } | null = null;
  let sdk: string | null = null;
  const dylibs: string[] = [];
  const rpaths: string[] = [];
  let pos = 0;
  for (let i = 0; i < ncmds; i += 1) {
    if (pos + 8 > lc.length) return { ok: false as const, error: `truncated Mach-O load command ${i}` };
    const cmd = readU32(lc, pos, isLe);
    const cmdsize = readU32(lc, pos + 4, isLe);
    if (cmdsize < 8 || pos + cmdsize > lc.length) return { ok: false as const, error: `invalid Mach-O load command size ${cmdsize} at index ${i}` };
    if (cmd === LC_BUILD_VERSION || cmd === LC_VERSION_MIN_MACOSX) {
      const isBuild = cmd === LC_BUILD_VERSION;
      if (cmdsize < (isBuild ? 24 : 16)) return { ok: false as const, error: "truncated Mach-O version load command" };
      platform = isBuild ? readU32(lc, pos + 8, isLe) : (platform ?? 1);
      const minosDec = decodeMachOPackedVersion(readU32(lc, pos + (isBuild ? 12 : 8), isLe));
      const sdkDec = decodeMachOPackedVersion(readU32(lc, pos + (isBuild ? 16 : 12), isLe));
      if (minos === null || compareVersionTuples(minosDec.tuple, minos.tuple) > 0) { minos = minosDec; sdk = sdkDec.str; }
    } else if (DYLIB_LOAD_COMMANDS.has(cmd) || cmd === LC_RPATH) {
      const hdrMin = cmd === LC_RPATH ? 12 : 24;
      if (cmdsize < hdrMin) return { ok: false as const, error: "truncated Mach-O path load command" };
      const strOff = readU32(lc, pos + 8, isLe);
      const val = strOff >= hdrMin && strOff < cmdsize ? readCString(lc.subarray(pos, pos + cmdsize), strOff) : null;
      if (val === null || val.length === 0) return { ok: false as const, error: "invalid Mach-O load command path string" };
      const target = cmd === LC_RPATH ? rpaths : dylibs;
      if (!target.includes(val)) target.push(val);
    }
    pos += cmdsize;
  }
  const arch: MachOArch = cputype === MACHO_CPU_TYPE_ARM64 ? "arm64" : cputype === MACHO_CPU_TYPE_X86_64 ? "x64" : "unknown";
  return { ok: true as const, slice: { arch, cputype, platform, minos: minos?.str ?? null, sdk, dylibs, rpaths } };
}

/** Inspect thin 64-bit or fat/universal Mach-O headers and load commands using targeted reads. */
export async function inspectMachOAbi(filePath: string): Promise<MachOAbiResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  if (st.size < 8) return { ok: false, error: `file too small for Mach-O header (${st.size} bytes)` };
  const handle = await open(filePath, "r");
  try {
    const hdrRead = await readExactAt(handle, 0, 8, st.size, "Mach-O magic header");
    if (!hdrRead.ok) return hdrRead;
    const magicBe = hdrRead.buf.readUInt32BE(0);
    const magicLe = hdrRead.buf.readUInt32LE(0);
    if (magicLe === 0xfeedfacf || magicBe === 0xfeedfacf) {
      const res = await parseMachO64Slice(handle, 0, st.size, st.size);
      return !res.ok ? res : { ok: true, format: "macho64", slices: [res.slice], maxMinos: res.slice.minos, dylibs: res.slice.dylibs, rpaths: res.slice.rpaths };
    }
    const isFatBe = magicBe === 0xcafebabe || magicBe === 0xcafebabf;
    const isFatLe = magicBe === 0xbebafeca || magicBe === 0xbfbafeca;
    if (!isFatBe && !isFatLe) return { ok: false, error: `unrecognized Mach-O magic 0x${magicBe.toString(16).padStart(8, "0")}` };
    const isFat64 = magicBe === 0xcafebabf || magicBe === 0xbfbafeca;
    const entrySize = isFat64 ? 32 : 20;
    const nfat = isFatBe ? hdrRead.buf.readUInt32BE(4) : hdrRead.buf.readUInt32LE(4);
    if (nfat === 0 || nfat > 64) return { ok: false, error: `invalid Mach-O fat slice count ${nfat}` };
    const fatRead = await readExactAt(handle, 8, nfat * entrySize, st.size, "Mach-O fat arch table");
    if (!fatRead.ok) return fatRead;
    const slices: MachOSliceAbi[] = [];
    const dylibs: string[] = [];
    const rpaths: string[] = [];
    let bestMinos: { str: string; tuple: number[] } | null = null;
    for (let i = 0; i < nfat; i += 1) {
      const off = i * entrySize;
      const cpu = readU32(fatRead.buf, off, !isFatBe);
      const sOff = isFat64 ? toSafeOffset(readU64(fatRead.buf, off + 8, !isFatBe), st.size) : readU32(fatRead.buf, off + 8, !isFatBe);
      const sSize = isFat64 ? toSafeOffset(readU64(fatRead.buf, off + 16, !isFatBe), st.size) : readU32(fatRead.buf, off + 12, !isFatBe);
      if (sOff === null || sSize === null || sOff + sSize > st.size) return { ok: false, error: `Mach-O fat slice ${i} exceeds file bounds` };
      const res = await parseMachO64Slice(handle, sOff, sSize, st.size, cpu);
      if (!res.ok) return res;
      slices.push(res.slice);
      for (const d of res.slice.dylibs) if (!dylibs.includes(d)) dylibs.push(d);
      for (const r of res.slice.rpaths) if (!rpaths.includes(r)) rpaths.push(r);
      if (res.slice.minos !== null) {
        const tuple = parseDottedVersion(res.slice.minos);
        if (tuple !== null && (bestMinos === null || compareVersionTuples(tuple, bestMinos.tuple) > 0)) bestMinos = { str: res.slice.minos, tuple };
      }
    }
    return { ok: true, format: "fat", slices, maxMinos: bestMinos?.str ?? null, dylibs, rpaths };
  } finally {
    await handle.close();
  }
}

function isMachOCandidateHeader(hdr: Buffer, size: number): boolean {
  const be = hdr.readUInt32BE(0);
  const le = hdr.readUInt32LE(0);
  if (le === 0xfeedfacf || be === 0xfeedfacf || le === 0xfeedface || be === 0xfeedface) return true;
  const isFatBe = be === 0xcafebabe || be === 0xcafebabf;
  if (!isFatBe && be !== 0xbebafeca && be !== 0xbfbafeca) return false;
  const nfat = isFatBe ? hdr.readUInt32BE(4) : hdr.readUInt32LE(4);
  const entrySize = be === 0xcafebabf || be === 0xbfbafeca ? 32 : 20;
  if (nfat === 0 || nfat > 64 || 8 + nfat * entrySize > size || hdr.length < 12) return false;
  // Distinguishes fat Mach-O binaries from Java .class files that also begin with 0xcafebabe.
  return KNOWN_MACHO_CPU_TYPES.has(isFatBe ? hdr.readUInt32BE(8) : hdr.readUInt32LE(8));
}

/** Walk a macOS bundle/directory and fail closed on minos > limit, missing minos, non-system dylibs, or 0 Mach-Os. */
export async function auditMacTreeMachOFloors(params: {
  readonly rootDir: string; readonly label: string; readonly maxMinos?: readonly number[] | undefined;
  readonly perPathMaxMinos?: Readonly<Record<string, readonly number[]>> | undefined;
  readonly problems: string[]; readonly checks: string[];
}): Promise<readonly MachOFloorAuditEntry[]> {
  const candidates = await collectMatchingFiles(params.rootDir, params.label, params.problems, 8, 40, isMachOCandidateHeader);
  if (candidates === null) return [];
  const defaultMaxLimit = params.maxMinos ?? MACOS_MAX_MINOS_VERSION;
  const entries: MachOFloorAuditEntry[] = [];
  for (const { filePath, relPath } of candidates) {
    const maxLimit = params.perPathMaxMinos?.[relPath] ?? defaultMaxLimit;
    const info = await inspectMachOAbi(filePath);
    if (!info.ok) {
      entries.push({ relPath, format: "macho64", maxMinos: null, dylibs: [], ok: false, error: info.error });
      params.problems.push(`${params.label}: ${relPath}: ${info.error}`);
      continue;
    }
    const failures: string[] = [];
    for (const slice of info.slices) {
      if (slice.minos === null) failures.push(`slice ${slice.arch} missing LC_BUILD_VERSION / LC_VERSION_MIN_MACOSX`);
      else {
        const tuple = parseDottedVersion(slice.minos);
        if (tuple === null) failures.push(`slice ${slice.arch} has unparseable minos ${JSON.stringify(slice.minos)}`);
        else if (compareVersionTuples(tuple, maxLimit) > 0) failures.push(`slice ${slice.arch} minos ${slice.minos} exceeds max ${maxLimit.join(".")}`);
      }
      for (const dep of slice.dylibs) {
        if (!ALLOWED_MACHO_DYLIB_PREFIXES.some((p) => dep.startsWith(p))) failures.push(`slice ${slice.arch} has disallowed non-system dylib load path ${JSON.stringify(dep)}`);
      }
    }
    if (failures.length > 0) {
      const error = failures.join("; ");
      entries.push({ relPath, format: info.format, maxMinos: info.maxMinos, dylibs: info.dylibs, ok: false, error });
      params.problems.push(`${params.label}: ${relPath}: ${error}`);
    } else {
      entries.push({ relPath, format: info.format, maxMinos: info.maxMinos, dylibs: info.dylibs, ok: true });
      params.checks.push(`${params.label}: Mach-O floor OK (${relPath}: ${info.format}, minos=${info.maxMinos ?? "unknown"}, dylibs=${info.dylibs.length})`);
    }
  }
  if (entries.length === 0) params.problems.push(`${params.label}: no Mach-O binaries found under ${params.rootDir}`);
  return entries;
}

// --- Windows PE32 / PE32+ Import Table Inspector ---

export type PeImportResult =
  | { readonly ok: true; readonly machine: PeMachine; readonly importedDlls: readonly string[]; readonly importedDllsLower: readonly string[] }
  | { readonly ok: false; readonly error: string };
interface PeSection { readonly virtualAddress: number; readonly sizeOfRawData: number; readonly pointerToRawData: number; }

function peRvaToFileOffset(rva: number, sections: readonly PeSection[], fileSize: number): number | null {
  if (rva === 0) return null;
  for (const sec of sections) {
    if (sec.pointerToRawData === 0 || sec.sizeOfRawData === 0) continue;
    const rel = rva - sec.virtualAddress;
    if (rel >= 0 && rel < sec.sizeOfRawData && sec.pointerToRawData + rel < fileSize) return sec.pointerToRawData + rel;
  }
  const first = sections[0];
  return first !== undefined && rva < first.virtualAddress && rva < fileSize ? rva : null;
}

/** Inspect a PE32 / PE32+ binary's COFF machine and IMAGE_DIRECTORY_ENTRY_IMPORT DLL names via targeted reads. */
export async function inspectPeImports(filePath: string): Promise<PeImportResult> {
  const st = await statRegularNonSymlink(filePath);
  if (!st.ok) return st;
  const fileSize = st.size;
  if (fileSize < 64) return { ok: false, error: `file too small for PE DOS header (${fileSize} bytes)` };
  const handle = await open(filePath, "r");
  try {
    const dosRead = await readExactAt(handle, 0, 64, fileSize, "PE DOS header");
    if (!dosRead.ok) return dosRead;
    if (dosRead.buf.readUInt8(0) !== 0x4d || dosRead.buf.readUInt8(1) !== 0x5a) return { ok: false, error: "missing DOS MZ header (0x4d 0x5a)" };
    const eLfanew = dosRead.buf.readUInt32LE(60);
    if (eLfanew < 64 || eLfanew + 24 > fileSize) return { ok: false, error: `invalid PE e_lfanew offset ${eLfanew}` };
    const peRead = await readExactAt(handle, eLfanew, 24, fileSize, "PE COFF header");
    if (!peRead.ok) return peRead;
    const pe = peRead.buf;
    if (pe.readUInt32BE(0) !== 0x50450000) return { ok: false, error: "missing PE\\0\\0 signature at e_lfanew" };
    const rawMachine = pe.readUInt16LE(4);
    const machine: PeMachine | null = rawMachine === 0x014c ? "x86" : rawMachine === 0x8664 ? "x64" : rawMachine === 0xaa64 ? "arm64" : null;
    if (machine === null) return { ok: false, error: `unsupported PE COFF Machine 0x${rawMachine.toString(16)}` };
    const numSections = pe.readUInt16LE(6);
    const optSize = pe.readUInt16LE(20);
    if (numSections > 96 || optSize < 96 || eLfanew + 24 + optSize + numSections * 40 > fileSize) return { ok: false, error: "invalid or truncated PE headers" };
    const hdrRead = await readExactAt(handle, eLfanew + 24, optSize + numSections * 40, fileSize, "PE optional & section headers");
    if (!hdrRead.ok) return hdrRead;
    const hdr = hdrRead.buf;
    const optMagic = hdr.readUInt16LE(0);
    if (optMagic !== 0x010b && optMagic !== 0x020b) return { ok: false, error: `unsupported PE OptionalHeader magic 0x${optMagic.toString(16)}` };
    const numRvaOff = optMagic === 0x010b ? 92 : 108;
    const dataDirOff = optMagic === 0x010b ? 96 : 112;
    if (optSize < numRvaOff + 4) return { ok: false, error: "PE optional header missing NumberOfRvaAndSizes" };
    const numRvas = Math.min(hdr.readUInt32LE(numRvaOff), 16);
    const sections: PeSection[] = [];
    for (let i = 0; i < numSections; i += 1) {
      const off = optSize + i * 40;
      sections.push({ virtualAddress: hdr.readUInt32LE(off + 12), sizeOfRawData: hdr.readUInt32LE(off + 16), pointerToRawData: hdr.readUInt32LE(off + 20) });
    }
    if (numRvas <= 1 || dataDirOff + 16 > optSize) return { ok: true, machine, importedDlls: [], importedDllsLower: [] };
    const importRva = hdr.readUInt32LE(dataDirOff + 8);
    if (importRva === 0) return { ok: true, machine, importedDlls: [], importedDllsLower: [] };
    const importOff = peRvaToFileOffset(importRva, sections, fileSize);
    if (importOff === null) return { ok: false, error: `invalid PE IMAGE_DIRECTORY_ENTRY_IMPORT RVA 0x${importRva.toString(16)}` };

    const importedDlls: string[] = [];
    const importedDllsLower: string[] = [];
    const seen = new Set<string>();
    let pageOffset = -1;
    let pageBuf: Buffer = Buffer.alloc(0);
    const readDllNameAt = async (fileOffset: number): Promise<string | null> => {
      const maxRead = Math.min(512, fileSize - fileOffset);
      if (maxRead <= 0) return null;
      if (pageOffset === -1 || fileOffset < pageOffset || fileOffset + maxRead > pageOffset + pageBuf.length) {
        const chunk = await readExactAt(handle, fileOffset, Math.min(4096, fileSize - fileOffset), fileSize, "PE import DLL name");
        if (!chunk.ok) return null;
        pageOffset = fileOffset;
        pageBuf = chunk.buf;
      }
      return readCString(pageBuf, fileOffset - pageOffset, 512);
    };

    let descPos = importOff;
    let count = 0;
    let done = false;
    while (!done && count < 4096 && descPos + 20 <= fileSize) {
      const toRead = Math.min(4080, Math.floor((fileSize - descPos) / 20) * 20);
      if (toRead < 20) break;
      const chunk = await readExactAt(handle, descPos, toRead, fileSize, "PE import descriptors");
      if (!chunk.ok) return chunk;
      for (let off = 0; off + 20 <= chunk.buf.length; off += 20) {
        const nameRva = chunk.buf.readUInt32LE(off + 12);
        if (chunk.buf.readUInt32LE(off) === 0 && chunk.buf.readUInt32LE(off + 4) === 0 && chunk.buf.readUInt32LE(off + 8) === 0 && nameRva === 0 && chunk.buf.readUInt32LE(off + 16) === 0) {
          done = true;
          break;
        }
        if (nameRva === 0) return { ok: false, error: "PE import descriptor has zero Name RVA" };
        const nameOff = peRvaToFileOffset(nameRva, sections, fileSize);
        if (nameOff === null) return { ok: false, error: `invalid PE import DLL name RVA 0x${nameRva.toString(16)}` };
        const dllName = await readDllNameAt(nameOff);
        if (dllName === null || dllName.length === 0) return { ok: false, error: `unterminated PE import DLL name at RVA 0x${nameRva.toString(16)}` };
        const lower = dllName.toLowerCase();
        if (!seen.has(lower)) { seen.add(lower); importedDlls.push(dllName); importedDllsLower.push(lower); }
        count += 1;
        if (count >= 4096) break;
      }
      descPos += toRead;
    }
    return done ? { ok: true, machine, importedDlls, importedDllsLower } : { ok: false, error: "unterminated PE IMAGE_DIRECTORY_ENTRY_IMPORT table" };
  } finally {
    await handle.close();
  }
}

/** Fail-closed audit of a Windows PE binary against expected machine and forbidden hard-imported DLLs. */
export async function auditWindowsPeForbiddenImports(params: {
  readonly filePath: string; readonly relLabel: string; readonly expectedMachine?: PeMachine | undefined;
  readonly forbiddenDlls: readonly string[]; readonly problems: string[]; readonly checks: string[];
}): Promise<boolean> {
  const res = await inspectPeImports(params.filePath);
  if (!res.ok) { params.problems.push(`${params.relLabel}: ${res.error}`); return false; }
  let ok = true;
  if (params.expectedMachine !== undefined && res.machine !== params.expectedMachine) {
    params.problems.push(`${params.relLabel}: PE machine mismatch (expected ${params.expectedMachine}, got ${res.machine})`);
    ok = false;
  }
  const forbidden = new Set(params.forbiddenDlls.map((d) => d.toLowerCase()));
  const matched = res.importedDlls.filter((_, i) => forbidden.has(res.importedDllsLower[i] ?? ""));
  if (matched.length > 0) { params.problems.push(`${params.relLabel}: forbidden hard PE import(s): ${matched.join(", ")}`); ok = false; }
  if (ok) params.checks.push(`${params.relLabel}: PE imports OK (${res.machine}, ${res.importedDlls.length} hard DLL(s), 0 forbidden)`);
  return ok;
}

// --- Synthetic Binary Fixture Builders ---

/** Build a minimal valid ELF64 LE binary with DT_NEEDED entries and SHT_GNU_verneed symbol versions. */
export function buildSyntheticElfWithVerneed(options: { readonly arch: ElfArch; readonly neededLibs?: readonly string[] | undefined; readonly versionsByLib?: Readonly<Record<string, readonly string[]>> | undefined }): Buffer {
  const neededLibs = options.neededLibs ?? [];
  const verneedEntries = Object.entries(options.versionsByLib ?? {}).filter(([, v]) => v.length > 0);
  const strParts: Buffer[] = [Buffer.from([0])];
  let strLen = 1;
  const strOffsets = new Map<string, number>();
  const intern = (text: string): number => {
    const existing = strOffsets.get(text);
    if (existing !== undefined) return existing;
    const enc = Buffer.from(`${text}\0`, "utf8");
    strOffsets.set(text, strLen); strParts.push(enc); strLen += enc.length;
    return strLen - enc.length;
  };
  for (const lib of neededLibs) intern(lib);
  for (const [lib, vers] of verneedEntries) { intern(lib); for (const v of vers) intern(v); }
  const strtab = Buffer.concat(strParts);
  const dynBuf = Buffer.alloc((neededLibs.length + 1) * 16);
  for (let i = 0; i < neededLibs.length; i += 1) {
    const lib = neededLibs[i];
    if (lib !== undefined) { dynBuf.writeBigInt64LE(DT_NEEDED, i * 16); dynBuf.writeBigUInt64LE(BigInt(intern(lib)), i * 16 + 8); }
  }
  const verneedBuf = Buffer.alloc(verneedEntries.reduce((acc, [, v]) => acc + 16 + v.length * 16, 0));
  let vnCur = 0;
  let verIdx = 2;
  for (let i = 0; i < verneedEntries.length; i += 1) {
    const entry = verneedEntries[i];
    if (entry === undefined) continue;
    const [lib, vers] = entry;
    const entryBytes = 16 + vers.length * 16;
    verneedBuf.writeUInt16LE(1, vnCur); verneedBuf.writeUInt16LE(vers.length, vnCur + 2);
    verneedBuf.writeUInt32LE(intern(lib), vnCur + 4); verneedBuf.writeUInt32LE(16, vnCur + 8);
    verneedBuf.writeUInt32LE(i < verneedEntries.length - 1 ? entryBytes : 0, vnCur + 12);
    for (let j = 0; j < vers.length; j += 1) {
      const ver = vers[j];
      if (ver === undefined) continue;
      const aux = vnCur + 16 + j * 16;
      verneedBuf.writeUInt16LE(verIdx++, aux + 6); verneedBuf.writeUInt32LE(intern(ver), aux + 8); verneedBuf.writeUInt32LE(j < vers.length - 1 ? 16 : 0, aux + 12);
    }
    vnCur += entryBytes;
  }
  const hasDyn = neededLibs.length > 0 || verneedEntries.length > 0;
  const strtabOff = 64;
  const dynOff = strtabOff + strtab.length;
  const vnOff = dynOff + (hasDyn ? dynBuf.length : 0);
  const shoff = Math.ceil((vnOff + verneedBuf.length) / 8) * 8;
  const shnum = 2 + (hasDyn ? 1 : 0) + (verneedEntries.length > 0 ? 1 : 0);
  const out = Buffer.alloc(shoff + shnum * 64);
  out.write("\x7fELF", 0, "ascii");
  out.writeUInt8(2, 4); out.writeUInt8(1, 5); out.writeUInt8(1, 6); out.writeUInt16LE(3, 16);
  out.writeUInt16LE(options.arch === "x64" ? 0x3e : 0xb7, 18); out.writeUInt32LE(1, 20); out.writeBigUInt64LE(BigInt(shoff), 40);
  out.writeUInt16LE(64, 52); out.writeUInt16LE(56, 54); out.writeUInt16LE(64, 58); out.writeUInt16LE(shnum, 60);
  strtab.copy(out, strtabOff);
  if (hasDyn) dynBuf.copy(out, dynOff);
  if (verneedBuf.length > 0) verneedBuf.copy(out, vnOff);
  let shIdx = 1;
  const writeSh = (t: number, o: number, s: number, l: number, info: number, es: number) => {
    const p = shoff + shIdx * 64;
    out.writeUInt32LE(t, p + 4); out.writeBigUInt64LE(BigInt(o), p + 24); out.writeBigUInt64LE(BigInt(s), p + 32);
    out.writeUInt32LE(l, p + 40); out.writeUInt32LE(info, p + 44); out.writeBigUInt64LE(8n, p + 48); out.writeBigUInt64LE(BigInt(es), p + 56);
    shIdx += 1;
  };
  writeSh(SHT_STRTAB, strtabOff, strtab.length, 0, 0, 0);
  if (hasDyn) writeSh(SHT_DYNAMIC, dynOff, dynBuf.length, 1, 0, 16);
  if (verneedEntries.length > 0) writeSh(SHT_GNU_VERNEED, vnOff, verneedBuf.length, 1, verneedEntries.length, 0);
  return out;
}

function packMachOVersion(version: string | readonly number[]): number {
  const parts = typeof version === "string" ? (parseDottedVersion(version) ?? [0, 0, 0]) : version;
  return (((parts[0] ?? 0) & 0xffff) << 16) | (((parts[1] ?? 0) & 0xff) << 8) | ((parts[2] ?? 0) & 0xff);
}

function buildThinMachOSlice(cpuType: number, minosPacked: number, sdkPacked: number, dylibs: readonly string[], rpaths: readonly string[], legacy: boolean): Buffer {
  const cmds: Buffer[] = [];
  if (legacy) {
    const c = Buffer.alloc(16);
    c.writeUInt32LE(LC_VERSION_MIN_MACOSX, 0); c.writeUInt32LE(16, 4); c.writeUInt32LE(minosPacked, 8); c.writeUInt32LE(sdkPacked, 12);
    cmds.push(c);
  } else {
    const c = Buffer.alloc(24);
    c.writeUInt32LE(LC_BUILD_VERSION, 0); c.writeUInt32LE(24, 4); c.writeUInt32LE(1, 8); c.writeUInt32LE(minosPacked, 12); c.writeUInt32LE(sdkPacked, 16);
    cmds.push(c);
  }
  for (const [cmdId, hdrLen, list] of [[LC_LOAD_DYLIB, 24, dylibs], [LC_RPATH, 12, rpaths]] as const) {
    for (const val of list) {
      const raw = Buffer.from(`${val}\0`, "utf8");
      const size = Math.ceil((hdrLen + raw.length) / 8) * 8;
      const c = Buffer.alloc(size);
      c.writeUInt32LE(cmdId, 0); c.writeUInt32LE(size, 4); c.writeUInt32LE(hdrLen, 8); raw.copy(c, hdrLen);
      cmds.push(c);
    }
  }
  const lc = Buffer.concat(cmds);
  const hdr = Buffer.alloc(32);
  hdr.writeUInt32LE(0xfeedfacf, 0); hdr.writeUInt32LE(cpuType, 4); hdr.writeUInt32LE(2, 12);
  hdr.writeUInt32LE(cmds.length, 16); hdr.writeUInt32LE(lc.length, 20);
  return Buffer.concat([hdr, lc]);
}

/** Build a minimal valid Mach-O 64-bit thin or universal binary with LC_BUILD_VERSION / dylib load commands. */
export function buildSyntheticMachOWithBuildVersion(options: {
  readonly arch: "arm64" | "x64" | "universal"; readonly minos: string | readonly number[];
  readonly sdk?: string | readonly number[] | undefined; readonly dylibs?: readonly string[] | undefined;
  readonly rpaths?: readonly string[] | undefined; readonly useLegacyVersionMin?: boolean | undefined;
}): Buffer {
  const minP = packMachOVersion(options.minos);
  const sdkP = packMachOVersion(options.sdk ?? options.minos);
  const dylibs = options.dylibs ?? [];
  const rpaths = options.rpaths ?? [];
  const legacy = options.useLegacyVersionMin ?? false;
  if (options.arch !== "universal") {
    return buildThinMachOSlice(options.arch === "arm64" ? MACHO_CPU_TYPE_ARM64 : MACHO_CPU_TYPE_X86_64, minP, sdkP, dylibs, rpaths, legacy);
  }
  const x64 = buildThinMachOSlice(MACHO_CPU_TYPE_X86_64, minP, sdkP, dylibs, rpaths, legacy);
  const arm64 = buildThinMachOSlice(MACHO_CPU_TYPE_ARM64, minP, sdkP, dylibs, rpaths, legacy);
  const fat = Buffer.alloc(48);
  fat.writeUInt32BE(0xcafebabe, 0); fat.writeUInt32BE(2, 4);
  fat.writeUInt32BE(MACHO_CPU_TYPE_X86_64, 8); fat.writeUInt32BE(48, 16); fat.writeUInt32BE(x64.length, 20); fat.writeUInt32BE(14, 24);
  fat.writeUInt32BE(MACHO_CPU_TYPE_ARM64, 28); fat.writeUInt32BE(48 + x64.length, 36); fat.writeUInt32BE(arm64.length, 40); fat.writeUInt32BE(14, 44);
  return Buffer.concat([fat, x64, arm64]);
}

/** Build a minimal valid PE32/PE32+ binary with IMAGE_DIRECTORY_ENTRY_IMPORT DLL names. */
export function buildSyntheticPeWithImports(options: { readonly machine: PeMachine; readonly dlls?: readonly string[] | undefined }): Buffer {
  const dlls = options.dlls ?? [];
  const isPe64 = options.machine !== "x86";
  const eLfanew = 0x80;
  const optSize = isPe64 ? 240 : 224;
  const rawSec = 0x200;
  const secVa = 0x2000;
  const descSize = (dlls.length + 1) * 20;
  const strs: Buffer[] = [];
  const nameOffs: number[] = [];
  let cursor = descSize;
  for (const dll of dlls) {
    nameOffs.push(cursor);
    const enc = Buffer.from(`${dll}\0`, "ascii");
    strs.push(enc);
    cursor += enc.length;
  }
  const rdataSize = Math.max(0x200, Math.ceil(cursor / 0x200) * 0x200);
  const buf = Buffer.alloc(rawSec + rdataSize);
  buf.write("MZ", 0, "ascii"); buf.writeUInt32LE(eLfanew, 60); buf.write("PE\0\0", eLfanew, "ascii");
  buf.writeUInt16LE(options.machine === "x86" ? 0x014c : options.machine === "x64" ? 0x8664 : 0xaa64, eLfanew + 4);
  buf.writeUInt16LE(1, eLfanew + 6); buf.writeUInt16LE(optSize, eLfanew + 20); buf.writeUInt16LE(0x0102, eLfanew + 22);
  const optOff = eLfanew + 24;
  buf.writeUInt16LE(isPe64 ? 0x020b : 0x010b, optOff);
  buf.writeUInt32LE(0x1000, optOff + 32); buf.writeUInt32LE(0x200, optOff + 36);
  buf.writeUInt32LE(secVa + rdataSize, optOff + 56); buf.writeUInt32LE(rawSec, optOff + 60);
  buf.writeUInt32LE(16, optOff + (isPe64 ? 108 : 92));
  if (dlls.length > 0) {
    const dd = optOff + (isPe64 ? 112 : 96);
    buf.writeUInt32LE(secVa, dd + 8); buf.writeUInt32LE(descSize, dd + 12);
  }
  const secOff = optOff + optSize;
  buf.write(".rdata", secOff, "ascii"); buf.writeUInt32LE(cursor, secOff + 8);
  buf.writeUInt32LE(secVa, secOff + 12); buf.writeUInt32LE(rdataSize, secOff + 16);
  buf.writeUInt32LE(rawSec, secOff + 20); buf.writeUInt32LE(0x40000040, secOff + 36);
  for (let i = 0; i < dlls.length; i += 1) {
    const rel = nameOffs[i];
    if (rel === undefined) continue;
    buf.writeUInt32LE(secVa + rel, rawSec + i * 20 + 12);
    buf.writeUInt32LE(secVa + rel, rawSec + i * 20 + 16);
  }
  let writeAt = rawSec + descSize;
  for (const s of strs) { s.copy(buf, writeAt); writeAt += s.length; }
  return buf;
}
