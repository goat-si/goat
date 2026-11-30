import { MAX_FRAME_LENGTH } from "./protocol.ts";

/** LF-delimited bytes. Decode only complete frames, rejecting malformed UTF-8. */
export function createFramer(handleLine: (line: string) => void, diagnostic: (message: string) => void) {
  const buffer = Buffer.allocUnsafe(MAX_FRAME_LENGTH);
  let length = 0;
  let discarding = false;
  const decoder = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

  const emit = () => {
    if (!discarding && length > 0) {
      let line: string | undefined;
      try { line = decoder.decode(buffer.subarray(0, length)); }
      catch { diagnostic("Dropping malformed UTF-8 frame"); }
      if (line !== undefined) handleLine(line);
    }
    length = 0;
    discarding = false;
  };
  const feed = (chunk: Uint8Array) => {
    const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    let offset = 0;
    while (offset < bytes.length) {
      const newline = bytes.indexOf(0x0a, offset);
      const end = newline < 0 ? bytes.length : newline;
      if (!discarding) {
        const size = end - offset;
        if (length + size > MAX_FRAME_LENGTH) {
          length = 0;
          discarding = true;
          diagnostic("Dropping oversized frame");
        } else {
          bytes.copy(buffer, length, offset, end);
          length += size;
        }
      }
      if (newline < 0) break;
      emit();
      offset = newline + 1;
    }
  };
  return { feed, end: () => emit() };
}
