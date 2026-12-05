import { describe, expect, it, vi } from "vitest";
import { createCanvasFrameSink, disposeCanvasFrameSink, presentCanvasRgbaSnapshot, reclaimCanvasFrameSink } from "./frame.ts";

describe("canvas frame sink", () => {
  it("uses opaque 2d fallback and snapshots bottom-up bytes", () => {
    const context = { drawImage: vi.fn(), createImageData: vi.fn(() => ({data: new Uint8ClampedArray(8)})), putImageData: vi.fn() };
    const getContext = vi.fn((kind: string) => kind === "2d" ? context : null);
    const canvas = { width: 1, height: 1, getContext } as unknown as HTMLCanvasElement;
    const onFrame = vi.fn();
    const sink = createCanvasFrameSink(canvas, onFrame);
    expect(sink.present(canvas, 1, 2)).toBe(true);
    expect(getContext).toHaveBeenCalledWith("2d", {alpha: false, desynchronized: true});
    expect(onFrame).toHaveBeenCalledWith(1, 2);
    expect(presentCanvasRgbaSnapshot(canvas, new Uint8Array([1,2,3,4,5,6,7,8]), 1, 2, true)).toBe(true);
    expect(Array.from(context.putImageData.mock.calls[0]![0].data)).toEqual([5,6,7,8,1,2,3,4]);
    reclaimCanvasFrameSink(canvas);
    expect(canvas.width).toBe(1);
    disposeCanvasFrameSink(canvas);
    expect(canvas.width).toBe(0);
    expect(presentCanvasRgbaSnapshot(canvas, new Uint8Array(4), 1, 1)).toBe(false);
  });
  it("falls back to plain 2d", () => {
    const context = {drawImage: vi.fn()};
    const getContext = vi.fn().mockReturnValueOnce(null).mockReturnValueOnce(null).mockReturnValueOnce(context);
    const canvas = {width: 1, height: 1, getContext} as unknown as HTMLCanvasElement;
    expect(createCanvasFrameSink(canvas).present(canvas, 2, 3)).toBe(true);
    expect(getContext).toHaveBeenNthCalledWith(3, "2d");
  });

  it("reclaims textures on document.hidden while keeping active sinks resumable, and disposes externally zeroed offscreen sinks", () => {
    const docListeners = new Map<string, Set<EventListener>>();
    const fakeDocument = {
      hidden: false,
      addEventListener: (name: string, fn: EventListener) => {
        if (!docListeners.has(name)) docListeners.set(name, new Set());
        docListeners.get(name)!.add(fn);
      },
      removeEventListener: (name: string, fn: EventListener) => {
        docListeners.get(name)?.delete(fn);
      },
    };
    vi.stubGlobal("document", fakeDocument);
    try {
      const makeMockGl = () => {
        const loseContext = vi.fn();
        return {
          loseContext,
          gl: {
            createShader: vi.fn(() => ({})), createProgram: vi.fn(() => ({})), createTexture: vi.fn(() => ({})),
            createVertexArray: vi.fn(() => ({})), texImage2D: vi.fn(), drawArrays: vi.fn(),
            shaderSource: vi.fn(), compileShader: vi.fn(), getShaderParameter: vi.fn(() => true), deleteShader: vi.fn(),
            attachShader: vi.fn(), linkProgram: vi.fn(), getProgramParameter: vi.fn(() => true),
            bindTexture: vi.fn(), texParameteri: vi.fn(), viewport: vi.fn(), useProgram: vi.fn(), bindVertexArray: vi.fn(),
            activeTexture: vi.fn(), pixelStorei: vi.fn(), uniform1i: vi.fn(), uniform2f: vi.fn(), uniform1f: vi.fn(),
            getUniformLocation: vi.fn(() => ({})), deleteTexture: vi.fn(), deleteVertexArray: vi.fn(), deleteProgram: vi.fn(),
            getExtension: vi.fn(() => ({ loseContext })), UNPACK_FLIP_Y_WEBGL: 9240, TRIANGLES: 4,
          },
        };
      };
      const liveMock = makeMockGl();
      const liveCanvas = {
        width: 100, height: 200, isConnected: false,
        getContext: vi.fn(() => liveMock.gl),
        addEventListener: vi.fn(), removeEventListener: vi.fn(),
      } as unknown as HTMLCanvasElement;
      const liveSink = createCanvasFrameSink(liveCanvas);
      expect(liveSink.present(liveCanvas, 100, 200)).toBe(true);

      const finalizedMock = makeMockGl();
      const finalizedCanvas = {
        width: 100, height: 200, isConnected: false,
        getContext: vi.fn(() => finalizedMock.gl),
        addEventListener: vi.fn(), removeEventListener: vi.fn(),
      } as unknown as HTMLCanvasElement;
      const finalizedSink = createCanvasFrameSink(finalizedCanvas);
      expect(finalizedSink.present(finalizedCanvas, 100, 200)).toBe(true);
      // Simulate deviceStreamSession finalizer zeroing canvas backing store externally
      finalizedCanvas.width = 0;
      finalizedCanvas.height = 0;

      fakeDocument.hidden = true;
      for (const listener of docListeners.get("visibilitychange") ?? []) listener({} as Event);

      // Active off-DOM sink was soft-reclaimed (texture deleted, dimensions preserved, NOT disposed)
      expect(liveMock.gl.deleteTexture).toHaveBeenCalledTimes(1);
      expect(liveCanvas.width).toBe(100);
      expect(liveCanvas.height).toBe(200);
      expect(liveMock.loseContext).not.toHaveBeenCalled();

      // A second consecutive hide must STILL not misclassify the live off-DOM canvas as finalized
      fakeDocument.hidden = false;
      for (const listener of docListeners.get("visibilitychange") ?? []) listener({} as Event);
      fakeDocument.hidden = true;
      for (const listener of docListeners.get("visibilitychange") ?? []) listener({} as Event);
      expect(liveMock.loseContext).not.toHaveBeenCalled();
      expect(liveCanvas.width).toBe(100);
      expect(liveSink.present(liveCanvas, 100, 200)).toBe(true);

      // Externally zeroed off-DOM sink was fully disposed with WEBGL_lose_context
      expect(finalizedMock.loseContext).toHaveBeenCalledOnce();
      expect(finalizedSink.present(finalizedCanvas, 100, 200)).toBe(false);

      liveSink.dispose?.();
      expect(liveMock.loseContext).toHaveBeenCalledOnce();
      expect(liveCanvas.width).toBe(0);
      expect(liveCanvas.height).toBe(0);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
