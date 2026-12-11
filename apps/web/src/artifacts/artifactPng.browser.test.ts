import { expect, it, vi } from "vitest";
import { downloadArtifactPng } from "./artifactPng.ts";

it("rasterizes an SVG at twice its dimensions", async () => {
  const original = URL.createObjectURL.bind(URL);
  const blobs: Blob[] = [];
  const create = vi.spyOn(URL, "createObjectURL").mockImplementation((blob) => { blobs.push(blob as Blob); return original(blob); });
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  try {
    await downloadArtifactPng('<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><rect width="12" height="8" fill="black"/></svg>', "test");
    expect(blobs[1]?.type).toBe("image/png");
    const bitmap = await createImageBitmap(blobs[1]!);
    expect([bitmap.width, bitmap.height]).toEqual([24, 16]);
    bitmap.close();
  } finally { create.mockRestore(); click.mockRestore(); }
});
