// Zero-dependency Electron ASAR packer and integrity reader/stamper (Wave 7-2).
// Produces standard Electron ASAR archives (Chromium Pickle header + per-file SHA-256 block
// integrity metadata) compatible with EnableEmbeddedAsarIntegrityValidation and
// OnlyLoadAppFromAsar without adding external dependencies to pnpm-lock.yaml.
//
// Usage:
//   node apps/desktop/scripts/pack-app-asar.ts <sourceDir> <outputAsarPath> [--info-plist <Info.plist> --key Resources/app.asar]
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const ASAR_INTEGRITY_ALGORITHM = "SHA256";
export const ASAR_INTEGRITY_BLOCK_SIZE = 4 * 1024 * 1024;

export interface AsarFileIntegrity {
  readonly algorithm: typeof ASAR_INTEGRITY_ALGORITHM;
  readonly hash: string;
  readonly blockSize: number;
  readonly blocks: readonly string[];
}

export interface AsarFileEntry {
  readonly size: number;
  readonly offset: string;
  readonly executable?: true;
  readonly integrity: AsarFileIntegrity;
}

export interface AsarDirectoryEntry {
  readonly files: Record<string, AsarHeaderNode>;
}

export type AsarHeaderNode = AsarDirectoryEntry | AsarFileEntry;

export interface PackAsarResult {
  readonly archivePath: string;
  readonly headerHash: string;
  readonly algorithm: typeof ASAR_INTEGRITY_ALGORITHM;
  readonly fileCount: number;
  readonly skippedCount: number;
  readonly totalPayloadBytes: number;
}

/**
 * Packaging hygiene filter for ASAR archives: skips OS metadata, sourcemaps, debug bundles,
 * secrets/env files, and test files so they are never shipped inside Resources/app.asar.
 * File-only patterns (.map, *.test.*, .env*, .npmrc, *.tsbuildinfo) do not match directories
 * such as npm packages named `array.prototype.map`.
 */
export function isExcludedAsarEntry(name: string, isDirectory = false): boolean {
  if (name === ".DS_Store" || name === "Thumbs.db" || name === ".metadata_never_index") return true;
  if (name === "__MACOSX") return true;
  if (name.startsWith("._")) return true;
  if (name.endsWith(".dSYM")) return true;
  if (!isDirectory) {
    if (name === ".npmrc" || name === ".env" || name.startsWith(".env.")) return true;
    if (name.endsWith(".map") || name.endsWith(".tsbuildinfo")) return true;
    if (/\.(?:test|spec)\.(?:[cm]?[jt]sx?)$/u.test(name)) return true;
  }
  return false;
}

export interface ReadAsarHeaderResult {
  readonly headerJson: string;
  readonly header: AsarDirectoryEntry;
  readonly headerHash: string;
  readonly headerSize: number;
}

function sha256Hex(data: Buffer): string {
  return createHash("sha256").update(data).digest("hex");
}

/** Computes Electron's SHA-256 whole-file and 4 MiB block integrity record for a file payload. */
export function computeFileIntegrity(bytes: Buffer): AsarFileIntegrity {
  const hash = sha256Hex(bytes);
  if (bytes.length === 0) {
    return {
      algorithm: ASAR_INTEGRITY_ALGORITHM,
      hash,
      blockSize: ASAR_INTEGRITY_BLOCK_SIZE,
      blocks: [hash],
    };
  }
  const blocks: string[] = [];
  for (let offset = 0; offset < bytes.length; offset += ASAR_INTEGRITY_BLOCK_SIZE) {
    const end = Math.min(offset + ASAR_INTEGRITY_BLOCK_SIZE, bytes.length);
    blocks.push(sha256Hex(bytes.subarray(offset, end)));
  }
  return {
    algorithm: ASAR_INTEGRITY_ALGORITHM,
    hash,
    blockSize: ASAR_INTEGRITY_BLOCK_SIZE,
    blocks,
  };
}

