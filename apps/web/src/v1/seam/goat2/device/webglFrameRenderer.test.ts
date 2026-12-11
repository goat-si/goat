import { describe, expect, it } from "vitest";
import { computeCanvasOutputSize, selectAdaptiveFilterMode } from "./webglFrameRenderer";

describe("adaptive frame sizing", () => {
  it("selects filters at exact boundaries", () => {
    expect([1, 0.95, 0.5].map(selectAdaptiveFilterMode)).toEqual(["bilinear", "mitchell", "tent"]);
  });
  it("preserves offscreen dimensions", () => {
    expect(computeCanvasOutputSize({ isConnected: false } as HTMLCanvasElement, 800, 600)).toEqual({width: 800, height: 600, zoom: 1});
  });
});

import { vi } from "vitest";
import { createWebGLFrameRenderer } from "./webglFrameRenderer";

it("uploads frames, caches uniforms, switches adaptive filters, survives context loss, and releases resources", () => {
  const listeners = new Map<string, EventListener>();
  const loseContext = vi.fn();
  const uniformLocs: Record<string, { name: string }> = {};
  const gl = {
    createShader: vi.fn(() => ({})), createProgram: vi.fn(() => ({})), createTexture: vi.fn(() => ({})),
    createVertexArray: vi.fn(() => ({})), texImage2D: vi.fn(), drawArrays: vi.fn(),
    shaderSource: vi.fn(), compileShader: vi.fn(), getShaderParameter: vi.fn(() => true), deleteShader: vi.fn(),
    attachShader: vi.fn(), linkProgram: vi.fn(), getProgramParameter: vi.fn(() => true),
    bindTexture: vi.fn(), texParameteri: vi.fn(), viewport: vi.fn(), useProgram: vi.fn(), bindVertexArray: vi.fn(),
    activeTexture: vi.fn(), pixelStorei: vi.fn(), uniform1i: vi.fn(), uniform2f: vi.fn(), uniform1f: vi.fn(),
    getUniformLocation: vi.fn((_p: unknown, name: string) => (uniformLocs[name] = { name })),
    deleteTexture: vi.fn(), deleteVertexArray: vi.fn(), deleteProgram: vi.fn(),
    getExtension: vi.fn(() => ({ loseContext })), UNPACK_FLIP_Y_WEBGL: 9240, TRIANGLES: 4,
  };
  const canvas = {
    width: 1, height: 1, isConnected: false, clientWidth: 0, clientHeight: 0,
    getContext: vi.fn(() => gl),
    addEventListener: (name: string, callback: EventListener) => listeners.set(name, callback),
    removeEventListener: (name: string) => listeners.delete(name),
  } as unknown as HTMLCanvasElement & { isConnected: boolean; clientWidth: number; clientHeight: number };
  const renderer = createWebGLFrameRenderer(canvas);
  expect(renderer.backend).toBe("webgl2");
  expect(canvas.getContext).toHaveBeenCalledWith("webgl2", expect.objectContaining({
    desynchronized: true,
    powerPreference: "high-performance",
    failIfMajorPerformanceCaveat: true,
    preserveDrawingBuffer: true,
  }));
  // Off-DOM -> 1:1 bilinear (mode 0)
  expect(renderer.present(canvas, 1000, 2000)).toBe(true);
  expect(gl.drawArrays).toHaveBeenCalledWith(4, 0, 3);
  expect(gl.pixelStorei).toHaveBeenLastCalledWith(9240, 0);
  expect(gl.uniform1i).toHaveBeenCalledWith(uniformLocs.u_filterMode, 0);
  // Connected at 0.7x -> Mitchell-Netravali bicubic (mode 1)
  vi.stubGlobal("devicePixelRatio", 1);
  try {
    canvas.isConnected = true;
    canvas.clientWidth = 700;
    canvas.clientHeight = 1400;
    expect(renderer.present(canvas, 1000, 2000)).toBe(true);
    expect(gl.uniform1i).toHaveBeenCalledWith(uniformLocs.u_filterMode, 1);
    // Connected at 0.4x -> 4-tap tent (mode 2)
    canvas.clientWidth = 400;
    canvas.clientHeight = 800;
    expect(renderer.present(canvas, 1000, 2000)).toBe(true);
    expect(gl.uniform1i).toHaveBeenCalledWith(uniformLocs.u_filterMode, 2);
  } finally {
    vi.unstubAllGlobals();
  }
  // Uniforms were cached once per program link (4 calls total across 3 draws)
  expect(gl.getUniformLocation).toHaveBeenCalledTimes(4);

  canvas.isConnected = false;
  expect(renderer.presentRgba(new Uint8Array(800), 10, 20, true)).toBe(true);
  expect(gl.pixelStorei).toHaveBeenLastCalledWith(9240, 1);

  const preventDefault = vi.fn();
  listeners.get("webglcontextlost")!({ preventDefault } as unknown as Event);
  expect(preventDefault).toHaveBeenCalledOnce();
  expect(renderer.present(canvas, 10, 20)).toBe(true);
  expect(gl.drawArrays).toHaveBeenCalledTimes(4);
  listeners.get("webglcontextrestored")!({} as Event);
  expect(renderer.present(canvas, 10, 20)).toBe(true);
  expect(gl.drawArrays).toHaveBeenCalledTimes(5);

  renderer.reclaim();
  // Soft reclaim frees GPU texture VRAM without zeroing live canvas dimensions
  expect(canvas.width).toBe(10);
  expect(canvas.height).toBe(20);
  expect(gl.deleteTexture).toHaveBeenCalledTimes(1);
  // Resumable after soft reclaim
  expect(renderer.present(canvas, 10, 20)).toBe(true);
  expect(gl.drawArrays).toHaveBeenCalledTimes(6);

  renderer.dispose();
  expect(gl.deleteProgram).toHaveBeenCalledTimes(1);
  expect(loseContext).toHaveBeenCalledOnce();
  expect(listeners.size).toBe(0);
  expect(canvas.width).toBe(0);
  expect(canvas.height).toBe(0);
  expect(renderer.present(canvas, 10, 20)).toBe(false);
});

