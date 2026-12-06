export type AdaptiveFilterMode = "bilinear" | "mitchell" | "tent";
export const selectAdaptiveFilterMode = (zoom: number): AdaptiveFilterMode =>
  zoom > 0.95 ? "bilinear" : zoom > 0.5 ? "mitchell" : "tent";

export function computeCanvasOutputSize(canvas: HTMLCanvasElement, sourceWidth: number, sourceHeight: number) {
  if (!canvas.isConnected || canvas.clientWidth <= 0 || canvas.clientHeight <= 0) {
    return { width: sourceWidth, height: sourceHeight, zoom: 1 };
  }
  const dpr = Math.min(3, Math.max(1, globalThis.devicePixelRatio || 1));
  const targetW = canvas.clientWidth * dpr;
  const targetH = canvas.clientHeight * dpr;
  // When a device rotates before React commits the new CSS frame layout, clientWidth/clientHeight
  // temporarily carry the opposite orientation; preserve source aspect ratio instead of stretching.
  const orientationMismatch =
    (sourceWidth > sourceHeight && targetW < targetH) ||
    (sourceHeight > sourceWidth && targetH < targetW);
  if (orientationMismatch) {
    const scale = Math.min(1, Math.max(targetW, targetH) / Math.max(sourceWidth, sourceHeight));
    const width = Math.max(1, Math.round(sourceWidth * scale));
    const height = Math.max(1, Math.round(sourceHeight * scale));
    return { width, height, zoom: Math.min(width / sourceWidth, height / sourceHeight) };
  }
  const width = Math.min(sourceWidth, Math.max(1, Math.round(targetW)));
  const height = Math.min(sourceHeight, Math.max(1, Math.round(targetH)));
  return { width, height, zoom: Math.min(width / sourceWidth, height / sourceHeight) };
}

export interface WebGLFrameRenderer {
  readonly backend: "webgl2" | "bitmaprenderer" | "2d" | "none";
  readonly present: (source: CanvasImageSource, width: number, height: number) => boolean;
  readonly presentRgba: (pixels: Uint8Array, width: number, height: number, flipY?: boolean) => boolean;
  readonly reclaim: () => void;
  readonly dispose: () => void;
}

const vertex = `#version 300 es
out vec2 uv;
void main() {
 vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
 uv = vec2(p.x, 1.0 - p.y); gl_Position = vec4(p * 2.0 - 1.0, 0, 1);
}`;
const fragment = `#version 300 es
precision highp float;
uniform sampler2D u_tex;
uniform vec2 u_texSize;
uniform float u_zoom;
uniform int u_filterMode;
in vec2 uv; out vec4 color;
float weight(float x) {
 x = abs(x);
 if (x < 1.0) return ((7.0*x - 12.0)*x*x + 16.0/3.0)/6.0;
 if (x < 2.0) return (((-7.0/3.0*x + 12.0)*x - 20.0)*x + 32.0/3.0)/6.0;
 return 0.0;
}
void main() {
 if (u_filterMode == 0) { color = texture(u_tex, uv); return; }
 if (u_filterMode == 2) {
  vec2 d = 0.5 / u_texSize / max(u_zoom, 0.05);
  color = (texture(u_tex, uv + vec2(-d.x,-d.y)) + texture(u_tex, uv + vec2(d.x,-d.y)) + texture(u_tex, uv + vec2(-d.x,d.y)) + texture(u_tex, uv + d))*0.25; return;
 }
 vec2 pos = uv*u_texSize - 0.5; vec2 base = floor(pos); vec2 f = pos-base;
 vec4 sum = vec4(0.0);
 for (int y=-1;y<=2;y++) for (int x=-1;x<=2;x++) {
  vec2 p = (base + vec2(float(x),float(y)) + 0.5)/u_texSize;
  sum += texture(u_tex,p)*weight(float(x)-f.x)*weight(float(y)-f.y);
 }
 color = clamp(sum, 0.0, 1.0);
}`;

