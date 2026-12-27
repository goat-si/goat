import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { checkHangulFile } from "./hangulFile";
import { withMemoryCeiling } from "./hangulEngine";
import { OFFICE_PREVIEW_MAX_BYTES } from "./officePreviewProtocol";

const PAGE = 64 * 1024;
const encoder = new TextEncoder();
const buffer = (bytes: Uint8Array): ArrayBuffer => new Uint8Array(bytes).buffer;

/** (module (memory (export "m") 1) (func (export "g") (param i32) (result i32) local.get 0 memory.grow)) */
const growing = new Uint8Array([
  0, 0x61, 0x73, 0x6d, 1, 0, 0, 0, 1, 6, 1, 0x60, 1, 0x7f, 1, 0x7f, 3, 2, 1, 0, 5, 3, 1, 0, 1, 7, 9, 2, 1, 0x6d, 2, 0, 1, 0x67, 0, 0, 10, 8, 1, 6, 0,
  0x20, 0, 0x40, 0, 0x0b,
]);

describe("withMemoryCeiling", () => {
  it("stops a module from growing past the ceiling", () => {
    const grow = (module: Uint8Array<ArrayBuffer>) => {
      const { g } = new WebAssembly.Instance(new WebAssembly.Module(module)).exports as { g: (pages: number) => number };
      return [g(200), g(100)];
    };
    expect(grow(growing)).toEqual([1, 201]);
    expect(grow(withMemoryCeiling(growing, 250 * PAGE))).toEqual([1, -1]);
  });

  it("limits the engine the app ships", () => {
    const path = createRequire(import.meta.url).resolve("@rhwp/core/rhwp_bg.wasm");
    const engine = new Uint8Array(readFileSync(path));
    expect(withMemoryCeiling(engine, 1024 * 1024 * 1024).length).toBeGreaterThan(engine.length);
  });
});

