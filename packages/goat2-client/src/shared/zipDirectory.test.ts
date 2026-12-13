import { describe, expect, it } from "vitest";
import {
  buildSafeArchiveTree,
  checkZipDirectory,
  flattenSafeArchiveTree,
  isZipRatioBomb,
  isZipUnixSymlinkOrSpecial,
  validateArchiveEntryPath,
} from "./zipDirectory.ts";

/** Pure ESNext UTF-8 encoder (Zone A `@goat2/client` omits DOM/Node `TextEncoder`). */
function encodeUtf8(text: string): Uint8Array {
  const bytes: number[] = [];
  for (let i = 0; i < text.length; i += 1) {
    let cp = text.codePointAt(i) ?? 0;
    if (cp > 0xffff) i += 1;
    if (cp <= 0x7f) {
      bytes.push(cp);
    } else if (cp <= 0x7ff) {
      bytes.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
    } else if (cp <= 0xffff) {
      bytes.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
    } else {
      bytes.push(
        0xf0 | (cp >> 18),
        0x80 | ((cp >> 12) & 0x3f),
        0x80 | ((cp >> 6) & 0x3f),
        0x80 | (cp & 0x3f),
      );
    }
  }
  return Uint8Array.from(bytes);
}

/** Builds a minimal valid central-directory + EOCD buffer for adversarial ZIP header testing. */
function makeSyntheticZip(
  entries: ReadonlyArray<{
    readonly name: string;
    readonly method?: number;
    readonly flags?: number;
    readonly compressedSize?: number;
    readonly uncompressedSize?: number;
    readonly externalAttributes?: number;
    readonly extra?: Uint8Array;
  }>,
): ArrayBuffer {
  const cdChunks: Uint8Array[] = [];
  let cdSize = 0;
  for (const e of entries) {
    const nameBytes = encodeUtf8(e.name);
    const extra = e.extra ?? new Uint8Array(0);
    const buf = new Uint8Array(46 + nameBytes.length + extra.length);
    const dv = new DataView(buf.buffer);
    dv.setUint32(0, 0x02014b50, true);
    dv.setUint16(8, e.flags ?? 0, true);
    dv.setUint16(10, e.method ?? 8, true);
    dv.setUint32(20, e.compressedSize ?? 10, true);
    dv.setUint32(24, e.uncompressedSize ?? 10, true);
    dv.setUint16(28, nameBytes.length, true);
    dv.setUint16(30, extra.length, true);
    dv.setUint32(38, e.externalAttributes ?? 0, true);
    buf.set(nameBytes, 46);
    buf.set(extra, 46 + nameBytes.length);
    cdChunks.push(buf);
    cdSize += buf.length;
  }
  const total = new Uint8Array(cdSize + 22);
  let offset = 0;
  for (const chunk of cdChunks) {
    total.set(chunk, offset);
    offset += chunk.length;
  }
  const eocd = new DataView(total.buffer, cdSize, 22);
  eocd.setUint32(0, 0x06054b50, true);
  eocd.setUint16(8, entries.length, true);
  eocd.setUint16(10, entries.length, true);
  eocd.setUint32(12, cdSize, true);
  eocd.setUint32(16, 0, true);
  return total.buffer;
}

function makeUnicodePathExtra(unicodePath: string): Uint8Array {
  const pathBytes = encodeUtf8(unicodePath);
  const out = new Uint8Array(4 + 5 + pathBytes.length);
  const dv = new DataView(out.buffer);
  dv.setUint16(0, 0x7075, true);
  dv.setUint16(2, 5 + pathBytes.length, true);
  out[4] = 1; // version 1
  dv.setUint32(5, 0x12345678, true);
  out.set(pathBytes, 9);
  return out;
}

function makeZip64Extra(uncompressed: bigint, compressed: bigint): Uint8Array {
  const out = new Uint8Array(4 + 16);
  const dv = new DataView(out.buffer);
  dv.setUint16(0, 0x0001, true);
  dv.setUint16(2, 16, true);
  dv.setBigUint64(4, uncompressed, true);
  dv.setBigUint64(12, compressed, true);
  return out;
}

