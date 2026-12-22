/** The files the G2DT interop goldens describe (crates/goat2-host-kit/src/delta_ota/testdata/g2dt-interop.json); tests only. */
export type InteropPart = readonly [kind: string, at: number, length: number, mask?: number];

/** Rebuilds a file from its parts; delta_ota/tests.rs `interop_file` does the same. */
export function buildInteropFile(parts: readonly InteropPart[], base: Buffer = Buffer.alloc(0)): Buffer {
  return Buffer.concat(parts.map(([kind, at, length, mask = 0]) => {
    if (kind === "zero") return Buffer.alloc(length);
    if (kind !== "random") return Buffer.from(base.subarray(at, at + length)).map((byte) => byte ^ mask);
    const bytes = Buffer.alloc(length);
    let state = at;
    for (let i = 0; i < length; i += 1) {
      state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
      bytes[i] = state >>> 24;
    }
    return bytes;
  }));
}
