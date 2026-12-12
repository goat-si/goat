// The GOAT 2 tab icon (issue 5563): a fresh browser asks for /favicon.ico, so local Web, the prototype and the hosted
// build serve the approved GOAT 2 mark there (assets/goat2/README.md), declared in the page head and cached for a day.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(fileURLToPath(new URL(path, import.meta.url)));

describe("GOAT 2 favicon", () => {
  it("packs the approved 16 and 32 px GOAT 2 marks byte for byte as the two PNG entries of public/favicon.ico", () => {
    const ico = read("../../public/favicon.ico");
    expect([ico.readUInt16LE(0), ico.readUInt16LE(2), ico.readUInt16LE(4)]).toEqual([0, 1, 2]);
    const entries = [0, 1].map((index) => {
      const at = 6 + 16 * index;
      return { size: ico.readUInt8(at), length: ico.readUInt32LE(at + 8), offset: ico.readUInt32LE(at + 12) };
    });
    expect(entries.map((entry) => entry.size)).toEqual([16, 32]);
    for (const entry of entries) {
      const payload = ico.subarray(entry.offset, entry.offset + entry.length);
      expect(payload.equals(read(`../../../../assets/goat2/goat2-${entry.size}.png`)), `${entry.size} px`).toBe(true);
    }
    expect(entries[1]!.offset + entries[1]!.length).toBe(ico.length);
  });

  it("is declared in the page head and cached for a day on the hosted site", () => {
    expect(read("../../index.html").toString("utf8")).toContain('<link rel="icon" href="/favicon.ico" sizes="16x16 32x32" />');
    expect(read("../../public/_headers").toString("utf8")).toContain("/favicon.ico\n  ! Cache-Control\n  Cache-Control: public, max-age=86400\n");
  });
});
