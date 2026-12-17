import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { GhosttyTerminalSurface } from "./surface";
import { GhosttyTerminalCore } from "./core";

const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const foreground = { r: 227, g: 231, b: 237 };
const background = { r: 17, g: 21, b: 28 };
const mount = document.createElement("div");
const sent: string[] = [];
let surface: GhosttyTerminalSurface;

async function start(light = false) {
  await page.viewport(720, 300);
  mount.style.cssText = "position:relative;width:560px;height:160px;overflow:hidden";
  document.body.append(mount);
  sent.length = 0;
  surface = await GhosttyTerminalSurface.create(mount, {
    theme: light
      ? { foreground: background, background: foreground, cursor: background }
      : { foreground, background, cursor: foreground },
    onData: (data) => {
      sent.push(data);
    },
    beforeKey: () => true,
    onResize() {},
    onSelectionChange() {},
    onLinkActivate() {},
  });
}

afterEach(() => {
  surface?.dispose();
  mount.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("echoes Android lowercase text once when keydown precedes insertText", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Linux; Android 14)");
  await start();
  surface.write("$ ");
  for (const [key, code, data] of [["a", "KeyA", "a"], ["Process", "", "q"]] as const) {
    const input = surface.input;
    input.dispatchEvent(new KeyboardEvent("keydown", { key, code, cancelable: true }));
    input.dispatchEvent(new InputEvent("beforeinput", { data, inputType: "insertText" }));
    input.value = data;
    input.dispatchEvent(new InputEvent("input", { data, inputType: "insertText" }));
    input.dispatchEvent(new KeyboardEvent("keyup", { key, code }));
  }
  surface.write(sent.join(""));
  await frame();
  await page.screenshot({ element: mount, path: "__screenshots__/android-terminal.png" });
  expect(sent).toEqual(["a", "q"]);
});

for (const scheme of ["dark", "light"]) {
  it("composites the cursor over a populated " + scheme + " grid", async () => {
    rendererName("Hardware test adapter");
    await start(scheme === "light");
    surface.focus();
    surface.write(
      "\x1b[1 q\x1b[44;97m main \x1b[0;34m\ue0b0\x1b[0m  ~/workspace\r\n$ echo 안녕하세요\r\n안녕하세요 · 日本語 · 🌍\r\n$ git status",
    );
    await frame();
    expect(mount.querySelector(".goat-ghostty-gpu:not([hidden])")).toBeTruthy();
    await page.screenshot({ element: mount, path: "__screenshots__/terminal-" + scheme + ".png" });
    const cursor = mount.querySelector<HTMLElement>(".goat-ghostty-cursor")!;
    expect(cursor).toBeTruthy();
    expect(getComputedStyle(cursor).animationPlayState).toBe("running");
    expect(cursor.getAnimations()).toHaveLength(1);
    const draws = vi.spyOn(WebGL2RenderingContext.prototype, "drawArraysInstanced");
    const snapshots = vi.spyOn(GhosttyTerminalCore.prototype, "snapshot");
    const animation = cursor.getAnimations()[0]!;
    animation.currentTime = 750;
    await frame();
    expect(getComputedStyle(cursor).opacity).toBe("0");
    expect(draws).not.toHaveBeenCalled();
    expect(snapshots).not.toHaveBeenCalled();
    surface.write("!");
    await frame();
    expect(getComputedStyle(cursor).opacity).toBe("1");
    animation.currentTime = 750;
    surface.input.value = "a";
    surface.input.dispatchEvent(new InputEvent("input", { data: "a", inputType: "insertText" }));
    await frame();
    expect(getComputedStyle(cursor).opacity).toBe("1");
    surface.setInputBlocked(true);
    await frame();
    expect(getComputedStyle(cursor).animationPlayState).toBe("paused");
    surface.setVisible(false);
    expect(cursor.hidden).toBe(true);
  });
}

