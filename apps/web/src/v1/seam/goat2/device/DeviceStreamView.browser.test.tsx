import { EnvironmentId } from "@goat/contracts";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DeviceFrameSink } from "@goat/client-runtime/device/frame";
import type {
  DeviceScreenSize,
  DeviceStreamClient,
  DeviceStreamEvents,
} from "@goat/client-runtime/device/stream";

const harness = vi.hoisted(() => ({
  sink: null as DeviceFrameSink | null,
  events: null as DeviceStreamEvents | null,
  mjpegImages: [] as Array<HTMLImageElement | null>,
  access: {
    httpBase: "http://127.0.0.1:49201/api/device-hub",
    wsBase: "ws://127.0.0.1:49201/api/device-hub",
    query: { hostId: "local" },
    credentials: false,
  },
}));

vi.mock("@goat/client-runtime/device/stream", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@goat/client-runtime/device/stream")>();
  return {
    ...actual,
    createDeviceStreamClient: (
      _target: unknown,
      output: HTMLCanvasElement | DeviceFrameSink,
      events: DeviceStreamEvents,
    ): DeviceStreamClient => {
      harness.sink = "present" in output ? output : null;
      harness.events = events;
      return {
        start: () => {
          events.onStatus("connecting");
        },
        stop: () => {},
        setMjpegImage: (img) => {
          harness.mjpegImages.push(img);
        },
        sendTouch: () => {},
        sendKey: () => {},
        sendText: () => {},
        pressButton: () => {},
        rotate: () => {},
        setOrientation: () => {},
        controlDuo: () => {},
        setDuoPanels: () => {},
        sendRawTouch: () => {},
      };
    },
  };
});

vi.mock("~/state/device", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../state/device")>();
  return {
    ...actual,
    useDeviceHubAccess: () => harness.access,
  };
});

import { AppAtomRegistryProvider } from "../../../rpc/atomRegistry";
import { DeviceStreamView, type DeviceViewControls } from "../../../components/device/DeviceStreamView";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanups.splice(0)) fn();
  harness.sink = null;
  harness.events = null;
  harness.mjpegImages.length = 0;
});

function makeColoredFrame(width: number, height: number, fill: string): HTMLCanvasElement {
  const c = document.createElement("canvas");
  c.width = width;
  c.height = height;
  const ctx = c.getContext("2d")!;
  ctx.fillStyle = fill;
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(Math.round(width * 0.15), Math.round(height * 0.15), Math.round(width * 0.7), Math.round(height * 0.7));
  return c;
}

function sampleBorderRgb(canvas: HTMLCanvasElement): [number, number, number] {
  if (canvas.width === 0 || canvas.height === 0) return [0, 0, 0];
  const probe = document.createElement("canvas");
  probe.width = 16;
  probe.height = 16;
  const ctx = probe.getContext("2d");
  if (!ctx) return [0, 0, 0];
  ctx.drawImage(canvas, 0, 0, 16, 16);
  const data = ctx.getImageData(1, 1, 1, 1).data;
  return [data[0] ?? 0, data[1] ?? 0, data[2] ?? 0];
}

function hasNonBlackPixels(canvas: HTMLCanvasElement): boolean {
  if (canvas.width === 0 || canvas.height === 0) return false;
  const probe = document.createElement("canvas");
  probe.width = 16;
  probe.height = 16;
  const ctx = probe.getContext("2d");
  if (!ctx) return false;
  ctx.drawImage(canvas, 0, 0, 16, 16);
  const data = ctx.getImageData(0, 0, 16, 16).data;
  for (let i = 0; i < data.length; i += 4) {
    if ((data[i] ?? 0) > 16 || (data[i + 1] ?? 0) > 16 || (data[i + 2] ?? 0) > 16) {
      return true;
    }
  }
  return false;
}

