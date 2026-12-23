import assert from "node:assert/strict";
import * as NodeModule from "node:module";
import { describe, it } from "node:test";

interface Alignment {
  readonly ok: boolean;
  readonly bits: number | null;
  readonly problems: ReadonlyArray<string>;
}
const require = NodeModule.createRequire(import.meta.url);
const { checkPageAlignment } = require("./elf-page-align.cjs") as { checkPageAlignment: (bytes: Uint8Array) => Alignment };

const PT_LOAD = 1;
const PT_DYNAMIC = 2;

/** A little-endian ELF image with only the header and the program headers the checker reads. */
function elf(bits: 32 | 64, segments: ReadonlyArray<{ type: number; align: number }>): Uint8Array {
  const header = bits === 64 ? 0x40 : 0x34;
  const entry = bits === 64 ? 0x38 : 0x20;
  const bytes = new Uint8Array(header + segments.length * entry);
  const view = new DataView(bytes.buffer);
  bytes.set([0x7f, 0x45, 0x4c, 0x46, bits === 64 ? 2 : 1, 1, 1]);
  view.setUint16(0x10, 3, true); // ET_DYN
  view.setUint16(0x12, bits === 64 ? 183 : 40, true); // EM_AARCH64 / EM_ARM
  if (bits === 64) {
    view.setBigUint64(0x20, BigInt(header), true);
    view.setUint16(0x36, entry, true);
    view.setUint16(0x38, segments.length, true);
  } else {
    view.setUint32(0x1c, header, true);
    view.setUint16(0x2a, entry, true);
    view.setUint16(0x2c, segments.length, true);
  }
  segments.forEach((segment, index) => {
    const at = header + index * entry;
    view.setUint32(at, segment.type, true);
    if (bits === 64) view.setBigUint64(at + 0x30, BigInt(segment.align), true);
    else view.setUint32(at + 0x1c, segment.align, true);
  });
  return bytes;
}

describe("elf-page-align", () => {
  it("accepts a 64-bit library whose every PT_LOAD is aligned to 16 KiB or more", () => {
    const aligned = elf(64, [
      { type: PT_LOAD, align: 0x4000 },
      { type: PT_LOAD, align: 0x10000 },
      { type: PT_DYNAMIC, align: 8 },
    ]);
    assert.partialDeepStrictEqual(checkPageAlignment(aligned), { ok: true, bits: 64, problems: [] });
  });

  it("rejects a 64-bit library with a 4 KiB PT_LOAD, as Play's check does", () => {
    const result = checkPageAlignment(elf(64, [{ type: PT_LOAD, align: 0x4000 }, { type: PT_LOAD, align: 0x1000 }]));
    assert.equal(result.ok, false);
    assert.deepEqual(result.problems, ["PT_LOAD #1 p_align 0x1000 < 0x4000"]);
  });

  it("does not hold 32-bit ABIs to the 16 KiB rule", () => {
    assert.partialDeepStrictEqual(checkPageAlignment(elf(32, [{ type: PT_LOAD, align: 0x1000 }])), { ok: true, bits: 32 });
  });

  it("fails anything that is not a loadable ELF", () => {
    assert.partialDeepStrictEqual(checkPageAlignment(new TextEncoder().encode("!<arch>\n".padEnd(80, " "))), { ok: false, bits: null });
    assert.deepEqual(checkPageAlignment(elf(64, [{ type: PT_DYNAMIC, align: 8 }])).problems, ["no PT_LOAD segment"]);
    const truncated = elf(64, [{ type: PT_LOAD, align: 0x4000 }]).slice(0, 0x50);
    assert.throws(() => checkPageAlignment(truncated), /truncated/);
  });
});
