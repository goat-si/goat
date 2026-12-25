import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { GhosttyTerminalCore } from "./core";
import type { Paint } from "./cursorOverlay";
import { measureGhosttyCell } from "./renderer";
import { GhosttyTerminalSurface } from "./surface";
import { TerminalRenderer } from "./webglRenderer";

const light = { r: 246, g: 247, b: 249 };
const dark = { r: 17, g: 21, b: 28 };
const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
const mount = document.createElement("div");
const cleanups: (() => void)[] = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  mount.remove();
  vi.restoreAllMocks();
});

/** Runs the real shaders of headless Chromium, whose software driver the terminal would refuse. */
function admitWebGL(): () => HTMLCanvasElement {
  let gpu: HTMLCanvasElement | undefined;
  const original = HTMLCanvasElement.prototype.getContext;
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement, kind: string, attributes?: object) {
    if (kind !== "webgl2" || !attributes) return Reflect.apply(original, this, [kind, attributes]);
    gpu = this;
    const gl = Reflect.apply(original, this, [kind, { ...attributes, failIfMajorPerformanceCaveat: false }]) as WebGL2RenderingContext;
    const parameter = gl.getParameter.bind(gl);
    vi.spyOn(gl, "getParameter").mockImplementation((key) => (key === gl.RENDERER || key === 0x9246 ? "Test adapter" : parameter(key)));
    return gl;
  });
  return () => {
    if (!gpu) throw new Error("WebGL was not used");
    return gpu;
  };
}

function pixels(source: HTMLCanvasElement, x: number, y: number, width: number, height: number): Uint8ClampedArray {
  const copy = document.createElement("canvas");
  copy.width = width;
  copy.height = height;
  const context = copy.getContext("2d")!;
  context.drawImage(source, -x, -y);
  return context.getImageData(0, 0, width, height).data;
}

async function atlas(ratio: number, transparentBackground: boolean) {
  const gpu = admitWebGL();
  document.body.append(mount);
  const canvas = document.createElement("canvas");
  canvas.width = 640;
  canvas.height = 120;
  mount.replaceChildren(canvas);
  const context = canvas.getContext("2d")!;
  context.setTransform(ratio, 0, 0, ratio, 0, 0);
  const metrics = measureGhosttyCell(context, 14, "monospace", ratio);
  const core = await GhosttyTerminalCore.create(30, 3, metrics.width, metrics.height, { foreground: light, background: dark, cursor: light }, () => {});
  const renderer = new TerminalRenderer(mount, () => {}, () => true);
  cleanups.push(() => renderer.dispose(), () => core.dispose());
  const draw = () => {
    const paint: Paint = { context, metrics, fontFamily: "monospace", fontSize: 14, padding: 4, snapshot: core.snapshot(), forceFull: true, cursorOn: false, transparentBackground };
    renderer.draw(paint);
  };
  return { core, draw, gpu, metrics };
}

it.each([
  [1, false],
  [1.1, false],
  [1.25, false],
  [1.25, true],
  [2, false],
])("draws a letter from one atlas entry in every column at ratio %s, transparent %s", async (ratio, transparent) => {
  const { core, draw, gpu, metrics } = await atlas(ratio, transparent);
  const uploads = vi.spyOn(WebGL2RenderingContext.prototype, "texSubImage2D");
  core.write("ggggggggggggggggggggggggg");
  draw();
  expect(uploads).toHaveBeenCalledTimes(1);
  const width = Math.round(metrics.width * ratio);
  const at = (column: number) => [...pixels(gpu(), Math.floor((4 + 1e-6) * ratio) + column * width, 0, width, 40)];
  expect(at(20)).toEqual(at(3));
  expect(new Set(at(3)).size).toBeGreaterThan(3);
});

it("keeps no pixel of the old background after a theme change", async () => {
  const { core, draw, gpu } = await atlas(1, false);
  core.write("letters gjpqy\r\n\x1b[31mred\x1b[0m");
  draw();
  core.setTheme({ foreground: dark, background: light, cursor: dark });
  draw();
  const fresh = [...pixels(gpu(), 0, 0, 640, 120)];
  for (let index = 3; index < fresh.length; index += 4) if (fresh[index] !== 255) throw new Error("transparent pixel");
  // Every pixel lies between the letter's color and the new background, so none is darker than the darkest ink.
  const corner = fresh.slice(0, 3);
  expect(corner).toEqual([light.r, light.g, light.b]);
  let background = 0;
  for (let index = 0; index < fresh.length; index += 4) if (fresh[index] === light.r && fresh[index + 1] === light.g) background += 1;
  expect(background).toBeGreaterThan((fresh.length / 4) * 0.95);
});

for (const scheme of ["dark", "light"] as const) {
  it("draws a Korean composition and an RGBA image in the " + scheme + " grid", async () => {
    admitWebGL();
    await page.viewport(720, 300);
    mount.replaceChildren();
    mount.style.cssText = "position:relative;width:560px;height:170px;overflow:hidden";
    document.body.append(mount);
    const [foreground, background] = scheme === "dark" ? [light, dark] : [dark, light];
    mount.style.background = `rgb(${background.r}, ${background.g}, ${background.b})`;
    const surface = await GhosttyTerminalSurface.create(mount, {
      theme: { foreground, background, cursor: foreground },
      onData() {},
      beforeKey: () => true,
      onResize() {},
      onSelectionChange() {},
      onLinkActivate() {},
    });
    cleanups.push(() => surface.dispose());
    surface.focus();
    const [width, height] = [96, 48];
    const image = new Uint8Array(width * height * 4);
    for (let index = 0; index < width * height; index += 1)
      image.set([(index % width) * 2.6, Math.floor(index / width) * 5, 180, 255], index * 4);
    const base64 = btoa(String.fromCharCode(...image));
    let command = "";
    for (let at = 0; at < base64.length; at += 4096)
      command += "\x1b_G" + (at === 0 ? `a=T,f=32,s=${width},v=${height},i=1,q=2,` : "") + `m=${at + 4096 < base64.length ? 1 : 0};` + base64.slice(at, at + 4096) + "\x1b\\";
    const put = vi.spyOn(CanvasRenderingContext2D.prototype, "putImageData");
    surface.write("$ show gradient\r\n" + command + "\r\n$ echo ");
    await frame();
    await frame();
    expect(put).toHaveBeenCalledTimes(1);
    expect(mount.querySelector(".goat-ghostty-images:not([hidden])")).toBeTruthy();

    surface.input.dispatchEvent(new CompositionEvent("compositionstart"));
    surface.input.dispatchEvent(new CompositionEvent("compositionupdate", { data: "한" }));
    expect(surface.preedit.hidden).toBe(true);
    await frame();
    await page.screenshot({ element: mount, path: "__screenshots__/terminal-composition-" + scheme + ".png" });
    surface.write("\x1b_Ga=d,d=A\x1b\\");
    await frame();
    await frame();
    expect(mount.querySelector(".goat-ghostty-images:not([hidden])")).toBeNull();
  });
}
