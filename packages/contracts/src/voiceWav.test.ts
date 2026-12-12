import { expect, it } from "vite-plus/test";
import { uint8ArrayToBase64 } from "./voiceWav.ts";

it("encodes empty and large byte arrays across chunk boundaries", () => {
  for (const length of [0, 1, 0x7fff, 0x8000, 0x8001, 200_000]) {
    const bytes = Uint8Array.from({ length }, (_, index) => index % 256);
    const reference = Array.from(bytes, (byte) => String.fromCharCode(byte)).join("");
    expect(uint8ArrayToBase64(bytes)).toBe(btoa(reference));
  }
});
