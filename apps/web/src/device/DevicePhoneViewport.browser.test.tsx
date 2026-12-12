import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { resolveDeviceShape } from "~/features/phone/viewer/shapeProfile.ts";
import type { DeviceScreenSize, DeviceStreamClient } from "~/runtime-overrides/client-runtime/device/stream.ts";
import { DevicePhoneViewport } from "../components/device/DevicePhoneViewport";
import { deviceKeyboard, deviceModel } from "../components/device/deviceModels";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
});

function makeTestSourceCanvas(): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = 390;
  canvas.height = 844;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    const grad = ctx.createLinearGradient(0, 0, 390, 844);
    grad.addColorStop(0, "#1d4ed8");
    grad.addColorStop(1, "#10b981");
    ctx.fillStyle = grad;
    ctx.fillRect(0, 0, 390, 844);
    ctx.fillStyle = "#ffffff";
    ctx.fillRect(60, 120, 270, 80);
  }
  return canvas;
}

describe("DevicePhoneViewport 3D GLB rendering", () => {
  it("loads the iPad and Magic Keyboard and renders them in WebGL", async () => {
    const model = deviceModel("ios", "GOAT Dev iPad")!;
    const accessory = deviceKeyboard("ios", "GOAT Dev iPad")!;
    for (const asset of [model, accessory]) {
      const response = await fetch(asset.url);
      expect(response.ok).toBe(true);
      const bytes = new Uint8Array(await response.arrayBuffer());
      expect(String.fromCharCode(...bytes.slice(0, 4))).toBe("glTF");
      expect(bytes.length).toBeGreaterThan(1000);
    }
    const screen: DeviceScreenSize = { width: 2064, height: 2752, orientation: "portrait" };
    const profile = resolveDeviceShape({
      platform: "ios",
      name: "GOAT Dev iPad",
      portraitAspect: screen.width / screen.height,
    });
    const onUnavailable = vi.fn();
    let reset: (() => void) | null = null;
    const host = document.createElement("div");
    host.style.cssText = "width:480px;height:760px;position:relative";
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { root.unmount(); host.remove(); });
    const client = {
      start: () => {}, stop: () => {}, sendTouch: () => {}, sendKey: () => {},
      sendText: () => {}, pressButton: () => {}, rotate: () => {}, setDuoPanels: () => {},
      controlDuo: () => Promise.resolve(null),
    } as unknown as DeviceStreamClient;
    root.render(<DevicePhoneViewport profile={profile} model={model} accessory={accessory}
      source={makeTestSourceCanvas()} screen={screen} foldAngle={null} client={client}
      onFrameListener={() => {}} onResetReady={(value) => { reset = value; }}
      onInputCancel={() => {}} onUnavailable={onUnavailable} />);
    await vi.waitFor(() => {
      expect(host.querySelector("canvas")).not.toBeNull();
      expect(reset).not.toBeNull();
    }, { timeout: 15_000 });
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(onUnavailable).not.toHaveBeenCalled();
  });
  it("loads iphone-18-pro.glb, renders the 3D frame onto WebGL, and forwards touch input", async () => {
    const model = deviceModel("ios", "iPhone 18 Pro");
    expect(model).not.toBeNull();
    expect(model?.id).toBe("iphone-18-pro");

    // Verify the Vite-served .glb asset is fetchable and starts with the glTF binary magic header.
    const resp = await fetch(model!.url);
    expect(resp.ok).toBe(true);
    const buf = new Uint8Array(await resp.arrayBuffer());
    expect(buf.byteLength).toBeGreaterThan(100_000);
    expect(String.fromCharCode(buf[0]!, buf[1]!, buf[2]!, buf[3]!)).toBe("glTF");

    const source = makeTestSourceCanvas();
    const screen: DeviceScreenSize = { width: 390, height: 844, orientation: "portrait" };
    const profile = resolveDeviceShape({
      platform: "ios",
      name: "iPhone 18 Pro",
      portraitAspect: screen.width / screen.height,
    });
    const touches: Array<{ type: string; x: number; y: number }> = [];
    const onUnavailable = vi.fn();
    let frameListener: (() => void) | null = null;
    let resetFn: (() => void) | null = null;
    let cancelFn: (() => void) | null = null;

    const fakeClient = {
      start: () => {},
      stop: () => {},
      sendTouch: (type: "end" | "cancel" | "begin" | "move", x: number, y: number) => {
        touches.push({ type, x, y });
      },
      sendKey: () => {},
      sendText: () => {},
      pressButton: () => {},
      rotate: () => {},
      setDuoPanels: () => {},
      controlDuo: () => Promise.resolve(null),
    } as unknown as DeviceStreamClient;

    const host = document.createElement("div");
    host.style.cssText = "width:480px;height:760px;position:relative";
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });

    root.render(
      <DevicePhoneViewport
        profile={profile}
        model={model}
        accessory={null}
        source={source}
        screen={screen}
        foldAngle={null}
        client={fakeClient}
        onFrameListener={(listener) => {
          frameListener = listener;
        }}
        onResetReady={(reset) => {
          resetFn = reset;
        }}
        onInputCancel={(cancel) => {
          cancelFn = cancel;
        }}
        onUnavailable={onUnavailable}
      />,
    );

    let canvas: HTMLCanvasElement | null = null;
    await vi.waitFor(
      () => {
        canvas = host.querySelector("canvas");
        expect(canvas).not.toBeNull();
        expect(resetFn).not.toBeNull();
        expect(cancelFn).not.toBeNull();
        expect(frameListener).not.toBeNull();
        expect(canvas!.width).toBeGreaterThan(0);
        expect(canvas!.height).toBeGreaterThan(0);
      },
      { timeout: 15_000 },
    );

    (frameListener as (() => void) | null)?.();
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(onUnavailable).not.toHaveBeenCalled();

    // Pointer down/up at the center of the 3D screen maps to touch begin/end.
    const rect = canvas!.getBoundingClientRect();
    const cx = rect.left + rect.width / 2;
    const cy = rect.top + rect.height / 2;
    canvas!.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        pointerId: 1,
        button: 0,
        clientX: cx,
        clientY: cy,
      }),
    );
    canvas!.dispatchEvent(
      new PointerEvent("pointerup", {
        bubbles: true,
        pointerId: 1,
        button: 0,
        clientX: cx,
        clientY: cy,
      }),
    );

    expect(touches.some((t) => t.type === "begin")).toBe(true);
    expect(touches.some((t) => t.type === "end")).toBe(true);
  });

  it("rotates 3D phoneViewer without calling texImage2D on Three.js immutable CanvasTexture (zero WebGL2 errors)", async () => {
    const { createPhoneViewer } = await import("~/features/phone/viewer/phoneViewer.ts");
    const canvas = document.createElement("canvas");
    canvas.style.cssText = "width:360px;height:640px";
    document.body.append(canvas);
    const source = makeTestSourceCanvas(); // 390x844 portrait
    const onUnavailable = vi.fn();
    const viewer = createPhoneViewer({
      canvas,
      source,
      onUnavailable,
      profile: resolveDeviceShape({
        platform: "ios",
        name: "iPhone 18 Pro",
        portraitAspect: 390 / 844,
      }),
    });
    cleanups.push(() => {
      viewer.dispose();
      canvas.remove();
    });

    viewer.resize(360, 640, 1);
    viewer.setScreen({ width: 390, height: 844, orientation: "portrait" });
    viewer.frameUpdated();
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    const gl = canvas.getContext("webgl2");
    expect(gl).not.toBeNull();
    // Drain any baseline error state before rotation test.
    while (gl!.getError() !== gl!.NO_ERROR) {}

    // Rotate to landscape 844x390: presentFrame must NOT invoke texImage2D on Three.js immutable storage.
    const landscapeFrame = document.createElement("canvas");
    landscapeFrame.width = 844;
    landscapeFrame.height = 390;
    const directOnMismatch = viewer.presentFrame(landscapeFrame, 844, 390);
    expect(directOnMismatch).toBe(false);
    expect(gl!.getError()).toBe(gl!.NO_ERROR);

    // Fallback path resizes source canvas + triggers frameUpdated() -> updateLayout() allocates new CanvasTexture.
    source.width = 844;
    source.height = 390;
    viewer.setScreen({ width: 844, height: 390, orientation: "landscape_left" });
    viewer.frameUpdated();
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    expect(gl!.getError()).toBe(gl!.NO_ERROR);

    // Subsequent matching-size frame takes the zero-copy texSubImage2D fast path with zero WebGL2 errors.
    expect(viewer.presentFrame(landscapeFrame, 844, 390)).toBe(true);
    expect(gl!.getError()).toBe(gl!.NO_ERROR);
    expect(onUnavailable).not.toHaveBeenCalled();
  });

  it("hands the GPU snapshot of a directly uploaded frame to the injected frame renderer upload on dispose", async () => {
    const { createPhoneViewer } = await import("~/features/phone/viewer/phoneViewer.ts");
    const canvas = document.createElement("canvas");
    canvas.style.cssText = "width:360px;height:640px";
    document.body.append(canvas);
    cleanups.push(() => canvas.remove());
    const source = makeTestSourceCanvas(); // 390x844 portrait
    const presentRgbaSnapshot = vi.fn((_canvas: HTMLCanvasElement, _pixels: Uint8Array, _width: number, _height: number, _flipY: boolean) => true);
    const viewer = createPhoneViewer({
      canvas,
      source,
      onUnavailable: vi.fn(),
      presentRgbaSnapshot,
      profile: resolveDeviceShape({ platform: "ios", name: "iPhone 18 Pro", portraitAspect: 390 / 844 }),
    });
    viewer.resize(360, 640, 1);
    viewer.setScreen({ width: 390, height: 844, orientation: "portrait" });
    viewer.frameUpdated();
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));

    // A matching-size frame takes the direct texSubImage2D path, so the source canvas lags behind the GPU texture.
    expect(viewer.presentFrame(makeTestSourceCanvas(), 390, 844)).toBe(true);
    viewer.dispose();

    // Disposing flushes that texture back to the source through the shell's frame renderer (frame.ts), as before P13-2.
    expect(presentRgbaSnapshot).toHaveBeenCalledTimes(1);
    const [target, pixels, width, height, flipY] = presentRgbaSnapshot.mock.calls[0]!;
    expect(target).toBe(source);
    expect([width, height, flipY]).toEqual([390, 844, true]);
    expect(pixels).toBeInstanceOf(Uint8Array);
    expect(pixels.length).toBe(390 * 844 * 4);
  });
});
