const DISPLAY_LIMIT_BYTES = 64 * 1024;

/** Keep the tail, as command output follows the most recent lines. */
export function capToolOutput(input: string): { text: string; totalBytes: number; truncated: boolean } {
  const bytes = new TextEncoder().encode(input);
  if (bytes.length <= DISPLAY_LIMIT_BYTES) {
    return { text: input, totalBytes: bytes.length, truncated: false };
  }
  let start = bytes.length - DISPLAY_LIMIT_BYTES;
  while (start < bytes.length && ((bytes[start] ?? 0) & 0xc0) === 0x80) start++;
  return { text: new TextDecoder().decode(bytes.subarray(start)), totalBytes: bytes.length, truncated: true };
}
