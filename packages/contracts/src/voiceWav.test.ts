import { expect, it, vi } from "vite-plus/test";
import { uint8ArrayToBase64 } from "./voiceWav.ts";

it("encodes empty and large byte arrays across chunk boundaries", () => {
  for (const length of [0, 1, 0x7fff, 0x8000, 0x8001, 200_000]) {
    const bytes = Uint8Array.from({ length }, (_, index) => index % 256);
    const reference = Array.from(bytes, (byte) => String.fromCharCode(byte)).join("");
    expect(uint8ArrayToBase64(bytes)).toBe(btoa(reference));
  }
});

it("encodes large recordings with a constrained function argument limit", () => {
  const bytes = Uint8Array.from({ length: 1_000_001 }, (_, i) => i % 256);
  const fromCharCode = String.fromCharCode;
  const guarded = vi.spyOn(String, "fromCharCode").mockImplementation((...values) => {
    if (values.length > 4096) throw new RangeError("Maximum call stack size exceeded");
    return fromCharCode(...values);
  });
  let encoded: string;
  try {
    encoded = uint8ArrayToBase64(bytes);
  } finally {
    guarded.mockRestore();
  }
  expect(encoded).toBe(Buffer.from(bytes).toString("base64"));
});