export function createWebGLFrameRenderer(
  canvas: HTMLCanvasElement,
  options?: { readonly preferBitmapRenderer?: boolean; readonly consumeImageBitmap?: boolean },
): WebGLFrameRenderer {
  let disposed = false;
  const size = (width: number, height: number) => {
    const out = computeCanvasOutputSize(canvas, width, height);
    if (canvas.width !== out.width) canvas.width = out.width;
    if (canvas.height !== out.height) canvas.height = out.height;
    return out;
  };
  let gl: WebGL2RenderingContext | null = null;
  try { gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false, desynchronized: true, powerPreference: "high-performance", failIfMajorPerformanceCaveat: true, preserveDrawingBuffer: true }); } catch { /* unsupported */ }
  if (gl && [gl.createShader, gl.createProgram, gl.createTexture, gl.texImage2D, gl.drawArrays, gl.createVertexArray].every(fn => typeof fn === "function")) {
    const g = gl;
    let program: WebGLProgram | null = null;
    let vao: WebGLVertexArrayObject | null = null;
    let texture: WebGLTexture | null = null;
    let uniforms: {
      tex: WebGLUniformLocation | null;
      texSize: WebGLUniformLocation | null;
      zoom: WebGLUniformLocation | null;
      filterMode: WebGLUniformLocation | null;
    } | null = null;
    let lost = false;
    let allocatedWidth = 0;
    let allocatedHeight = 0;
    const onLost = (event: Event) => { event.preventDefault(); lost = true; program = null; uniforms = null; vao = null; texture = null; allocatedWidth = 0; allocatedHeight = 0; };
    const onRestored = () => { lost = false; };
    canvas.addEventListener("webglcontextlost", onLost);
    canvas.addEventListener("webglcontextrestored", onRestored);
    const init = () => {
      if (!program) {
        const compile = (type: number, source: string) => {
          const shader = g.createShader(type);
          if (!shader) throw new Error("Cannot create frame shader");
          g.shaderSource(shader, source); g.compileShader(shader);
          if (!g.getShaderParameter(shader, g.COMPILE_STATUS)) { const message = g.getShaderInfoLog(shader); g.deleteShader(shader); throw new Error(`Frame shader: ${message}`); }
          return shader;
        };
        const vs = compile(g.VERTEX_SHADER, vertex);
        let fs: WebGLShader | null = null;
        try {
          fs = compile(g.FRAGMENT_SHADER, fragment);
          const next = g.createProgram();
          if (!next) throw new Error("Cannot create frame program");
          g.attachShader(next, vs); g.attachShader(next, fs); g.linkProgram(next);
          if (!g.getProgramParameter(next, g.LINK_STATUS)) { const message = g.getProgramInfoLog(next); g.deleteProgram(next); throw new Error(`Frame program: ${message}`); }
          program = next;
          uniforms = {
            tex: g.getUniformLocation(next, "u_tex"),
            texSize: g.getUniformLocation(next, "u_texSize"),
            zoom: g.getUniformLocation(next, "u_zoom"),
            filterMode: g.getUniformLocation(next, "u_filterMode"),
          };
        } finally { g.deleteShader(vs); if (fs) g.deleteShader(fs); }
      }
      if (!vao) vao = g.createVertexArray();
      if (!texture) {
        texture = g.createTexture();
        if (!texture) throw new Error("Cannot create frame texture");
        g.bindTexture(g.TEXTURE_2D, texture);
        g.texParameteri(g.TEXTURE_2D, g.TEXTURE_WRAP_S, g.CLAMP_TO_EDGE);
        g.texParameteri(g.TEXTURE_2D, g.TEXTURE_WRAP_T, g.CLAMP_TO_EDGE);
        g.texParameteri(g.TEXTURE_2D, g.TEXTURE_MIN_FILTER, g.LINEAR);
        g.texParameteri(g.TEXTURE_2D, g.TEXTURE_MAG_FILTER, g.LINEAR);
      }
      if (!vao) throw new Error("Cannot create frame vertex array");
    };
    const draw = (source: CanvasImageSource | Uint8Array, width: number, height: number, flip: boolean) => {
      if (disposed || width <= 0 || height <= 0) return false;
      if (lost) return true;
      try {
        const out = size(width, height); init();
        const loc = uniforms;
        if (!program || !vao || !texture || !loc) return false;
        g.viewport(0, 0, out.width, out.height); g.useProgram(program); g.bindVertexArray(vao);
        g.activeTexture(g.TEXTURE0); g.bindTexture(g.TEXTURE_2D, texture);
        g.pixelStorei(g.UNPACK_FLIP_Y_WEBGL, flip ? 1 : 0);
        if (source instanceof Uint8Array) {
          if (allocatedWidth === width && allocatedHeight === height && typeof g.texSubImage2D === "function") {
            g.texSubImage2D(g.TEXTURE_2D, 0, 0, 0, width, height, g.RGBA, g.UNSIGNED_BYTE, source);
          } else {
            g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, width, height, 0, g.RGBA, g.UNSIGNED_BYTE, source);
            allocatedWidth = width;
            allocatedHeight = height;
          }
        } else if (allocatedWidth === width && allocatedHeight === height && typeof g.texSubImage2D === "function") {
          g.texSubImage2D(g.TEXTURE_2D, 0, 0, 0, g.RGBA, g.UNSIGNED_BYTE, source as TexImageSource);
        } else {
          g.texImage2D(g.TEXTURE_2D, 0, g.RGBA, g.RGBA, g.UNSIGNED_BYTE, source as TexImageSource);
          allocatedWidth = width;
          allocatedHeight = height;
        }
        g.uniform1i(loc.tex, 0);
        g.uniform2f(loc.texSize, width, height);
        g.uniform1f(loc.zoom, out.zoom);
        g.uniform1i(loc.filterMode, {bilinear: 0, mitchell: 1, tent: 2}[selectAdaptiveFilterMode(out.zoom)]);
        g.drawArrays(g.TRIANGLES, 0, 3); return true;
      } catch { return false; }
    };
    // Soft reclaim frees GPU texture VRAM without zeroing live canvas dimensions
    // (preserving 3D source canvas contracts and distinguishing live canvases from finalized ones).
    const reclaim = () => { if (texture) g.deleteTexture(texture); texture = null; allocatedWidth = 0; allocatedHeight = 0; };
    return { backend: "webgl2", present: (source, w, h) => draw(source, w, h, false), presentRgba: (pixels, w, h, flip = false) => draw(pixels, w, h, flip), reclaim,
      dispose() { if (disposed) return; reclaim(); disposed = true; if (vao) g.deleteVertexArray(vao); if (program) g.deleteProgram(program); vao = null; program = null; uniforms = null; canvas.removeEventListener("webglcontextlost", onLost); canvas.removeEventListener("webglcontextrestored", onRestored); g.getExtension("WEBGL_lose_context")?.loseContext(); canvas.width = canvas.height = 0; } };
  }
  const get2d = () => { try { const ctx = canvas.getContext("2d", {alpha: false, desynchronized: true}) ?? canvas.getContext("2d"); return ctx && typeof ctx.drawImage === "function" ? ctx : null; } catch { return null; } };
  const getBitmap = () => { try { const ctx = canvas.getContext("bitmaprenderer"); return ctx && typeof ctx.transferFromImageBitmap === "function" ? ctx : null; } catch { return null; } };
  let context: CanvasRenderingContext2D | null = null;
  let bitmap: ImageBitmapRenderingContext | null = null;
  let staging: OffscreenCanvas | null = null;
  let stagingCtx: OffscreenCanvasRenderingContext2D | null = null;
  const ensureStaging = (w: number, h: number) => {
    if (typeof OffscreenCanvas === "undefined") return null;
    if (!staging) {
      staging = new OffscreenCanvas(w, h);
      stagingCtx = staging.getContext("2d", { alpha: false });
    } else if (staging.width !== w || staging.height !== h) {
      staging.width = w;
      staging.height = h;
    }
    return staging && stagingCtx ? { canvas: staging, ctx: stagingCtx } : null;
  };
  if (options?.preferBitmapRenderer) bitmap = getBitmap();
  if (!bitmap) context = get2d();
  if (!bitmap && !context) bitmap = getBitmap();
  const reclaimFallback = () => {
    if (staging) { staging.width = 0; staging.height = 0; }
  };
  const disposeFallback = () => {
    if (disposed) return;
    disposed = true;
    reclaimFallback();
    staging = null;
    stagingCtx = null;
    bitmap?.transferFromImageBitmap(null);
    canvas.width = canvas.height = 0;
  };
  return {
    backend: bitmap ? "bitmaprenderer" : context ? "2d" : "none",
    present(source, w, h) {
      if (disposed || w <= 0 || h <= 0) return false;
      if (bitmap) {
        const out = size(w, h);
        if (options?.consumeImageBitmap && typeof ImageBitmap !== "undefined" && source instanceof ImageBitmap) {
          bitmap.transferFromImageBitmap(source);
          return true;
        }
        // Synchronously stage borrowed CanvasImageSource (VideoFrame, ImageBitmap, Canvas, Video)
        // via OffscreenCanvas so caller-owned frames are never neutered and mixed streams never stall.
        const stage = ensureStaging(out.width, out.height);
        if (stage) {
          stage.ctx.drawImage(source, 0, 0, out.width, out.height);
          bitmap.transferFromImageBitmap(stage.canvas.transferToImageBitmap());
          return true;
        }
        if (typeof ImageBitmap !== "undefined" && source instanceof ImageBitmap) {
          bitmap.transferFromImageBitmap(source);
          return true;
        }
        return false;
      }
      if (!context) return false;
      const out = size(w, h);
      context.drawImage(source, 0, 0, out.width, out.height);
      return true;
    },
    presentRgba(pixels, w, h, flip = false) {
      if (disposed || w <= 0 || h <= 0) return false;
      if (bitmap) {
        const stage = ensureStaging(w, h);
        if (!stage) return false;
        canvas.width = w; canvas.height = h;
        const image = stage.ctx.createImageData(w, h);
        for (let y = 0; y < h; y++) image.data.set(pixels.subarray((flip ? h - 1 - y : y) * w * 4, (flip ? h - y : y + 1) * w * 4), y * w * 4);
        stage.ctx.putImageData(image, 0, 0);
        bitmap.transferFromImageBitmap(stage.canvas.transferToImageBitmap());
        return true;
      }
      if (!context) return false;
      // putImageData cannot scale, so retain the full-size snapshot.
      canvas.width = w; canvas.height = h;
      const image = context.createImageData(w, h);
      for (let y = 0; y < h; y++) image.data.set(pixels.subarray((flip ? h - 1 - y : y) * w * 4, (flip ? h - y : y + 1) * w * 4), y * w * 4);
      context.putImageData(image, 0, 0); return true;
    },
    reclaim: reclaimFallback,
    dispose: disposeFallback,
  };
}
