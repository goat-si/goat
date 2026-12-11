#!/usr/bin/env node
// Deterministic Chrome Web Store ZIP packager for @goat2/chrome-extension.
// Zero external dependencies: builds dist/, runs lint:bundle, writes a reproducible
// ZIP archive (sorted paths, fixed DOS timestamp 2026-01-01 00:00:00, no OS extra headers),
// self-verifies archive contents and CRC-32 integrity, and prints SHA-256.
import { execFileSync } from "node:child_process";
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as zlib from "node:zlib";
import { build as viteBuild } from "vite";

const rootDir = fileURLToPath(new URL("..", import.meta.url));
const distDir = path.join(rootDir, "dist");
const outDir = path.join(rootDir, "dist-cws");
const outZipPath = path.join(outDir, "goat-browser-bridge.zip");

const MAX_ARCHIVE_BYTES = 5 * 1024 * 1024; // 5 MiB
// Fixed deterministic DOS timestamp: 2026-01-01 00:00:00 UTC
const FIXED_DOS_TIME = 0x0000;
const FIXED_DOS_DATE = ((2026 - 1980) << 9) | (1 << 5) | 1;

const REQUIRED_ENTRIES = new Set([
  "manifest.json",
  "background.js",
  "popup.html",
  "popup.js",
  "popup.css",
  "options.html",
  "options.js",
  "options.css",
  "icons/icon-16.png",
  "icons/icon-32.png",
  "icons/icon-48.png",
  "icons/icon-128.png",
]);
const ALLOWED_CHUNK_PATTERN = /^chunks\/[a-zA-Z0-9._-]+\.js$/u;

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes) {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function compareAscii(a, b) {
  if (a < b) return -1;
  if (a > b) return 1;
  return 0;
}

function collectDistFiles(dir, baseDir) {
  const entries = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const fullPath = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      entries.push(...collectDistFiles(fullPath, baseDir));
    } else if (entry.isFile()) {
      const relPosix = path.relative(baseDir, fullPath).split(path.sep).join("/");
      entries.push({ relPosix, fullPath });
    }
  }
  entries.sort((a, b) => compareAscii(a.relPosix, b.relPosix));
  return entries;
}

function validateEntries(entries) {
  const seen = new Set();
  for (const { relPosix } of entries) {
    if (relPosix.endsWith(".map") || relPosix.endsWith(".svg") || relPosix.includes("store-assets")) {
      throw new Error(`Forbidden artifact in dist/: ${relPosix}`);
    }
    if (!REQUIRED_ENTRIES.has(relPosix) && !ALLOWED_CHUNK_PATTERN.test(relPosix)) {
      throw new Error(`Unexpected file in dist/: ${relPosix}`);
    }
    seen.add(relPosix);
  }
  for (const required of REQUIRED_ENTRIES) {
    if (!seen.has(required)) {
      throw new Error(`Missing required CWS archive entry: ${required}`);
    }
  }
}

function createDeterministicZip(entries) {
  const localParts = [];
  const centralParts = [];
  let offset = 0;

  for (const { relPosix, fullPath } of entries) {
    const nameBuf = Buffer.from(relPosix, "utf8");
    const rawData = fs.readFileSync(fullPath);
    const checksum = crc32(rawData);
    const deflated = zlib.deflateRawSync(rawData, { level: 9 });
    const useDeflate = deflated.length < rawData.length;
    const method = useDeflate ? 8 : 0;
    const payload = useDeflate ? deflated : rawData;

    // Local File Header (30 bytes + filename)
    const localHeader = Buffer.alloc(30);
    localHeader.writeUInt32LE(0x04034b50, 0); // signature
    localHeader.writeUInt16LE(20, 4); // version needed to extract (2.0)
    localHeader.writeUInt16LE(0x0800, 6); // UTF-8 filename flag
    localHeader.writeUInt16LE(method, 8); // compression method
    localHeader.writeUInt16LE(FIXED_DOS_TIME, 10);
    localHeader.writeUInt16LE(FIXED_DOS_DATE, 12);
    localHeader.writeUInt32LE(checksum, 14);
    localHeader.writeUInt32LE(payload.length, 18);
    localHeader.writeUInt32LE(rawData.length, 22);
    localHeader.writeUInt16LE(nameBuf.length, 26);
    localHeader.writeUInt16LE(0, 28); // extra field length = 0 (no OS uid/gid/mtime headers)

    localParts.push(localHeader, nameBuf, payload);

    // Central Directory Header (46 bytes + filename)
    const centralHeader = Buffer.alloc(46);
    centralHeader.writeUInt32LE(0x02014b50, 0); // signature
    centralHeader.writeUInt16LE(20, 4); // version made by (MS-DOS, 2.0)
    centralHeader.writeUInt16LE(20, 6); // version needed to extract (2.0)
    centralHeader.writeUInt16LE(0x0800, 8); // UTF-8 filename flag
    centralHeader.writeUInt16LE(method, 10);
    centralHeader.writeUInt16LE(FIXED_DOS_TIME, 12);
    centralHeader.writeUInt16LE(FIXED_DOS_DATE, 14);
    centralHeader.writeUInt32LE(checksum, 16);
    centralHeader.writeUInt32LE(payload.length, 20);
    centralHeader.writeUInt32LE(rawData.length, 24);
    centralHeader.writeUInt16LE(nameBuf.length, 28);
    centralHeader.writeUInt16LE(0, 30); // extra field length = 0
    centralHeader.writeUInt16LE(0, 32); // file comment length = 0
    centralHeader.writeUInt16LE(0, 34); // disk number start = 0
    centralHeader.writeUInt16LE(0, 36); // internal file attributes = 0
    centralHeader.writeUInt32LE(0, 38); // external file attributes = 0
    centralHeader.writeUInt32LE(offset, 42); // relative offset of local header

    centralParts.push(centralHeader, nameBuf);
    offset += localHeader.length + nameBuf.length + payload.length;
  }

  const centralDirBuf = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0); // EOCD signature
  eocd.writeUInt16LE(0, 4); // number of this disk
  eocd.writeUInt16LE(0, 6); // disk where central directory starts
  eocd.writeUInt16LE(entries.length, 8); // entries on this disk
  eocd.writeUInt16LE(entries.length, 10); // total entries
  eocd.writeUInt32LE(centralDirBuf.length, 12); // central directory size
  eocd.writeUInt32LE(offset, 16); // central directory offset
  eocd.writeUInt16LE(0, 20); // archive comment length

  return Buffer.concat([...localParts, centralDirBuf, eocd]);
}

