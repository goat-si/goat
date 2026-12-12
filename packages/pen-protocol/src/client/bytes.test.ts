import { expect, it } from "vite-plus/test";
import { toBase64Url, toHex } from "./bytes.ts";

it("encodes empty and large byte arrays with all byte values", () => {
  for (const length of [0, 1, 2, 3, 0x7fff, 0x8000, 0x8001, 200_000]) {
    const bytes = Uint8Array.from({ length }, (_, index) => index % 256);
    const reference = Buffer.from(bytes);
    expect(toHex(bytes)).toBe(reference.toString("hex"));
    expect(toBase64Url(bytes)).toBe(reference.toString("base64url"));
  }
});