describe("DeviceStreamView real Chromium sidebar render & orientation handoff", () => {
  it("keeps 3D available, avoids canvas DOM thrash across re-renders, flushes direct GPU frames on 3D -> Flat handoff, and renders portrait & landscape", async () => {
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:820px;position:relative";
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });

    let latestControls: DeviceViewControls | null = null;
    const render = (visible = true, deviceId = "7F48C86F-2ED9-4006-9172-0D77F2046F44") =>
      root.render(
        <AppAtomRegistryProvider>
          <DeviceStreamView
            environmentId={EnvironmentId.make("goat2-local")}
            platform="ios"
            deviceId={deviceId}
            deviceName="iPhone 17e"
            hostId="local"
            visible={visible}
            allowPhoneView
            renderControls={(view) => {
              latestControls = view;
              return null;
            }}
          />
        </AppAtomRegistryProvider>,
      );

    render(true);

    await vi.waitFor(() => {
      expect(harness.sink).not.toBeNull();
      expect(harness.events).not.toBeNull();
    });

    // Deliver initial portrait frame (1170x2532) and transition to streaming.
    const portraitFrame = makeColoredFrame(390, 844, "#2563eb");
    const portraitScreen: DeviceScreenSize = { width: 1170, height: 2532, orientation: "portrait" };
    harness.events!.onScreen(portraitScreen);
    expect(harness.sink!.present(portraitFrame, 390, 844)).toBe(true);
    harness.events!.onStatus("streaming");

    // Wait for 3D viewer to mount and finish initializing its WebGLRenderer (canvas resized > 0).
    let threeCanvas: HTMLCanvasElement | null = null;
    await vi.waitFor(
      () => {
        expect(latestControls?.streaming).toBe(true);
        expect(latestControls?.phone).toBe(true);
        expect(latestControls?.phoneUnavailableReason).toBeNull();
        threeCanvas = host.querySelector<HTMLCanvasElement>('canvas[aria-label*="Interactive 3D"]');
        expect(threeCanvas).not.toBeNull();
        expect(threeCanvas!.width).not.toBe(300);
        expect(threeCanvas!.height).not.toBe(150);
      },
      { timeout: 15_000 },
    );

    const screenDiv = host.querySelector<HTMLElement>("[data-device-screen]")!;
    const sourceCanvas = screenDiv.querySelector("canvas")!;
    expect(sourceCanvas).not.toBeNull();

    // Watch for spurious canvas remove/append thrash across re-renders.
    let canvasMutations = 0;
    const observer = new MutationObserver((records) => {
      for (const rec of records) {
        if (rec.type === "childList" && (rec.addedNodes.length > 0 || rec.removedNodes.length > 0)) {
          canvasMutations++;
        }
      }
    });
    observer.observe(screenDiv, { childList: true, subtree: true });
    cleanups.push(() => observer.disconnect());

    // Trigger several realistic state updates (input connect, repeated screen config, parent re-render).
    harness.events!.onInputConnected(true);
    harness.events!.onScreen({ width: 1170, height: 2532, orientation: "portrait" });
    render(true);

    // Wait for React commits + WebGL frame ticks.
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(r))));

    // Regression assertions: 3D MUST stay healthy (never bricked by WEBGL_lose_context on re-render)
    // and the source canvas MUST NOT be detached/re-appended across re-renders.
    expect(latestControls?.phoneUnavailableReason).toBeNull();
    expect(latestControls?.phone).toBe(true);
    expect(threeCanvas!.width).toBeGreaterThan(0);
    expect(canvasMutations).toBe(0);

    // Deliver a NEW red frame of matching source size while 3D directFrameSink is active.
    const redPortraitFrame = makeColoredFrame(sourceCanvas.width, sourceCanvas.height, "#dc2626");
    expect(harness.sink!.present(redPortraitFrame, sourceCanvas.width, sourceCanvas.height)).toBe(true);

    // Switch to Flat view WITHOUT sending another frame: flushDirectTextureToCanvas must keep it
    // non-black and preserve the latest red frame with portrait bezel geometry.
    latestControls!.showFlat();
    await vi.waitFor(() => {
      expect(latestControls?.phone).toBe(false);
    });
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    const flatRect = screenDiv.getBoundingClientRect();
    expect(flatRect.width).toBeGreaterThan(100);
    expect(flatRect.height).toBeGreaterThan(flatRect.width);
    expect(hasNonBlackPixels(sourceCanvas)).toBe(true);
    const [r, g, b] = sampleBorderRgb(sourceCanvas);
    expect(r).toBeGreaterThan(150);
    expect(b).toBeLessThan(80);
    expect(g).toBeLessThan(80);

    // Rotate to landscape (2532x1170): flat bezel must become horizontal (width > height) and stay non-black.
    const landscapeFrame = makeColoredFrame(844, 390, "#10b981");
    harness.events!.onScreen({ width: 2532, height: 1170, orientation: "landscape_left" });
    expect(harness.sink!.present(landscapeFrame, 844, 390)).toBe(true);
    await vi.waitFor(() => {
      const rect = screenDiv.getBoundingClientRect();
      expect(rect.width).toBeGreaterThan(rect.height);
    });
    expect(hasNonBlackPixels(sourceCanvas)).toBe(true);

    // Switch back to 3D and ensure 3D stays available in landscape.
    latestControls!.showPhone();
    await vi.waitFor(() => {
      expect(latestControls?.phone).toBe(true);
      expect(latestControls?.phoneUnavailableReason).toBeNull();
    });
  }, 30_000);

  it("recovers cleanly across hide/re-open (visible false -> true) and device tab switches", async () => {
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:820px;position:relative";
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });

    let latestControls: DeviceViewControls | null = null;
    const render = (visible = true, deviceId = "7F48C86F-2ED9-4006-9172-0D77F2046F44") =>
      root.render(
        <AppAtomRegistryProvider>
          <DeviceStreamView
            environmentId={EnvironmentId.make("goat2-local")}
            platform="ios"
            deviceId={deviceId}
            deviceName="iPhone 17e"
            hostId="local"
            visible={visible}
            allowPhoneView
            renderControls={(view) => {
              latestControls = view;
              return null;
            }}
          />
        </AppAtomRegistryProvider>,
      );

    const portraitFrame = makeColoredFrame(390, 844, "#2563eb");
    render(true);
    await vi.waitFor(() => {
      expect(harness.sink).not.toBeNull();
      expect(harness.events).not.toBeNull();
    });
    harness.events!.onScreen({ width: 1170, height: 2532, orientation: "portrait" });
    expect(harness.sink!.present(portraitFrame, 390, 844)).toBe(true);
    harness.events!.onStatus("streaming");
    await vi.waitFor(() => {
      expect(latestControls?.streaming).toBe(true);
      expect(latestControls?.phone).toBe(true);
      expect(latestControls?.phoneUnavailableReason).toBeNull();
    });

    // Reverse handoff: hide (Sidebar -> PiP / closed) and re-open (visible: true -> false -> true).
    const sinkBeforeHide = harness.sink;
    render(false);
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    render(true);
    await vi.waitFor(() => {
      expect(harness.sink).not.toBeNull();
      expect(harness.sink).not.toBe(sinkBeforeHide);
    });
    harness.events!.onScreen({ width: 1170, height: 2532, orientation: "portrait" });
    expect(harness.sink!.present(portraitFrame, 390, 844)).toBe(true);
    harness.events!.onStatus("streaming");
    await vi.waitFor(() => {
      expect(latestControls?.streaming).toBe(true);
      expect(latestControls?.phone).toBe(true);
      expect(latestControls?.phoneUnavailableReason).toBeNull();
    });

    // Tab switch to another device: fresh 3D session mounts cleanly without bricking.
    const sinkBeforeSwitch = harness.sink;
    render(true, "DEVICE-B-2222");
    await vi.waitFor(() => {
      expect(harness.sink).not.toBeNull();
      expect(harness.sink).not.toBe(sinkBeforeSwitch);
    });
    harness.events!.onScreen({ width: 1170, height: 2532, orientation: "portrait" });
    expect(harness.sink!.present(portraitFrame, 390, 844)).toBe(true);
    harness.events!.onStatus("streaming");
    await vi.waitFor(() => {
      expect(latestControls?.streaming).toBe(true);
      expect(latestControls?.phone).toBe(true);
      expect(latestControls?.phoneUnavailableReason).toBeNull();
    });
  }, 30_000);

  it("keeps MJPEG image attachment stable across re-renders and falls back cleanly on webglcontextlost", async () => {
    const host = document.createElement("div");
    host.style.cssText = "width:640px;height:820px;position:relative";
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      root.unmount();
      host.remove();
    });

    let latestControls: DeviceViewControls | null = null;
    const render = () =>
      root.render(
        <AppAtomRegistryProvider>
          <DeviceStreamView
            environmentId={EnvironmentId.make("goat2-local")}
            platform="ios"
            deviceId="7F48C86F-2ED9-4006-9172-0D77F2046F44"
            deviceName="iPhone 17e"
            hostId="local"
            visible
            allowPhoneView
            renderControls={(view) => {
              latestControls = view;
              return null;
            }}
          />
        </AppAtomRegistryProvider>,
      );

    render();
    await vi.waitFor(() => {
      expect(harness.sink).not.toBeNull();
      expect(harness.events).not.toBeNull();
    });

    const portraitFrame = makeColoredFrame(390, 844, "#2563eb");
    harness.events!.onScreen({ width: 1170, height: 2532, orientation: "portrait" });
    expect(harness.sink!.present(portraitFrame, 390, 844)).toBe(true);
    harness.events!.onStatus("streaming");

    let threeCanvas: HTMLCanvasElement | null = null;
    await vi.waitFor(
      () => {
        threeCanvas = host.querySelector<HTMLCanvasElement>('canvas[aria-label*="Interactive 3D"]');
        expect(threeCanvas).not.toBeNull();
        expect(threeCanvas!.width).not.toBe(300);
        expect(threeCanvas!.height).not.toBe(150);
      },
      { timeout: 15_000 },
    );

    // Simulate WebGL context loss on the 3D canvas: must fall back to Flat with non-black canvas pixels.
    threeCanvas!.dispatchEvent(new Event("webglcontextlost", { cancelable: true }));
    await vi.waitFor(() => {
      expect(latestControls?.phone).toBe(false);
      expect(latestControls?.phoneUnavailableReason).toBe("3D is unavailable on this browser");
    });
    const sourceCanvas = host.querySelector<HTMLCanvasElement>("[data-device-screen] canvas")!;
    expect(hasNonBlackPixels(sourceCanvas)).toBe(true);

    // Switch to MJPEG fallback and re-render multiple times: setMjpegImage must not detach/re-attach.
    harness.events!.onMjpegFallback("http://127.0.0.1:49201/api/device-hub/helper/test/stream.mjpeg");
    await vi.waitFor(() => {
      expect(harness.mjpegImages.filter((img) => img !== null)).toHaveLength(1);
    });
    harness.events!.onInputConnected(true);
    render();
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    expect(harness.mjpegImages).toHaveLength(1);
    expect(harness.mjpegImages[0]).toBeInstanceOf(HTMLImageElement);
  }, 30_000);
});