function verifyZipArchive(zipBuf, expectedPaths) {
  if (zipBuf.length === 0 || zipBuf.length >= MAX_ARCHIVE_BYTES) {
    throw new Error(
      `CWS archive size ${zipBuf.length} bytes violates (0, ${MAX_ARCHIVE_BYTES}) byte bound`,
    );
  }
  const eocdOffset = zipBuf.length - 22;
  if (eocdOffset < 0 || zipBuf.readUInt32LE(eocdOffset) !== 0x06054b50) {
    throw new Error("Invalid ZIP archive: missing EOCD signature");
  }
  const totalEntries = zipBuf.readUInt16LE(eocdOffset + 10);
  const cdSize = zipBuf.readUInt32LE(eocdOffset + 12);
  const cdOffset = zipBuf.readUInt32LE(eocdOffset + 16);
  if (cdOffset + cdSize !== eocdOffset) {
    throw new Error("Invalid ZIP archive: central directory bounds mismatch");
  }

  const verifiedPaths = [];
  let cursor = cdOffset;
  for (let i = 0; i < totalEntries; i++) {
    if (zipBuf.readUInt32LE(cursor) !== 0x02014b50) {
      throw new Error(`Invalid central directory header at offset ${cursor}`);
    }
    const method = zipBuf.readUInt16LE(cursor + 10);
    const expectedCrc = zipBuf.readUInt32LE(cursor + 16);
    const compSize = zipBuf.readUInt32LE(cursor + 20);
    const rawSize = zipBuf.readUInt32LE(cursor + 24);
    const nameLen = zipBuf.readUInt16LE(cursor + 28);
    const extraLen = zipBuf.readUInt16LE(cursor + 30);
    const commentLen = zipBuf.readUInt16LE(cursor + 32);
    const localOffset = zipBuf.readUInt32LE(cursor + 42);
    if (extraLen !== 0 || commentLen !== 0) {
      throw new Error("Non-deterministic extra/comment fields found in ZIP header");
    }
    const name = zipBuf.subarray(cursor + 46, cursor + 46 + nameLen).toString("utf8");
    verifiedPaths.push(name);

    if (zipBuf.readUInt32LE(localOffset) !== 0x04034b50) {
      throw new Error(`Invalid local header signature for ${name}`);
    }
    const localNameLen = zipBuf.readUInt16LE(localOffset + 26);
    const localExtraLen = zipBuf.readUInt16LE(localOffset + 28);
    const dataStart = localOffset + 30 + localNameLen + localExtraLen;
    const compressed = zipBuf.subarray(dataStart, dataStart + compSize);
    const inflated = method === 8 ? zlib.inflateRawSync(compressed) : compressed;
    if (inflated.length !== rawSize) {
      throw new Error(`Size mismatch verifying ${name}: expected ${rawSize}, got ${inflated.length}`);
    }
    if (crc32(inflated) !== expectedCrc) {
      throw new Error(`CRC-32 mismatch verifying ${name}`);
    }
    cursor += 46 + nameLen + extraLen + commentLen;
  }

  if (JSON.stringify(verifiedPaths) !== JSON.stringify(expectedPaths)) {
    throw new Error("Verified ZIP entry list does not match expected sorted dist/ entries");
  }
}

async function runFreshBuildAndLint() {
  await viteBuild({ configFile: path.join(rootDir, "vite.config.ts") });
  execFileSync(process.execPath, [path.join(rootDir, "scripts", "lint-bundle.mjs")], {
    cwd: rootDir,
    stdio: "inherit",
    windowsHide: true,
  });
}

await runFreshBuildAndLint();
const entries = collectDistFiles(distDir, distDir);
validateEntries(entries);
const zipBuffer = createDeterministicZip(entries);
verifyZipArchive(
  zipBuffer,
  entries.map((e) => e.relPosix),
);

fs.mkdirSync(outDir, { recursive: true });
fs.writeFileSync(outZipPath, zipBuffer);

const sha256 = crypto.createHash("sha256").update(zipBuffer).digest("hex");
console.log(
  `package:cws PASSED: ${path.relative(rootDir, outZipPath)} (${entries.length} files, ${zipBuffer.length} bytes, sha256=${sha256})`,
);