it("veils only lagging shared resizes 120ms after dispatch and clears on sync or timeout", async () => {
  await start();
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.advanceTimersByTime(150);
  surface.setSharedGrid({ cols: surface.cols, rows: surface.rows });
  const resize = (width: number) => {
    mount.style.width = width + "px";
    surface.fit();
    window.dispatchEvent(new PointerEvent("pointerup"));
  };
  resize(640);
  const visible = () => !!mount.querySelector(".goat-ghostty-veil:not([hidden])");
  vi.advanceTimersByTime(119);
  expect(visible()).toBe(false);
  vi.advanceTimersByTime(1);
  expect(visible()).toBe(true);
  surface.setSharedGrid(surface.gridFor(640, 160));
  expect(visible()).toBe(false);
  resize(560);
  vi.advanceTimersByTime(120);
  expect(visible()).toBe(true);
  vi.advanceTimersByTime(2000);
  expect(visible()).toBe(false);
});

it("admits Korean Ctrl+I and keeps composition intact during paced synchronized output", async () => {
  await start();
  const snapshot = vi.spyOn(GhosttyTerminalCore.prototype, "snapshot");
  surface.write("\x1b[?2026h" + "x".repeat(70000) + "\x1b[?2026l");
  await frame();
  expect(snapshot).not.toHaveBeenCalled();
  surface.input.dispatchEvent(
    new KeyboardEvent("keydown", { key: "ㅑ", code: "KeyI", ctrlKey: true }),
  );
  surface.input.dispatchEvent(new CompositionEvent("compositionstart"));
  surface.input.dispatchEvent(new CompositionEvent("compositionend", { data: "한" }));
  expect(sent).toEqual(["\t", "한"]);
  for (let i = 0; i < 7; i++) await frame();
  expect(snapshot).toHaveBeenCalledTimes(1);
});

// Exercise real shaders in headless Chromium. Only the admission probe sees a synthetic renderer.
function rendererName(name: string) {
  const original = HTMLCanvasElement.prototype.getContext;
  const attempts: WebGLContextAttributes[] = [];
  const canvases: HTMLCanvasElement[] = [];
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (
    this: HTMLCanvasElement,
    kind: string,
    attributes?: WebGLContextAttributes,
  ) {
    if (kind !== "webgl2" || attributes === undefined)
      return Reflect.apply(original, this, [kind, attributes]);
    attempts.push(attributes);
    canvases.push(this);
    const gl = Reflect.apply(original, this, [
      kind,
      { ...attributes, failIfMajorPerformanceCaveat: false },
    ]) as WebGL2RenderingContext;
    if (!gl) throw new Error("The test browser must support WebGL2");
    const parameter = gl.getParameter.bind(gl);
    const renderer = gl.getExtension("WEBGL_debug_renderer_info")?.UNMASKED_RENDERER_WEBGL;
    vi.spyOn(gl, "getParameter").mockImplementation((key) =>
      key === renderer || key === gl.RENDERER ? name : parameter(key),
    );
    return gl;
  });
  return { attempts, canvases };
}

it("probes for a major caveat and draws with Canvas on software GL", async () => {
  const { attempts } = rendererName("ANGLE (SwiftShader)");
  const paint = vi.spyOn(CanvasRenderingContext2D.prototype, "fillText");
  await start();
  surface.write("software");
  await frame();
  expect(attempts[0]?.failIfMajorPerformanceCaveat).toBe(true);
  expect(mount.querySelector(".goat-ghostty-gpu")).toBeNull();
  expect(paint.mock.calls.some(([text]) => text === "software")).toBe(true);
});

