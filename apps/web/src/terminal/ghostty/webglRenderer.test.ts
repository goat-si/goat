// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { releaseTerminalWebGL, TerminalRenderer } from "./webglRenderer.ts";
import type { Paint } from "./cursorOverlay.ts";

function makeMockGl(rendererName = "Apple M3 Max") {
  const loseContext = vi.fn();
  const deleteTexture = vi.fn();
  const deleteBuffer = vi.fn();
  let lost = false;
  const gl = {
    VERTEX_SHADER: 0x8b31,
    FRAGMENT_SHADER: 0x8b30,
    LINK_STATUS: 0x8b82,
    ARRAY_BUFFER: 0x8892,
    DYNAMIC_DRAW: 0x88e8,
    FLOAT: 0x1406,
    TEXTURE_2D: 0x0de1,
    RGBA8: 0x8058,
    TEXTURE_MIN_FILTER: 0x2801,
    TEXTURE_MAG_FILTER: 0x2800,
    NEAREST: 0x2600,
    UNPACK_PREMULTIPLY_ALPHA_WEBGL: 0x9241,
    UNPACK_SKIP_PIXELS: 0x0cf4,
    BLEND: 0x0be2,
    ONE: 1,
    ONE_MINUS_SRC_ALPHA: 0x0303,
    NO_ERROR: 0,
    RENDERER: 0x1f01,
    COLOR_BUFFER_BIT: 0x4000,
    SCISSOR_TEST: 0x0c11,
    TRIANGLE_STRIP: 5,
    RGBA: 0x1908,
    UNSIGNED_BYTE: 0x1401,
    drawingBufferWidth: 100,
    drawingBufferHeight: 40,
    isContextLost: () => lost,
    getExtension: vi.fn((name: string) => {
      if (name === "WEBGL_lose_context") {
        return {
          loseContext: () => {
            lost = true;
            loseContext();
          },
        };
      }
      return null;
    }),
    getParameter: vi.fn(() => rendererName),
    createProgram: vi.fn(() => ({})),
    createShader: vi.fn(() => ({})),
    shaderSource: vi.fn(),
    compileShader: vi.fn(),
    attachShader: vi.fn(),
    deleteShader: vi.fn(),
    linkProgram: vi.fn(),
    getProgramParameter: vi.fn(() => true),
    useProgram: vi.fn(),
    deleteProgram: vi.fn(),
    getUniformLocation: vi.fn(() => ({})),
    createBuffer: vi.fn(() => ({ id: "buf" })),
    bindBuffer: vi.fn(),
    bufferData: vi.fn(),
    bufferSubData: vi.fn(),
    deleteBuffer,
    enableVertexAttribArray: vi.fn(),
    vertexAttribPointer: vi.fn(),
    vertexAttribDivisor: vi.fn(),
    createTexture: vi.fn(() => ({ id: "tex" })),
    bindTexture: vi.fn(),
    texStorage2D: vi.fn(),
    texParameteri: vi.fn(),
    texSubImage2D: vi.fn(),
    deleteTexture,
    pixelStorei: vi.fn(),
    enable: vi.fn(),
    disable: vi.fn(),
    blendFunc: vi.fn(),
    getError: vi.fn(() => 0),
    viewport: vi.fn(),
    uniform2f: vi.fn(),
    clearColor: vi.fn(),
    clear: vi.fn(),
    scissor: vi.fn(),
    drawArraysInstanced: vi.fn(),
  };
  return { gl, loseContext, deleteTexture, deleteBuffer };
}

