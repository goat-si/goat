// UTF-8 byte length without TextEncoder, which Hermes may lack (same reason as pen-protocol/src/client/bytes.ts:1).
// Lone surrogates count 3 bytes, as TextEncoder writes them as U+FFFD. With `stopAbove` it returns as soon as the count
// passes it: the length of the first whole code-point prefix over the cap, not of the whole text.
export function utf8ByteLength(text: string, stopAbove = Infinity): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    if (code < 0x80) bytes += 1;
    else if (code < 0x800) bytes += 2;
    else if (code >= 0xd800 && code <= 0xdbff && i + 1 < text.length) {
      const low = text.charCodeAt(i + 1);
      if (low >= 0xdc00 && low <= 0xdfff) { bytes += 4; i++; } else bytes += 3;
    } else bytes += 3;
    if (bytes > stopAbove) return bytes;
  }
  return bytes;
}
