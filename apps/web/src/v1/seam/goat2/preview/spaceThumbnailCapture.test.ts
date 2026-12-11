import { afterEach, expect, it, vi } from "vite-plus/test";
import { captureSpacePreviewThumbnail } from "./spaceThumbnailCapture";

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

it("blurs native pixels and encodes the JPEG once without a base64 round trip", async () => {
  const jpeg = vi.fn(() => new Uint8Array([1]));
  const nativeDataUrl = vi.fn(() => "data:image/png;base64,source");
  const bitmap = vi.fn(() => new Uint8Array([10, 20, 30, 255, 0, 0, 0, 255]));
  const image = { isEmpty: () => false, getSize: () => ({ width: 2, height: 1 }), toBitmap: bitmap, toJPEG: jpeg, toDataURL: nativeDataUrl };
  const webview = { executeJavaScript: async () => false, capturePage: async () => image };
  const putImageData = vi.fn((_image: ImageData, _x: number, _y: number) => {});
  const drawImage = vi.fn();
  const toDataURL = vi.fn(() => "data:image/jpeg;base64,result");
  const context = { putImageData, drawImage, filter: "" };
  const canvases: { width: number; height: number }[] = [];
  vi.stubGlobal("document", { querySelector: () => webview, createElement: () => { const canvas = { width: 0, height: 0, getContext: () => context, toDataURL }; canvases.push(canvas); return canvas; } });
  vi.stubGlobal("ImageData", class { public data: Uint8ClampedArray; public width: number; public height: number; constructor(data: Uint8ClampedArray, width: number, height: number) { this.data = data; this.width = width; this.height = height; } });
  const btoa = vi.fn(() => "encoded");
  const atob = vi.fn(() => "decoded");
  vi.stubGlobal("btoa", btoa);
  vi.stubGlobal("atob", atob);
  const result = await captureSpacePreviewThumbnail({ threadId: "thumbnail-test", tabId: "a", runtimeTabId: "rt", url: "https://example.test/", isPrivate: false });
  expect(result).toBe("data:image/jpeg;base64,result");
  expect(bitmap).toHaveBeenCalledOnce();
  expect(putImageData).toHaveBeenCalledOnce();
  expect(Array.from(putImageData.mock.calls[0]?.[0].data ?? [])).toEqual([30, 20, 10, 255, 0, 0, 0, 255]);
  expect(drawImage).toHaveBeenCalledOnce();
  expect(toDataURL).toHaveBeenCalledExactlyOnceWith("image/jpeg", 0.6);
  expect(jpeg).not.toHaveBeenCalled();
  expect(nativeDataUrl).not.toHaveBeenCalled();
  expect(btoa).not.toHaveBeenCalled();
  expect(atob).not.toHaveBeenCalled();
  expect(canvases).toHaveLength(2);
  expect(canvases.every((canvas) => canvas.width === 0 && canvas.height === 0)).toBe(true);
});

it.each(["bad length", "throws"])("falls back to JPEG when bitmap %s", async (failure) => {
  const toJPEG = vi.fn(() => new Uint8Array([1]));
  const image = { getSize: () => ({ width: 2, height: 1 }), toBitmap: () => { if (failure === "throws") throw new Error("bitmap"); return new Uint8Array(1); }, toJPEG, toDataURL: () => "" };
  const webview = { executeJavaScript: async () => false, capturePage: async () => image };
  const canvases: { width: number; height: number }[] = [];
  vi.stubGlobal("document", { querySelector: () => webview, createElement: () => { const canvas = { width: 0, height: 0, getContext: () => ({ drawImage: vi.fn(), filter: "" }), toDataURL: () => "data:image/jpeg;base64,result" }; canvases.push(canvas); return canvas; } });
  vi.stubGlobal("ImageData", class {});
  vi.stubGlobal("Image", class { naturalWidth = 2; naturalHeight = 1; onload: (() => void) | null = null; set src(_value: string) { this.onload?.(); } });
  vi.stubGlobal("btoa", () => "encoded");
  const result = await captureSpacePreviewThumbnail({ threadId: "fallback-test", tabId: "a", runtimeTabId: "rt", url: "https://example.test/", isPrivate: false });
  expect(result).toBe("data:image/jpeg;base64,result");
  expect(toJPEG).toHaveBeenCalledOnce();
  expect(canvases.every((canvas) => canvas.width === 0 && canvas.height === 0)).toBe(true);
});
