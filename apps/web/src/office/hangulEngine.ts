// Starts rhwp with a memory ceiling. Its module declares none, so a small file that unpacks to gigabytes could take the whole machine
// down before the time limit ends the worker. With a ceiling the engine fails instead, and the worker is thrown away.
import init from "@rhwp/core";

const PAGE_BYTES = 64 * 1024;
const MEMORY_SECTION = 5;
export const HANGUL_MEMORY_BYTES = 1024 * 1024 * 1024;

function readNumber(bytes: Uint8Array, start: number): { readonly value: number; readonly end: number } {
  let value = 0;
  let end = start;
  for (let scale = 1; ; scale *= 128) {
    const byte = bytes[end++];
    if (byte === undefined) throw new Error("The Hangul engine is cut short");
    value += (byte & 0x7f) * scale;
    if (byte < 0x80) return { value, end };
  }
}

function writeNumber(value: number): number[] {
  const bytes: number[] = [];
  for (let rest = value; ; ) {
    const byte = rest % 128;
    rest = Math.floor(rest / 128);
    if (rest === 0) return [...bytes, byte];
    bytes.push(byte + 0x80);
  }
}

/** The same module, whose one memory cannot grow past `maxBytes`. The bytes were checked against the lock before. */
export function withMemoryCeiling(module: Uint8Array<ArrayBuffer>, maxBytes: number): Uint8Array<ArrayBuffer> {
  for (let offset = 8; offset < module.length; ) {
    const id = module[offset];
    const size = readNumber(module, offset + 1);
    const sectionEnd = size.end + size.value;
    if (id === MEMORY_SECTION) {
      const count = readNumber(module, size.end);
      const flags = readNumber(module, count.end);
      const minimum = readNumber(module, flags.end);
      const declared = flags.value === 1 ? readNumber(module, minimum.end).value : Infinity;
      if (count.value !== 1 || flags.value > 1) throw new Error("The Hangul engine's memory is not the expected kind");
      const body = [1, 1, ...writeNumber(minimum.value), ...writeNumber(Math.min(declared, Math.floor(maxBytes / PAGE_BYTES)))];
      const section = [MEMORY_SECTION, ...writeNumber(body.length), ...body];
      const limited = new Uint8Array(offset + section.length + module.length - sectionEnd);
      limited.set(module.subarray(0, offset));
      limited.set(section, offset);
      limited.set(module.subarray(sectionEnd), offset + section.length);
      return limited;
    }
    offset = sectionEnd;
  }
  throw new Error("The Hangul engine declares no memory");
}

export async function startHangulEngine(module: Uint8Array<ArrayBuffer>): Promise<void> {
  await init({ module_or_path: withMemoryCeiling(module, HANGUL_MEMORY_BYTES) });
}