it("falls back to ImageBitmapRenderingContext with synchronous OffscreenCanvas staging so borrowed bitmaps and mixed VideoFrames work safely", () => {
  class FakeImageBitmap {
    readonly tag: string;

    constructor(tag: string) {
      this.tag = tag;
    }
  }
  const stagedBitmaps: FakeImageBitmap[] = [];
  const drawImage = vi.fn();
  const putImageData = vi.fn();
  const createImageData = vi.fn((w: number, h: number) => ({ data: new Uint8ClampedArray(w * h * 4) }));
  class FakeOffscreenCanvas {
    public width: number;
    public height: number;

    constructor(width: number, height: number) {
      this.width = width;
      this.height = height;
    }
    getContext = vi.fn(() => ({ drawImage, createImageData, putImageData }));
    transferToImageBitmap = vi.fn(() => {
      const next = new FakeImageBitmap(`staged-${stagedBitmaps.length}`);
      stagedBitmaps.push(next);
      return next;
    });
  }
  vi.stubGlobal("ImageBitmap", FakeImageBitmap);
  vi.stubGlobal("OffscreenCanvas", FakeOffscreenCanvas);
  try {
    const transferFromImageBitmap = vi.fn();
    const getContext = vi.fn((kind: string) =>
      kind === "bitmaprenderer" ? { transferFromImageBitmap } : null,
    );
    const canvas = { width: 1, height: 1, isConnected: false, getContext } as unknown as HTMLCanvasElement;
    const renderer = createWebGLFrameRenderer(canvas);
    expect(renderer.backend).toBe("bitmaprenderer");
    // Borrowed ImageBitmap is staged rather than consumed directly
    const borrowed = new FakeImageBitmap("borrowed") as unknown as ImageBitmap;
    expect(renderer.present(borrowed, 320, 640)).toBe(true);
    expect(drawImage).toHaveBeenCalledWith(borrowed, 0, 0, 320, 640);
    expect(transferFromImageBitmap.mock.calls[0]?.[0]).toBe(stagedBitmaps[0]);
    expect(transferFromImageBitmap.mock.calls[0]?.[0]).not.toBe(borrowed);
    // Subsequent non-ImageBitmap frame (e.g. VideoFrame/HTMLCanvasElement) also succeeds synchronously
    expect(renderer.present(canvas, 320, 640)).toBe(true);
    expect(transferFromImageBitmap.mock.calls[1]?.[0]).toBe(stagedBitmaps[1]);
    // presentRgba snapshot also works through staging
    expect(renderer.presentRgba(new Uint8Array(16), 2, 2, true)).toBe(true);
    expect(putImageData).toHaveBeenCalledOnce();
    expect(transferFromImageBitmap.mock.calls[2]?.[0]).toBe(stagedBitmaps[2]);
    renderer.dispose();
    expect(transferFromImageBitmap).toHaveBeenLastCalledWith(null);
    expect(canvas.width).toBe(0);
    expect(canvas.height).toBe(0);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("sizes connected canvases by capped pixel ratio", () => {
  vi.stubGlobal("devicePixelRatio", 4);
  try {
    expect(computeCanvasOutputSize({isConnected: true, clientWidth: 100, clientHeight: 50} as HTMLCanvasElement, 1000, 1000)).toEqual({width: 300, height: 150, zoom: 0.15});
  } finally { vi.unstubAllGlobals(); }
});

describe("3D viewer GPU context & material disposal", () => {
  it("releases WEBGL_lose_context, zeroes canvas, and disposes imported phone screen material before modelSlot", async () => {
    vi.resetModules();
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const callOrder: string[] = [];
    const loseContext = vi.fn(() => callOrder.push("loseContext"));
    const rendererDispose = vi.fn(() => callOrder.push("renderer.dispose"));
    const forceContextLoss = vi.fn(() => callOrder.push("forceContextLoss"));
    const sceneDispose = vi.fn(() => callOrder.push("phone.dispose"));
    const modelAssetDispose = vi.fn(() => callOrder.push("asset.dispose"));
    const gl = {
      isContextLost: vi.fn(() => false),
      getExtension: vi.fn((name: string) => (name === "WEBGL_lose_context" ? { loseContext } : null)),
    };
    const three = await import("three");
    vi.doMock("three", () => ({
      ...three,
      WebGLRenderer: class FakeWebGLRenderer {
        outputColorSpace = "";
        properties = { get: () => ({}) };
        state = { bindTexture: vi.fn(), unbindTexture: vi.fn() };
        getContext = () => gl;
        setDrawingBufferSize = vi.fn();
        render = vi.fn();
        dispose = rendererDispose;
        forceContextLoss = forceContextLoss;
      },
    }));
    const importedRoot = new three.Group();
    const importedOrientation = new three.Group();
    importedRoot.add(importedOrientation);
    vi.doMock("../../../../../../../packages/v1/client-runtime/src/device/modelScene.ts", () => ({
      preloadDeviceModel: vi.fn(),
      loadDeviceModel: vi.fn(async () => ({ asset: new three.Group(), dispose: modelAssetDispose })),
      createImportedPhoneScene: vi.fn(() => ({
        root: importedRoot,
        orientation: importedOrientation,
        width: 1,
        height: 2,
        setDisplay: vi.fn(),
        screenPoint: vi.fn(() => null),
        dispose: sceneDispose,
      })),
    }));
    try {
      const { createPhoneViewer } = await import("../../packages/client-runtime/src/device/phoneViewer.ts");
      const canvas = {
        width: 400, height: 800,
        addEventListener: vi.fn(), removeEventListener: vi.fn(),
      } as unknown as HTMLCanvasElement;
      const source = { width: 390, height: 844, getContext: vi.fn(() => null) } as unknown as HTMLCanvasElement;
      const viewer = createPhoneViewer({
        canvas,
        source,
        model: { id: "iphone-18-pro", url: "/mock.glb" },
        onUnavailable: vi.fn(),
      });
      await vi.waitFor(() => {
        expect(viewer).toBeTruthy();
      });
      // Allow modelSlot async load to install imported scene
      await new Promise((r) => setTimeout(r, 10));
      viewer.dispose();

      expect(sceneDispose).toHaveBeenCalledOnce();
      expect(modelAssetDispose).toHaveBeenCalledOnce();
      expect(callOrder.indexOf("phone.dispose")).toBeLessThan(callOrder.indexOf("asset.dispose"));
      expect(rendererDispose).toHaveBeenCalledOnce();
      expect(loseContext).toHaveBeenCalledOnce();
      expect(canvas.width).toBe(0);
      expect(canvas.height).toBe(0);
    } finally {
      vi.doUnmock("three");
      vi.doUnmock("../../../../../../../packages/v1/client-runtime/src/device/modelScene.ts");
      vi.unstubAllGlobals();
      vi.resetModules();
    }
  });

  it("releases duo scene materials, surface canvases, environment, and WEBGL_lose_context on dispose", async () => {
    vi.resetModules();
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    const callOrder: string[] = [];
    const loseContext = vi.fn(() => callOrder.push("loseContext"));
    const rendererDispose = vi.fn(() => callOrder.push("renderer.dispose"));
    const duoSceneDispose = vi.fn(() => callOrder.push("duoScene.dispose"));
    const assetDispose = vi.fn(() => callOrder.push("asset.dispose"));
    const envDispose = vi.fn(() => callOrder.push("env.dispose"));
    const gl = {
      isContextLost: vi.fn(() => false),
      getExtension: vi.fn((name: string) => (name === "WEBGL_lose_context" ? { loseContext } : null)),
    };
    const surfaceCanvases: Array<{ width: number; height: number }> = [];
    vi.stubGlobal("document", {
      hidden: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      createElement: vi.fn(() => {
        const c = {
          width: 0, height: 0,
          getContext: vi.fn(() => ({ fillStyle: "", fillRect: vi.fn() })),
        };
        surfaceCanvases.push(c);
        return c;
      }),
    });
    const three = await import("three");
    vi.doMock("three", () => ({
      ...three,
      WebGLRenderer: class FakeWebGLRenderer {
        outputColorSpace = "";
        getContext = () => gl;
        setDrawingBufferSize = vi.fn();
        render = vi.fn();
        dispose = rendererDispose;
        forceContextLoss = vi.fn();
      },
      PMREMGenerator: class FakePMREM {
        fromScene = () => ({ texture: new three.Texture(), dispose: envDispose });
        dispose = vi.fn();
      },
    }));
    vi.doMock("../../../../../../../packages/v1/client-runtime/src/device/modelScene.ts", () => ({
      loadDeviceModel: vi.fn(async () => ({ asset: new three.Group(), dispose: assetDispose })),
    }));
    vi.doMock("../../../../../../../packages/v1/client-runtime/src/device/duoScene.ts", () => ({
      duoDisplayKey: () => "",
      duoFrameMatches: () => true,
      createDuoScene: vi.fn(() => ({
        root: new three.Group(),
        setAngle: vi.fn(),
        restFrames: () => [],
        leafRotation: () => new three.Quaternion(),
        hingeLeafAt: () => null,
        cancelInput: vi.fn(),
        screenPoint: () => null,
        dispose: duoSceneDispose,
      })),
    }));
    try {
      const { createDuoViewer } = await import("../../../../../../../packages/v1/client-runtime/src/device/duoViewer.ts");
      const canvas = {
        width: 500, height: 700,
        addEventListener: vi.fn(), removeEventListener: vi.fn(),
      } as unknown as HTMLCanvasElement;
      const viewer = createDuoViewer({
        canvas,
        sources: { 1: canvas, 3: canvas },
        model: { id: "iphone-duo", url: "/duo.glb" },
        onUnavailable: vi.fn(),
      });
      await new Promise((r) => setTimeout(r, 10));
      viewer.dispose();

      expect(duoSceneDispose).toHaveBeenCalledOnce();
      expect(assetDispose).toHaveBeenCalledOnce();
      expect(callOrder.indexOf("duoScene.dispose")).toBeLessThan(callOrder.indexOf("asset.dispose"));
      expect(envDispose).toHaveBeenCalledOnce();
      expect(rendererDispose).toHaveBeenCalledOnce();
      expect(loseContext).toHaveBeenCalledOnce();
      expect(canvas.width).toBe(0);
      expect(canvas.height).toBe(0);
      expect(surfaceCanvases.every((c) => c.width === 0 && c.height === 0)).toBe(true);
    } finally {
      vi.doUnmock("three");
      vi.doUnmock("../../../../../../../packages/v1/client-runtime/src/device/modelScene.ts");
      vi.doUnmock("../../../../../../../packages/v1/client-runtime/src/device/duoScene.ts");
      vi.unstubAllGlobals();
      vi.resetModules();
    }
  });

  it("preserves source aspect ratio on stale-orientation canvas resize and uses texSubImage2D for same-size frames", async () => {
    const { computeCanvasOutputSize, createWebGLFrameRenderer } = await import("./webglFrameRenderer");
    const stalePortraitCanvas = {
      isConnected: true,
      clientWidth: 300,
      clientHeight: 650,
    } as unknown as HTMLCanvasElement;
    const out = computeCanvasOutputSize(stalePortraitCanvas, 2556, 1179);
    expect(out.width).toBeGreaterThan(out.height);
    expect(out.width / out.height).toBeCloseTo(2556 / 1179, 1);

    const texImage2D = vi.fn();
    const texSubImage2D = vi.fn();
    const gl = {
      VERTEX_SHADER: 1,
      FRAGMENT_SHADER: 2,
      COMPILE_STATUS: 3,
      LINK_STATUS: 4,
      TEXTURE_2D: 5,
      TEXTURE0: 6,
      TEXTURE_WRAP_S: 7,
      TEXTURE_WRAP_T: 8,
      TEXTURE_MIN_FILTER: 9,
      TEXTURE_MAG_FILTER: 10,
      CLAMP_TO_EDGE: 11,
      LINEAR: 12,
      UNPACK_FLIP_Y_WEBGL: 13,
      RGBA: 14,
      UNSIGNED_BYTE: 15,
      TRIANGLES: 16,
      createShader: vi.fn(() => ({})),
      shaderSource: vi.fn(),
      compileShader: vi.fn(),
      getShaderParameter: vi.fn(() => true),
      deleteShader: vi.fn(),
      createProgram: vi.fn(() => ({})),
      attachShader: vi.fn(),
      linkProgram: vi.fn(),
      getProgramParameter: vi.fn(() => true),
      deleteProgram: vi.fn(),
      getUniformLocation: vi.fn(() => ({})),
      createVertexArray: vi.fn(() => ({})),
      deleteVertexArray: vi.fn(),
      createTexture: vi.fn(() => ({})),
      deleteTexture: vi.fn(),
      bindTexture: vi.fn(),
      texParameteri: vi.fn(),
      viewport: vi.fn(),
      useProgram: vi.fn(),
      bindVertexArray: vi.fn(),
      activeTexture: vi.fn(),
      pixelStorei: vi.fn(),
      texImage2D,
      texSubImage2D,
      uniform1i: vi.fn(),
      uniform2f: vi.fn(),
      uniform1f: vi.fn(),
      drawArrays: vi.fn(),
      getExtension: vi.fn(() => null),
    };
    const canvas = {
      isConnected: false,
      clientWidth: 0,
      clientHeight: 0,
      width: 0,
      height: 0,
      getContext: vi.fn((type: string) => (type === "webgl2" ? gl : null)),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    } as unknown as HTMLCanvasElement;
    const renderer = createWebGLFrameRenderer(canvas);
    const frame = {} as CanvasImageSource;
    expect(renderer.present(frame, 100, 200)).toBe(true);
    expect(renderer.present(frame, 100, 200)).toBe(true);
    expect(texImage2D).toHaveBeenCalledTimes(1);
    expect(texSubImage2D).toHaveBeenCalledTimes(1);
    // Size change reallocates with texImage2D
    expect(renderer.present(frame, 200, 100)).toBe(true);
    expect(texImage2D).toHaveBeenCalledTimes(2);
    renderer.dispose();
  });
});
