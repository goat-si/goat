"use strict";
// Android 16 KB page check (Google Play, Android 15+): every PT_LOAD segment of a 64-bit ELF shared object must be
// aligned to at least 16 KiB. Reads the program headers directly, so it needs no NDK.
//
//   node elf-page-align.cjs <file.so>...   # one line per file; exit 1 when a 64-bit object is not 16 KB aligned

const fs = require("node:fs");

const PT_LOAD = 1;
const PAGE_16K = 0x4000;

/** The PT_LOAD segments of an ELF image, or null when the bytes are not an ELF file. */
function loadSegments(bytes) {
  if (bytes.length < 0x34 || bytes[0] !== 0x7f || bytes[1] !== 0x45 || bytes[2] !== 0x4c || bytes[3] !== 0x46) return null;
  const elfClass = bytes[4];
  const littleEndian = bytes[5] === 1;
  if ((elfClass !== 1 && elfClass !== 2) || (bytes[5] !== 1 && bytes[5] !== 2)) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const is64 = elfClass === 2;
  if (is64 && bytes.length < 0x40) return null;
  const machine = view.getUint16(0x12, littleEndian);
  const phoff = is64 ? Number(view.getBigUint64(0x20, littleEndian)) : view.getUint32(0x1c, littleEndian);
  const phentsize = view.getUint16(is64 ? 0x36 : 0x2a, littleEndian);
  const phnum = view.getUint16(is64 ? 0x38 : 0x2c, littleEndian);
  if (phentsize < (is64 ? 0x38 : 0x20) || phoff + phnum * phentsize > bytes.length) {
    throw new Error("truncated or invalid ELF program header table");
  }
  const loads = [];
  for (let index = 0; index < phnum; index += 1) {
    const at = phoff + index * phentsize;
    if (view.getUint32(at, littleEndian) !== PT_LOAD) continue;
    const align = is64 ? Number(view.getBigUint64(at + 0x30, littleEndian)) : view.getUint32(at + 0x1c, littleEndian);
    loads.push({ index, align });
  }
  return { bits: is64 ? 64 : 32, machine, loads };
}

/** ok: a 64-bit object whose every PT_LOAD is aligned to >= 16 KiB (32-bit ABIs have no 16 KB requirement). */
function checkPageAlignment(bytes, minimum = PAGE_16K) {
  const elf = loadSegments(bytes);
  if (elf === null) return { ok: false, bits: null, problems: ["not an ELF file"] };
  if (elf.loads.length === 0) return { ok: false, bits: elf.bits, problems: ["no PT_LOAD segment"] };
  if (elf.bits === 32) return { ok: true, bits: 32, problems: [], minAlign: Math.min(...elf.loads.map((l) => l.align)) };
  const problems = elf.loads
    .filter((load) => load.align < minimum)
    .map((load) => "PT_LOAD #" + load.index + " p_align 0x" + load.align.toString(16) + " < 0x" + minimum.toString(16));
  return { ok: problems.length === 0, bits: 64, problems, minAlign: Math.min(...elf.loads.map((l) => l.align)) };
}

module.exports = { PAGE_16K, checkPageAlignment, loadSegments };

if (require.main === module) {
  const files = process.argv.slice(2);
  if (files.length === 0) {
    process.stderr.write("usage: elf-page-align.cjs <file.so>...\n");
    process.exitCode = 64;
  } else {
    let failed = false;
    for (const file of files) {
      const result = checkPageAlignment(fs.readFileSync(file));
      const align = result.minAlign === undefined ? "-" : "0x" + result.minAlign.toString(16);
      const verdict = result.ok ? (result.bits === 32 ? "ok (32-bit)" : "ALIGNED") : "UNALIGNED: " + result.problems.join(", ");
      process.stdout.write(file + ": " + verdict + " (min p_align " + align + ")\n");
      if (!result.ok) failed = true;
    }
    process.exitCode = failed ? 1 : 0;
  }
}
