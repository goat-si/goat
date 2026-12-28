import { afterEach, describe, expect, it, vi } from "vitest";

const calls: string[] = [];

vi.mock("@rhwp/core", () => ({
  HwpDocument: class {
    getSectionCount = () => 1;
    getParagraphCount = () => 1;
    pageCount = () => 1;
    getPageInfo = () => JSON.stringify({ width: 100, height: 100 });
    getExternalImageReferences = () => "[]";
    getPageTextLayout = () => {
      calls.push("text");
      throw new WebAssembly.RuntimeError("unreachable");
    };
    renderViewportPageToCanvas = () => {
      calls.push("draw");
    };
  },
}));

afterEach(() => void vi.unstubAllGlobals());

describe("openHangulDocument", () => {
  it("never calls the engine again after it trapped", async () => {
    vi.stubGlobal("OffscreenCanvas", class {
      getContext = () => ({ measureText: () => ({ width: 1 }) });
      transferToImageBitmap = () => ({});
    });
    const { openHangulDocument } = await import("./hangul-document");
    const opened = openHangulDocument(new Uint8Array(1), undefined);
    const paint = () => opened.paint(0, 1, new AbortController().signal);
    await paint();
    expect(() => opened.text(0)).toThrow(expect.objectContaining({ code: "hangul-invalid" }));
    await expect(paint()).rejects.toMatchObject({ code: "hangul-invalid" });
    expect(() => opened.text(0)).toThrow(expect.objectContaining({ code: "hangul-invalid" }));
    expect(calls).toEqual(["draw", "text"]);
  });
});
