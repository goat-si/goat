import { bitmapLayer } from "./bitmapLayer";
import { ghosttyColorsEqual, type GhosttyRow } from "./core";
import { ATLAS_SIZE, GlyphAtlas, hashRow, sameRow } from "./webglAtlas";
import { renderGhosttySnapshot } from "./renderer";
import type { Paint } from "./cursorOverlay";

const vertex = `#version 300 es
layout(location=0) in vec4 rect;
layout(location=1) in vec2 origin;
uniform vec2 viewport;
out vec2 uv;
void main() {
  vec2 offset = vec2(gl_VertexID & 1, gl_VertexID >> 1) * rect.zw;
  uv = (origin + offset) / float(${ATLAS_SIZE});
  vec2 p = (rect.xy + offset) / viewport;
  gl_Position = vec4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
}`;

const fragment = `#version 300 es
precision highp float;
in vec2 uv;
uniform sampler2D atlas;
out vec4 color;
void main() { color = texture(atlas, uv); }`;

export function softwareRenderer(name: string): boolean {
  return /swiftshader|llvmpipe|softpipe|mesa|software|basic render driver|lavapipe/i.test(name);
}

function supported(gl: WebGL2RenderingContext): boolean {
  const info = gl.getExtension("WEBGL_debug_renderer_info");
  return (
    !gl.isContextLost() &&
    !softwareRenderer(gl.getParameter(gl.RENDERER)) &&
    (!info || !softwareRenderer(gl.getParameter(info.UNMASKED_RENDERER_WEBGL)))
  );
}

function compile(
  gl: WebGL2RenderingContext,
  program: WebGLProgram,
  type: number,
  source: string,
): void {
  const shader = gl.createShader(type);
  if (!shader) throw new Error("Terminal shader unavailable");
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  gl.attachShader(program, shader);
  gl.deleteShader(shader);
}

class WebGLRenderer {
  private readonly gl: WebGL2RenderingContext;
  private readonly atlas: GlyphAtlas;
  private readonly viewport: WebGLUniformLocation;
  private readonly instances = new Float32Array(6 * 8192);
  private count = 0;
  private previous: Paint | null = null;
  private hashes = new Int32Array(0);
  private rows: GhosttyRow[] = [];
  private ratio = 0;

  constructor(gl: WebGL2RenderingContext) {
    this.gl = gl;
    const program = gl.createProgram();
    if (!program) throw new Error("No terminal program");
    compile(gl, program, gl.VERTEX_SHADER, vertex);
    compile(gl, program, gl.FRAGMENT_SHADER, fragment);
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS))
      throw new Error("Terminal shader link failed");
    gl.useProgram(program);
    gl.deleteProgram(program);
    const viewport = gl.getUniformLocation(program, "viewport");
    if (!viewport) throw new Error("Terminal viewport unavailable");
    this.viewport = viewport;
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, this.instances.byteLength, gl.DYNAMIC_DRAW);
    for (let i = 0; i < 2; i++) {
      gl.enableVertexAttribArray(i);
      gl.vertexAttribPointer(i, i === 0 ? 4 : 2, gl.FLOAT, false, 24, i * 16);
      gl.vertexAttribDivisor(i, 1);
    }
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGBA8, ATLAS_SIZE, ATLAS_SIZE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    if (gl.getError() !== gl.NO_ERROR) throw new Error("Terminal atlas unavailable");
    this.atlas = new GlyphAtlas(gl, this.flush);
  }

  private readonly emit = (
    slot: { u: number; v: number; width: number; height: number },
    x: number,
    y: number,
  ) => {
    const data = this.instances;
    if (this.count * 6 === data.length) this.flush();
    let i = this.count++ * 6;
    data[i++] = x;
    data[i++] = y;
    data[i++] = slot.width;
    data[i++] = slot.height;
    data[i++] = slot.u;
    data[i] = slot.v;
  };

  private readonly flush = () => {
    if (!this.count) return;
    const gl = this.gl;
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, this.instances, 0, this.count * 6);
    gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, this.count);
    this.count = 0;
  };

  draw(canvas: HTMLCanvasElement, paint: Paint): void {
    const { snapshot, metrics, context } = paint;
    const { width, height } = context.canvas;
    const ratio = context.getTransform().a;
    const gl = this.gl;
    const previous = this.previous;
    const resized = canvas.width !== width || canvas.height !== height;
    const reset =
      !previous ||
      resized ||
      this.ratio !== ratio ||
      previous.metrics !== metrics ||
      previous.originY !== paint.originY ||
      previous.snapshot.rows !== snapshot.rows ||
      previous.snapshot.cols !== snapshot.cols ||
      previous.selectionBackground !== paint.selectionBackground ||
      // Selected text can take the theme's text color; the row hash only sees the cells.
      !ghosttyColorsEqual(previous.snapshot.foreground, snapshot.foreground) ||
      !ghosttyColorsEqual(previous.snapshot.background, snapshot.background);
    if (resized || !previous) {
      canvas.width = width;
      canvas.height = height;
      canvas.style.width = context.canvas.style.width;
      canvas.style.height = context.canvas.style.height;
      if (gl.drawingBufferWidth !== width || gl.drawingBufferHeight !== height)
        throw new Error("Unsupported terminal backing size");
    }
    if (reset) {
      // Opaque glyphs hold the background they were drawn on.
      const sameGlyphs =
        previous?.metrics === metrics &&
        this.ratio === ratio &&
        ghosttyColorsEqual(previous.snapshot.background, snapshot.background);
      if (!sameGlyphs) this.atlas.clear();
      this.ratio = ratio;
      this.hashes = new Int32Array(snapshot.rows);
      this.rows = [];
      gl.viewport(0, 0, width, height);
      gl.uniform2f(this.viewport, width, height);
      const { r, g, b } = snapshot.background;
      if (paint.transparentBackground) gl.clearColor(0, 0, 0, 0);
      else gl.clearColor(r / 255, g / 255, b / 255, 1);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    const hoverChanged = previous?.hoveredLinkRange !== paint.hoveredLinkRange;
    const origin = paint.originY ?? paint.padding;
    for (let y = 0; y < snapshot.rows; y++) {
      if (!reset && !paint.forceFull && !hoverChanged && !snapshot.dirtyRows.has(y)) continue;
      const row = snapshot.rowData[y];
      if (!row) continue;
      const hash = hashRow(row);
      if (!reset && !hoverChanged && this.hashes[y] === hash && sameRow(this.rows[y], row))
        continue;
      this.rows[y] = row;
      this.hashes[y] = hash;
      const top = Math.round((origin + metrics.height * y) * ratio);
      const bottom = Math.round((origin + metrics.height * (y + 1)) * ratio);
      if (!reset) {
        gl.enable(gl.SCISSOR_TEST);
        gl.scissor(0, height - bottom, width, bottom - top);
        gl.clear(gl.COLOR_BUFFER_BIT);
        gl.disable(gl.SCISSOR_TEST);
      }
      this.atlas.row(paint, y, top, bottom - top, ratio, this.emit);
    }
    this.flush();
    this.previous = paint;
  }
}