describe("checkHangulFile", () => {
  /** A compound file with one stream of 4,096 bytes: header, FAT, directory, then the stream's eight sectors. */
  const compound = (name: string, content: string) => {
    const bytes = new Uint8Array(512 * 11);
    const view = new DataView(bytes.buffer);
    const END = 0xfffffffe;
    const FREE = 0xffffffff;
    bytes.set([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    for (const [offset, value] of [[24, 0x3e], [26, 3], [28, 0xfffe], [30, 9], [32, 6]] as const) view.setUint16(offset, value, true);
    for (const [offset, value] of [[44, 1], [48, 1], [56, 4096], [60, END], [68, END]] as const) view.setUint32(offset, value, true);
    for (let offset = 76; offset < 512; offset += 4) view.setUint32(offset, offset === 76 ? 0 : FREE, true);
    for (let sector = 0; sector < 128; sector++) {
      const next = sector === 0 ? 0xfffffffd : sector === 1 || sector === 9 ? END : sector < 9 ? sector + 1 : FREE;
      view.setUint32(512 + sector * 4, next, true);
    }
    const entry = (index: number, title: string, type: number, child: number, start: number, size: number) => {
      const at = 1024 + index * 128;
      for (let letter = 0; letter < title.length; letter++) view.setUint16(at + letter * 2, title.charCodeAt(letter), true);
      view.setUint16(at + 64, (title.length + 1) * 2, true);
      view.setUint8(at + 66, type);
      for (const [offset, value] of [[68, FREE], [72, FREE], [76, child], [116, start], [120, size]] as const) view.setUint32(at + offset, value, true);
    };
    entry(0, "Root Entry", 5, 1, END, 0);
    entry(1, name, 2, FREE, 2, 4096);
    bytes.set(encoder.encode(content), 1536);
    return buffer(bytes);
  };
  const zip = async (entries: Record<string, string>) => {
    const archive = new JSZip();
    for (const [name, value] of Object.entries(entries)) archive.file(name, value);
    return archive.generateAsync({ type: "arraybuffer" });
  };

  it("knows HWP 3, HWP 5 and HWPX by their contents", async () => {
    await checkHangulFile(buffer(encoder.encode("HWP Document File V3.00 \x1a")));
    await checkHangulFile(compound("FileHeader", "HWP Document File"));
    await checkHangulFile(await zip({ mimetype: "application/hwp+zip" }));
    await checkHangulFile(await zip({ "Contents/content.hpf": '<opf:package xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"/>' }));
  });

  it("refuses other files, also when they only contain Hangul's words", async () => {
    const onlyTheWords = new Uint8Array(4096);
    onlyTheWords.set([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    onlyTheWords.set(encoder.encode("HWP Document File"), 512 + 64 * 5);
    const others = {
      empty: buffer(new Uint8Array(0)),
      text: buffer(encoder.encode("text")),
      "old Word file": compound("WordDocument", "HWP Document File"),
      "other header": compound("FileHeader", "Something else"),
      "words without a compound file": buffer(onlyTheWords),
      "Word archive": await zip({ "word/document.xml": "<x/>" }),
      "archive with one matching name": await zip({ "Contents/content.hpf": "<x/>" }),
      "archive that only mentions the format": await zip({ "Contents/content.hpf": "<x>http://www.hancom.co.kr/hwpml/</x>" }),
      "archive of another type": await zip({ mimetype: "application/epub+zip", "Contents/content.hpf": "http://www.hancom.co.kr/hwpml/" }),
    };
    for (const [name, bytes] of Object.entries(others)) {
      await expect(checkHangulFile(bytes), name).rejects.toHaveProperty("code");
    }
  });

  it("counts what an entry really unpacks to, whatever the archive declares", async () => {
    for (const name of ["mimetype", "META-INF/manifest.xml", "Contents/section0.xml"]) {
      const archive = new JSZip();
      archive.file("mimetype", "application/hwp+zip");
      archive.file(name, new Uint8Array(OFFICE_PREVIEW_MAX_BYTES + 1).fill(0x20));
      const bytes = await archive.generateAsync({ type: "arraybuffer", compression: "DEFLATE", compressionOptions: { level: 1 } });
      const view = new DataView(bytes);
      for (let offset = 0; offset < bytes.byteLength - 28; offset++) {
        if (view.getUint32(offset, true) === 0x02014b50) view.setUint32(offset + 24, 19, true);
      }
      await expect(checkHangulFile(bytes), name).rejects.toHaveProperty("code", "office-too-large-expanded");
    }
  }, 30_000);

  it("refuses XML that would fill the memory with open elements or attributes", async () => {
    const section = (xml: string) => zip({ mimetype: "application/hwp+zip", "Contents/section0.xml": xml });
    const nested = (depth: number) => "<a>".repeat(depth) + "</a>".repeat(depth);
    const attributes = (count: number) => "<a " + Array.from({ length: count }, (_, index) => `b${index}="" `).join("") + "/>";
    await checkHangulFile(await section(nested(256)));
    await checkHangulFile(await section(`<x>${attributes(1024)}${attributes(1024)}</x>`));
    for (const xml of [nested(257), nested(1_000_000), attributes(1025), attributes(1_000_000)]) {
      await expect(checkHangulFile(await section(xml)), xml.slice(0, 20)).rejects.toHaveProperty("code", "hangul-invalid");
    }
  }, 30_000);

  it("skips only the sections the manifest lists as encrypted", async () => {
    const file = (manifest: string) =>
      zip({ mimetype: "application/hwp+zip", "META-INF/manifest.xml": manifest, "Contents/section0.xml": "\u0001 not XML" });
    const entry = (path: string) => `<odf:file-entry full-path="${path}"><odf:encryption-data/></odf:file-entry>`;
    await checkHangulFile(await file(`<odf:manifest>${entry("Contents/section0.xml")}</odf:manifest>`));
    await checkHangulFile(await file('<m:manifest><m:file-entry m:full-path="Contents/section0.xml"><m:encryption-data/></m:file-entry></m:manifest>'));
    for (const manifest of [
      '<manifest><file-entry full-path="Contents/section0.xml"/><other><encryption-data/></other></manifest>',
      '<manifest><file-entry full-path="Contents/section0.xml"><other><encryption-data/></other></file-entry></manifest>',
      `<odf:manifest>${entry("Contents/section0.xml")}`,
      "<odf:manifest><!-- encryption-data --></odf:manifest>",
      `<odf:manifest>${entry("Contents/header.xml")}</odf:manifest>`,
    ]) {
      await expect(checkHangulFile(await file(manifest))).rejects.toHaveProperty("code", "hangul-invalid");
    }
  });
});