it("retains clean rows, skips equal output, recovers the same frame across context loss", async () => {
  const { canvases } = rendererName("Hardware test adapter");
  const draw = vi.spyOn(WebGL2RenderingContext.prototype, "drawArraysInstanced");
  await start();
  surface.write("sample 한글\r\nsecond");
  await frame();
  expect(draw).toHaveBeenCalled();
  const gpu = canvases[0]!;
  const layer = mount.querySelector<HTMLElement>(".goat-ghostty-gpu")!;
  expect(mount.querySelectorAll("canvas")).toHaveLength(1);
  const capture = () => {
    const copy = document.createElement("canvas");
    copy.width = gpu.width;
    copy.height = gpu.height;
    copy.getContext("2d")!.drawImage(gpu, 0, 0);
    return copy.toDataURL();
  };
  const original = capture();
  const getRow = (y: number) => {
    const row = document.createElement("canvas");
    row.width = gpu.width;
    row.height = 14;
    row.getContext("2d")!.drawImage(gpu, 0, -y);
    return row.toDataURL();
  };
  const first = getRow(4);
  expect(first).not.toBe(getRow(100));
  draw.mockClear();
  surface.write("\rsecond");
  await frame();
  expect(draw).not.toHaveBeenCalled();
  surface.write("\rSECOND");
  await frame();
  expect(draw).toHaveBeenCalledTimes(1);
  expect(capture()).not.toEqual(original);
  expect(getRow(4)).toEqual(first);
  const extension = gpu.getContext("webgl2")!.getExtension("WEBGL_lose_context")!;
  const transition = (name: string) =>
    new Promise<void>((resolve) => gpu.addEventListener(name, () => resolve(), { once: true }));
  const lost = transition("webglcontextlost");
  extension.loseContext();
  await lost;
  expect(surface.canvas.style.opacity).not.toBe("0");
  expect(layer.hidden).toBe(true);
  surface.write("\rrecovered");
  await frame();
  const restored = transition("webglcontextrestored");
  extension.restoreContext();
  await restored;
  await frame();
  expect(layer.hidden).toBe(false);
  expect(getRow(4)).toEqual(first);
});

it("matches Canvas for transparent Powerline, selection, CJK, links and theme changes at fractional DPR", async () => {
  const { canvases } = rendererName("Hardware test adapter");
  const { TerminalRenderer } = await import("./webglRenderer");
  const { renderGhosttySnapshot, measureGhosttyCell } = await import("./renderer");
  const canvas = document.createElement("canvas");
  canvas.width = 600;
  canvas.height = 140;
  mount.replaceChildren(canvas);
  const context = canvas.getContext("2d")!;
  context.setTransform(1.25, 0, 0, 1.25, 0, 0);
  const metrics = measureGhosttyCell(context, 14, "monospace");
  const core = await GhosttyTerminalCore.create(
    36,
    4,
    metrics.width,
    metrics.height,
    { foreground, background, cursor: foreground },
    () => {},
  );
  const renderer = new TerminalRenderer(
    mount,
    () => {},
    () => true,
  );
  try {
    core.write("\x1b[44m main \x1b[0;34m\ue0b4\x1b[0m 한글 東京\r\nhttps://example.test");
    const compare = () => {
      const paint = {
        context,
        metrics,
        fontFamily: "monospace",
        fontSize: 14,
        padding: 4,
        snapshot: core.snapshot(),
        forceFull: true,
        cursorOn: false,
        transparentBackground: true,
        hoveredLinkRange: { start: { x: 0, y: 1 }, end: { x: 19, y: 1 } },
      };
      renderGhosttySnapshot(paint);
      renderer.draw(paint);
      const gpu = canvases[0]!;
      const layer = mount.querySelector<HTMLElement>(".goat-ghostty-gpu")!;
      expect(mount.querySelectorAll("canvas")).toHaveLength(1);
      expect(layer.hidden).toBe(false);
      const copy = document.createElement("canvas");
      copy.width = canvas.width;
      copy.height = canvas.height;
      const ctx = copy.getContext("2d")!;
      ctx.drawImage(gpu, 0, 0);
      const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
      const reference = context.getImageData(0, 0, canvas.width, canvas.height).data;
      let errors = 0;
      for (let i = 0; i < pixels.length; i += 4) {
        if (
          Math.abs(pixels[i + 3]! - reference[i + 3]!) > 1 ||
          (reference[i + 3]! > 200 && Math.abs(pixels[i]! - reference[i]!) > 1)
        )
          errors++;
      }
      expect(errors).toBe(0);
    };
    compare();
    core.selectAll();
    core.setTheme({ foreground: background, background: foreground, cursor: background });
    compare();
  } finally {
    renderer.dispose();
    core.dispose();
    canvas.remove();
  }
});
