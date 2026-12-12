import { afterEach, expect, it, vi } from "vitest";
import { captureSpacePreviewThumbnail } from "./spaceThumbnailCapture";

afterEach(() => { vi.unstubAllGlobals(); });
it.each([0, 32767, 32768, 32769, 70000])("encodes %i JPEG bytes without corruption", async (size) => {
  const bytes = Uint8Array.from({ length: size }, (_, i) => i % 256);
  const image = { getSize: () => ({ width: 2, height: 1 }), toBitmap: () => new Uint8Array(1), toJPEG: () => bytes, toDataURL: () => "" };
  const btoa = vi.fn((binary: string) => { expect(Array.from(binary, c => c.charCodeAt(0))).toEqual(Array.from(bytes)); return "encoded"; });
  vi.stubGlobal("document", { querySelector: () => ({ executeJavaScript: async () => false, capturePage: async () => image }), createElement: () => ({ width: 0, height: 0, getContext: () => ({ drawImage: () => {}, filter: "" }), toDataURL: () => "data:image/jpeg;base64,result" }) });
  vi.stubGlobal("ImageData", class {});
  vi.stubGlobal("Image", class { naturalWidth = 2; naturalHeight = 1; onload: (() => void) | null = null; set src(_value: string) { this.onload?.(); } });
  vi.stubGlobal("btoa", btoa);
  await captureSpacePreviewThumbnail({ threadId: "bytes", tabId: "a", runtimeTabId: "rt", url: "https://example.test/", isPrivate: false });
  expect(btoa).toHaveBeenCalledOnce();
});