/** The Canvas target keeps pointer capture, metrics and textarea geometry for
 * both backends. Reveal GL only after the complete first draw. */
export class TerminalRenderer {
  private gpu: HTMLCanvasElement | null = null;
  private layer: HTMLDivElement | null = null;
  private renderer: WebGLRenderer | null = null;
  private gl: WebGL2RenderingContext | null = null;
  private last: Paint | null = null;
  private attempted = false;
  private readonly mount: HTMLElement;
  private readonly repaint: () => void;
  private readonly visible: () => boolean;

  constructor(mount: HTMLElement, repaint: () => void, visible: () => boolean) {
    this.mount = mount;
    this.repaint = repaint;
    this.visible = visible;
  }

  private init(target: HTMLCanvasElement): void {
    this.attempted = true;
    if (typeof WebGL2RenderingContext === "undefined") return;
    const gpu = document.createElement("canvas");
    const gl = gpu.getContext("webgl2", {
      alpha: true,
      antialias: false,
      depth: false,
      stencil: false,
      preserveDrawingBuffer: true,
      failIfMajorPerformanceCaveat: true,
    });
    if (!gl) return;
    this.gl = gl;
    if (!supported(gl)) {
      this.dispose();
      return;
    }
    this.renderer = new WebGLRenderer(gl);
    this.gpu = gpu;
    this.layer = bitmapLayer(gpu, "goat-ghostty-gpu");
    gpu.addEventListener("webglcontextlost", this.lost);
    gpu.addEventListener("webglcontextrestored", this.restored);
    this.mount.insertBefore(this.layer, target);
  }

  draw(paint: Paint): void {
    this.last = paint;
    try {
      if (!this.attempted) this.init(paint.context.canvas);
      if (this.renderer && this.gpu && this.layer && !this.gl?.isContextLost()) {
        this.renderer.draw(this.gpu, paint);
        this.layer.hidden = false;
        paint.context.canvas.style.opacity = "0";
        return;
      }
    } catch {
      // A driver can reject a program, allocation or a particular backing size.
      this.dispose();
    }
    const switching = paint.context.canvas.style.opacity === "0";
    if (this.layer) this.layer.hidden = true;
    if (switching) paint.context.canvas.style.opacity = "";
    renderGhosttySnapshot(switching ? { ...paint, forceFull: true } : paint);
  }

  private readonly lost = (event: Event) => {
    event.preventDefault();
    this.renderer = null;
    if (this.layer) this.layer.hidden = true;
    if (this.last && this.visible()) this.draw({ ...this.last, forceFull: true });
  };

  private readonly restored = () => {
    if (!this.gl) return;
    try {
      if (supported(this.gl)) this.renderer = new WebGLRenderer(this.gl);
      else this.dispose();
    } catch {
      this.dispose();
    }
    this.repaint();
  };

  dispose(): void {
    this.gpu?.removeEventListener("webglcontextlost", this.lost);
    this.gpu?.removeEventListener("webglcontextrestored", this.restored);
    this.layer?.remove();
    this.layer = null;
    this.gl?.getExtension("WEBGL_lose_context")?.loseContext();
    this.gl = null;
    this.renderer = null;
    this.gpu = null;
  }
}