function makePaint(): Paint {
  const canvas = document.createElement("canvas");
  canvas.width = 100;
  canvas.height = 40;
  const ctx2d = {
    canvas,
    getTransform: () => ({ a: 1 }),
    clearRect: vi.fn(),
    fillRect: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    setTransform: vi.fn(),
    resetTransform: vi.fn(),
    fillText: vi.fn(),
  } as unknown as CanvasRenderingContext2D;
  return {
    context: ctx2d,
    snapshot: {
      rows: 1,
      cols: 10,
      rowData: [{ cells: [] }],
      dirtyRows: new Set([0]),
      foreground: { r: 255, g: 255, b: 255 },
      background: { r: 0, g: 0, b: 0 },
      cursorVisible: false,
      cursorBlinking: false,
      cursorX: 0,
      cursorY: 0,
    },
    metrics: { width: 8, height: 16, baseline: 12 },
    fontSize: 12,
    fontFamily: "monospace",
    padding: 4,
    originY: 4,
    forceFull: true,
    transparentBackground: false,
    cursorOn: false,
    focused: true,
    hoveredLinkRange: null,
  } as unknown as Paint;
}

describe("TerminalRenderer WebGL disposal & idle release (P1)", () => {
  afterEach(() => {
    document.body.replaceChildren();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("releases texture, buffer, canvas backing store, and WebGL context on releaseTerminalWebGL and re-initializes on next visible draw", () => {
    vi.stubGlobal("WebGL2RenderingContext", function WebGL2RenderingContext() {});
    const created: Array<ReturnType<typeof makeMockGl>> = [];
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (
      this: HTMLCanvasElement,
      type: string,
    ) {
      if (type === "webgl2") {
        const mock = makeMockGl("Apple M3 Max");
        created.push(mock);
        return mock.gl as unknown as RenderingContext;
      }
      if (type === "2d") {
        return {
          canvas: this,
          resetTransform: vi.fn(),
          setTransform: vi.fn(),
          clearRect: vi.fn(),
          fillRect: vi.fn(),
          fillText: vi.fn(),
        } as unknown as RenderingContext;
      }
      return origGetContext.call(this, type as "2d");
    });

    const mount = document.createElement("div");
    const target = document.createElement("canvas");
    target.width = 100;
    target.height = 40;
    mount.append(target);
    document.body.append(mount);
    let isVisible = true;
    const repaint = vi.fn();
    const renderer = new TerminalRenderer(mount, repaint, () => isVisible);
    const paint = makePaint();
    Object.defineProperty(paint.context, "canvas", { value: target });

    // Initial draw creates WebGL context.
    renderer.draw(paint);
    expect(created).toHaveLength(1);
    expect(mount.querySelector(".goat-ghostty-gpu")).not.toBeNull();
    expect(target.style.opacity).toBe("0");

    // Hiding releases GPU resources cleanly.
    isVisible = false;
    releaseTerminalWebGL(mount);
    expect(created[0]!.deleteTexture).toHaveBeenCalledTimes(1);
    expect(created[0]!.deleteBuffer).toHaveBeenCalledTimes(1);
    expect(created[0]!.loseContext).toHaveBeenCalledTimes(1);
    expect(mount.querySelector(".goat-ghostty-gpu")).toBeNull();
    expect(target.style.opacity).toBe("");

    // Draw while still hidden must NOT re-allocate a WebGL context.
    renderer.draw(paint);
    expect(created).toHaveLength(1);

    // Becoming visible again lazily re-initializes WebGL.
    isVisible = true;
    renderer.draw(paint);
    expect(created).toHaveLength(2);
    expect(mount.querySelector(".goat-ghostty-gpu")).not.toBeNull();

    renderer.dispose();
  });

  it("does not re-probe unsupported/SwiftShader drivers after releaseGpu()", () => {
    vi.stubGlobal("WebGL2RenderingContext", function WebGL2RenderingContext() {});
    const created: Array<ReturnType<typeof makeMockGl>> = [];
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((type: string) => {
      if (type === "webgl2") {
        const mock = makeMockGl("Google SwiftShader");
        created.push(mock);
        return mock.gl as unknown as RenderingContext;
      }
      return null;
    });

    const mount = document.createElement("div");
    const target = document.createElement("canvas");
    target.width = 100;
    target.height = 40;
    mount.append(target);
    document.body.append(mount);
    const renderer = new TerminalRenderer(mount, vi.fn(), () => true);
    const paint = makePaint();
    Object.defineProperty(paint.context, "canvas", { value: target });

    renderer.draw(paint);
    expect(created).toHaveLength(1);

    releaseTerminalWebGL(mount);
    renderer.draw(paint);
    // Must stay at 1 — never re-probe SwiftShader!
    expect(created).toHaveLength(1);
    renderer.dispose();
  });

  it("releases WebGL on document.hidden visibilitychange and repaints on return", () => {
    vi.stubGlobal("WebGL2RenderingContext", function WebGL2RenderingContext() {});
    const created: Array<ReturnType<typeof makeMockGl>> = [];
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (
      this: HTMLCanvasElement,
      type: string,
    ) {
      if (type === "webgl2") {
        const mock = makeMockGl("Apple M3 Max");
        created.push(mock);
        return mock.gl as unknown as RenderingContext;
      }
      if (type === "2d") {
        return {
          canvas: this,
          resetTransform: vi.fn(),
          setTransform: vi.fn(),
          clearRect: vi.fn(),
          fillRect: vi.fn(),
          fillText: vi.fn(),
        } as unknown as RenderingContext;
      }
      return origGetContext.call(this, type as "2d");
    });

    const mount = document.createElement("div");
    const target = document.createElement("canvas");
    target.width = 100;
    target.height = 40;
    mount.append(target);
    document.body.append(mount);
    const repaint = vi.fn();
    let hidden = false;
    vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
    const renderer = new TerminalRenderer(mount, repaint, () => !hidden);
    const paint = makePaint();
    Object.defineProperty(paint.context, "canvas", { value: target });

    renderer.draw(paint);
    expect(created).toHaveLength(1);

    hidden = true;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(created[0]!.loseContext).toHaveBeenCalledTimes(1);
    expect(mount.querySelector(".goat-ghostty-gpu")).toBeNull();

    hidden = false;
    document.dispatchEvent(new Event("visibilitychange"));
    expect(repaint).toHaveBeenCalledTimes(1);
    renderer.dispose();
  });

  it("forces a full 2D canvas repaint if WebGL throws mid-session on a partial-dirty frame", () => {
    vi.stubGlobal("WebGL2RenderingContext", function WebGL2RenderingContext() {});
    let shouldThrow = false;
    const origGetContext = HTMLCanvasElement.prototype.getContext;
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (
      this: HTMLCanvasElement,
      type: string,
    ) {
      if (type === "webgl2") {
        const mock = makeMockGl("Apple M3 Max");
        const origClear = mock.gl.clear;
        mock.gl.clear = vi.fn((...args: Parameters<typeof origClear>) => {
          if (shouldThrow) throw new Error("driver failure");
          return origClear(...args);
        });
        return mock.gl as unknown as RenderingContext;
      }
      if (type === "2d") {
        return {
          canvas: this,
          resetTransform: vi.fn(),
          setTransform: vi.fn(),
          clearRect: vi.fn(),
          fillRect: vi.fn(),
          fillText: vi.fn(),
        } as unknown as RenderingContext;
      }
      return origGetContext.call(this, type as "2d");
    });

    const mount = document.createElement("div");
    const target = document.createElement("canvas");
    target.width = 100;
    target.height = 40;
    mount.append(target);
    document.body.append(mount);
    const renderer = new TerminalRenderer(mount, vi.fn(), () => true);
    const paint = makePaint();
    Object.defineProperty(paint.context, "canvas", { value: target });

    // Initial full draw succeeds on WebGL (hides 2D canvas with opacity: "0").
    renderer.draw(paint);
    expect(target.style.opacity).toBe("0");

    // Trigger a driver failure on a partial-dirty frame with a non-empty background clear check.
    shouldThrow = true;
    const fillRectSpy = vi.mocked(paint.context.fillRect);
    fillRectSpy.mockClear();
    const partialPaint: Paint = {
      ...paint,
      forceFull: false,
      snapshot: { ...paint.snapshot, dirtyRows: new Set(), cols: 12 },
    };
    renderer.draw(partialPaint);

    // 2D fallback must restore opacity and perform a full background repaint (forceFull: true).
    expect(target.style.opacity).toBe("");
    expect(fillRectSpy).toHaveBeenCalled();
    renderer.dispose();
  });
});
