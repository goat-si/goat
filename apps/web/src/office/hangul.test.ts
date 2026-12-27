import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import JSZip from "jszip";
import { describe, expect, it } from "vitest";
import { checkHangulFile } from "./hangulFile";
import { withMemoryCeiling } from "./hangulEngine";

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
  const compound = (signature: string) => {
    const bytes = new Uint8Array(4096);
    bytes.set([0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    bytes.set(encoder.encode(signature), 512 + 64 * 5);
    return buffer(bytes);
  };
  const zip = async (entries: Record<string, string>) => {
    const archive = new JSZip();
    for (const [name, value] of Object.entries(entries)) archive.file(name, value);
    return archive.generateAsync({ type: "arraybuffer" });
  };

  it("knows HWP 3, HWP 5 and HWPX by their contents", async () => {
    await checkHangulFile(buffer(encoder.encode("HWP Document File V3.00 \x1a")));
    await checkHangulFile(compound("HWP Document File"));
    await checkHangulFile(await zip({ mimetype: "application/hwp+zip" }));
    await checkHangulFile(await zip({ "Contents/content.hpf": "<x/>" }));
  });

  it("refuses other files, an old Word file and a Word archive included", async () => {
    for (const bytes of [buffer(new Uint8Array(0)), buffer(encoder.encode("text")), compound("Word.Document.8"), await zip({ "word/document.xml": "<x/>" })]) {
      await expect(checkHangulFile(bytes)).rejects.toMatchObject({ code: "hangul-invalid" });
    }
  });
});