function compareCodePoints(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

/** Packs a directory tree into an Electron ASAR archive and returns its SHA-256 header digest. */
export function packDirectoryToAsar(sourceDir: string, archivePath: string): PackAsarResult {
  const rootDir = resolve(sourceDir);
  const rootStat = lstatSync(rootDir);
  if (!rootStat.isDirectory()) {
    throw new Error(`ASAR source path is not a directory: ${rootDir}`);
  }

  const payloads: Buffer[] = [];
  let nextOffset = 0;
  let fileCount = 0;
  let skippedCount = 0;

  const walkDirectory = (dirPath: string): AsarDirectoryEntry => {
    const entries = readdirSync(dirPath).sort(compareCodePoints);
    const files: Record<string, AsarHeaderNode> = {};
    for (const name of entries) {
      const fullPath = join(dirPath, name);
      const st = lstatSync(fullPath);
      if (isExcludedAsarEntry(name, st.isDirectory())) {
        skippedCount += 1;
        continue;
      }
      if (st.isSymbolicLink()) {
        throw new Error(`Refusing to pack symlink into ASAR archive: ${fullPath}`);
      }
      if (st.isDirectory()) {
        files[name] = walkDirectory(fullPath);
        continue;
      }
      if (!st.isFile()) {
        throw new Error(`Unsupported filesystem entry in ASAR source: ${fullPath}`);
      }
      const bytes = readFileSync(fullPath);
      const offset = String(nextOffset);
      nextOffset += bytes.length;
      payloads.push(bytes);
      fileCount += 1;
      const entry: AsarFileEntry = {
        size: bytes.length,
        offset,
        ...((st.mode & 0o111) !== 0 ? { executable: true } : {}),
        integrity: computeFileIntegrity(bytes),
      };
      files[name] = entry;
    }
    return { files };
  };

  const rootNode = walkDirectory(rootDir);
  const headerJson = JSON.stringify(rootNode);
  const headerBytes = Buffer.from(headerJson, "utf8");
  const alignedLen = Math.ceil(headerBytes.length / 4) * 4;
  const padding = Buffer.alloc(alignedLen - headerBytes.length);
  const headerPicklePayload = 4 + alignedLen;
  const headerPickleSize = 4 + headerPicklePayload;

  const prefix = Buffer.alloc(16);
  prefix.writeUInt32LE(4, 0);
  prefix.writeUInt32LE(headerPickleSize, 4);
  prefix.writeUInt32LE(headerPicklePayload, 8);
  prefix.writeUInt32LE(headerBytes.length, 12);

  mkdirSync(dirname(resolve(archivePath)), { recursive: true });
  writeFileSync(archivePath, Buffer.concat([prefix, headerBytes, padding, ...payloads]));

  return {
    archivePath: resolve(archivePath),
    headerHash: sha256Hex(headerBytes),
    algorithm: ASAR_INTEGRITY_ALGORITHM,
    fileCount,
    skippedCount,
    totalPayloadBytes: nextOffset,
  };
}

/** Reads and parses the Chromium Pickle JSON header of an ASAR archive and computes its SHA-256 hash. */
export function readAsarHeader(archivePath: string): ReadAsarHeaderResult {
  const buf = readFileSync(archivePath);
  if (buf.length < 16) {
    throw new Error(`Invalid ASAR archive (truncated header): ${archivePath}`);
  }
  const sizePicklePayload = buf.readUInt32LE(0);
  const headerPickleSize = buf.readUInt32LE(4);
  const headerPicklePayload = buf.readUInt32LE(8);
  const strLen = buf.readUInt32LE(12);
  if (sizePicklePayload !== 4) {
    throw new Error(`Invalid ASAR size pickle payload ${sizePicklePayload} in ${archivePath}`);
  }
  if (headerPickleSize < 8 || headerPicklePayload + 4 !== headerPickleSize) {
    throw new Error(`Invalid ASAR header pickle sizes (${headerPickleSize}/${headerPicklePayload}) in ${archivePath}`);
  }
  if (strLen > headerPicklePayload - 4 || 16 + strLen > buf.length) {
    throw new Error(`Invalid ASAR header string length ${strLen} in ${archivePath}`);
  }
  const headerBytes = buf.subarray(16, 16 + strLen);
  const headerJson = headerBytes.toString("utf8");
  const parsed: unknown = JSON.parse(headerJson);
  if (typeof parsed !== "object" || parsed === null || !("files" in parsed)) {
    throw new Error(`Invalid ASAR header root object in ${archivePath}`);
  }
  return {
    headerJson,
    header: parsed as AsarDirectoryEntry,
    headerHash: sha256Hex(headerBytes),
    headerSize: 8 + headerPickleSize,
  };
}

/** Stamps ElectronAsarIntegrity into a macOS Info.plist for EnableEmbeddedAsarIntegrityValidation. */
export function stampAsarIntegrityPlist(
  infoPlistPath: string,
  relativeArchiveKey: string,
  headerHash: string,
): void {
  if (!/^[A-Za-z0-9._/-]+$/u.test(relativeArchiveKey) || relativeArchiveKey.includes(":")) {
    throw new Error(`Invalid ElectronAsarIntegrity archive key: ${relativeArchiveKey}`);
  }
  if (!/^[0-9a-f]{64}$/u.test(headerHash)) {
    throw new Error(`Invalid SHA-256 header hash: ${headerHash}`);
  }
  const plistBuddy = "/usr/libexec/PlistBuddy";
  try {
    execFileSync(plistBuddy, ["-c", "Delete :ElectronAsarIntegrity", infoPlistPath], {
      windowsHide: true,
      stdio: "ignore",
    });
  } catch {
    // Key may not exist yet.
  }
  execFileSync(plistBuddy, ["-c", "Add :ElectronAsarIntegrity dict", infoPlistPath], { windowsHide: true });
  execFileSync(plistBuddy, [
    "-c",
    `Add :ElectronAsarIntegrity:${relativeArchiveKey} dict`,
    infoPlistPath,
  ], { windowsHide: true });
  execFileSync(plistBuddy, [
    "-c",
    `Add :ElectronAsarIntegrity:${relativeArchiveKey}:algorithm string ${ASAR_INTEGRITY_ALGORITHM}`,
    infoPlistPath,
  ], { windowsHide: true });
  execFileSync(plistBuddy, [
    "-c",
    `Add :ElectronAsarIntegrity:${relativeArchiveKey}:hash string ${headerHash}`,
    infoPlistPath,
  ], { windowsHide: true });
  execFileSync("/usr/bin/plutil", ["-lint", infoPlistPath], { windowsHide: true, stdio: "ignore" });
}

function isMainModule(): boolean {
  const entry = process.argv[1];
  return entry !== undefined && resolve(entry) === fileURLToPath(import.meta.url);
}

if (isMainModule()) {
  const args = process.argv.slice(2);
  const sourceDir = args[0];
  const outputAsarPath = args[1];
  if (sourceDir === undefined || outputAsarPath === undefined) {
    console.error(
      "usage: pack-app-asar.ts <sourceDir> <outputAsarPath> [--info-plist <Info.plist> --key Resources/app.asar]",
    );
    process.exit(2);
  }
  let infoPlistPath: string | undefined;
  let archiveKey = "Resources/app.asar";
  for (let i = 2; i < args.length; i += 1) {
    const flag = args[i];
    if (flag === "--info-plist") {
      infoPlistPath = args[i + 1];
      i += 1;
    } else if (flag === "--key") {
      const key = args[i + 1];
      if (key === undefined) {
        console.error("--key requires a value");
        process.exit(2);
      }
      archiveKey = key;
      i += 1;
    } else {
      console.error(`unknown argument: ${String(flag)}`);
      process.exit(2);
    }
  }
  const packed = packDirectoryToAsar(sourceDir, outputAsarPath);
  if (infoPlistPath !== undefined) {
    stampAsarIntegrityPlist(infoPlistPath, archiveKey, packed.headerHash);
  }
  console.log(
    `asar: packed ${packed.fileCount} files (${packed.totalPayloadBytes} bytes${packed.skippedCount > 0 ? `, skipped ${packed.skippedCount} hygiene entries` : ""}), SHA256=${packed.headerHash}`,
  );
}