describe("checkZipDirectory and archive safety guards", () => {
  it("accepts an empty archive", () => {
    const bytes = new ArrayBuffer(22);
    new DataView(bytes).setUint32(0, 0x06054b50, true);
    expect(() => checkZipDirectory(bytes)).not.toThrow();
  });

  it("rejects non-ZIP data and an excessive declared entry count", () => {
    expect(() => checkZipDirectory(new ArrayBuffer(22))).toThrow(
      "This is not a readable ZIP archive.",
    );
    const bytes = new ArrayBuffer(22);
    const view = new DataView(bytes);
    view.setUint32(0, 0x06054b50, true);
    view.setUint16(10, 2, true);
    expect(() => checkZipDirectory(bytes, 1)).toThrow(
      "This archive contains more than 2,048 entries.",
    );
  });

  it("blocks zip-slip traversal, absolute paths, Windows drives/reserved names, bidi overrides, and excessive depth", () => {
    for (const bad of [
      "../etc/passwd",
      "a/../../b.txt",
      "/etc/passwd",
      "C:/Windows/win.ini",
      "dir\\file.txt",
      "dir/CON.txt",
      "dir/COM¹.log",
      "dir/file:stream.txt",
      "evil\u202Etxt.exe",
      `${Array.from({ length: 34 }, (_, i) => `d${i}`).join("/")}/file.txt`,
    ]) {
      expect(validateArchiveEntryPath(bad).ok, bad).toBe(false);
    }
    // UTF-8 BOM stays allowed (boundedZip legacy archive parity).
    expect(validateArchiveEntryPath("\uFEFFa.txt")).toMatchObject({
      ok: true,
      normalized: "\uFEFFa.txt",
    });
  });

  it("blocks Info-ZIP 0x7075 Unicode Path zip-slip smuggling", () => {
    const bytes = makeSyntheticZip([
      { name: "benign.txt", extra: makeUnicodePathExtra("../../etc/passwd") },
    ]);
    expect(() => checkZipDirectory(bytes)).toThrow(/zip-slip/i);
  });

  it("blocks ZIP64 0x0001 size bombs, STORE mismatches, zero-compressed bombs, symlinks, and path collisions", () => {
    const zip64Bomb = makeSyntheticZip([
      {
        name: "huge.txt",
        compressedSize: 0xffffffff,
        uncompressedSize: 0xffffffff,
        extra: makeZip64Extra(100n * 1024n * 1024n, 1024n),
      },
    ]);
    expect(() => checkZipDirectory(zip64Bomb)).toThrow(/size or compression ratio/i);

    const storeMismatch = makeSyntheticZip([
      { name: "a.txt", method: 0, compressedSize: 10, uncompressedSize: 20 },
    ]);
    expect(() => checkZipDirectory(storeMismatch)).toThrow(/damaged/i);

    const zeroCompressed = makeSyntheticZip([
      { name: "a.txt", method: 8, compressedSize: 0, uncompressedSize: 500 },
    ]);
    expect(() => checkZipDirectory(zeroCompressed)).toThrow(/size or compression ratio/i);

    const symlink = makeSyntheticZip([
      { name: "link.txt", externalAttributes: 0o120777 << 16 },
    ]);
    expect(isZipUnixSymlinkOrSpecial(0o120777 << 16)).toBe(true);
    expect(() => checkZipDirectory(symlink)).toThrow(/symlink/i);

    const dupCase = makeSyntheticZip([{ name: "Readme.md" }, { name: "readme.md" }]);
    expect(() => checkZipDirectory(dupCase)).toThrow(/duplicate|colliding/i);

    const fileDirCollide = makeSyntheticZip([{ name: "src" }, { name: "src/index.ts" }]);
    expect(() => checkZipDirectory(fileDirCollide)).toThrow(/colliding/i);

    // Ratio bomb helper respects 64 KiB small-file floor.
    expect(isZipRatioBomb(10, 4096)).toBe(false);
    expect(isZipRatioBomb(100, 100 * 1024)).toBe(true);
  });

  it("builds and flattens a safe archive tree with single-child folder collapsing and search filtering", () => {
    const entries = [
      {
        path: "src/app/index.ts",
        rawName: "src/app/index.ts",
        name: "index.ts",
        isDirectory: false,
        sizeBytes: 120,
        compressedBytes: 80,
        encrypted: false,
        isNestedArchive: false,
      },
      {
        path: "README.md",
        rawName: "README.md",
        name: "README.md",
        isDirectory: false,
        sizeBytes: 64,
        compressedBytes: 50,
        encrypted: false,
        isNestedArchive: false,
      },
    ];
    const tree = buildSafeArchiveTree(entries);
    expect(tree[0]?.label).toBe("src/app");
    const rows = flattenSafeArchiveTree(tree, new Set(), "readme");
    expect(rows.map((r) => r.node.path)).toEqual(["README.md"]);
  });
});
