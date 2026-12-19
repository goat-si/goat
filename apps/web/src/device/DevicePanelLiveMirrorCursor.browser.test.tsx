import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { EnvironmentId } from "@goat2/contracts";
import type { AgentCursorSnapshot, MachineRef } from "@goat2/contracts-rs";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import type { DeviceFrameSink } from "~/device/frame.ts";
import type { DeviceScreenSize, DeviceStreamClient, DeviceStreamEvents } from "~/device/stream.ts";
import {
  resetAgentCursorSettingsForTests,
  updateAgentCursorSettings,
} from "../browser/agentCursorSettings.ts";
import {
  applyAgentCursorFrame,
  resetAgentCursorStoreForTests,
} from "../browser/agentCursorStore.ts";
import { threadKey } from "../host/threadIdentity.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const harness = vi.hoisted(() => ({
  sink: null as DeviceFrameSink | null,
  events: null as DeviceStreamEvents | null,
  sendTouch: vi.fn(),
  hostClient: null as unknown,
  access: {
    httpBase: "http://127.0.0.1:49201/api/device-hub",
    wsBase: "ws://127.0.0.1:49201/api/device-hub",
    query: { hostId: "local" },
    credentials: false,
  },
}));

vi.mock("~/device/stream.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("~/device/stream.ts")>();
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
        start: () => events.onStatus("connecting"),
        stop: () => {},
        setMjpegImage: () => {},
        sendTouch: harness.sendTouch,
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
  const actual = await importOriginal<typeof import("../state/device")>();
  return { ...actual, useDeviceHubAccess: () => harness.access };
});
vi.mock("../host/HostProvider", () => ({
  useOptionalHostClient: () => harness.hostClient,
}));
vi.mock("../host/hostCapabilityHook", () => ({
  useHostCapability: () => true,
}));

const { AppAtomRegistryProvider } = await import("../rpc/atomRegistry");
const { DeviceStreamView } = await import("../components/device/DeviceStreamView.tsx");
const { RemoteDeviceView } = await import("./RemoteDeviceView.tsx");
const { V1Boundary } = await import("../V1Boundary");
import type { DeviceViewControls } from "../components/device/DeviceStreamView";

async function renderScreen(element: ReactNode, cssText = "width:520px;height:780px;position:relative") {
  const host = document.createElement("div");
  host.style.cssText = cssText;
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(
      <V1Boundary style={{ width: "100%", height: "100%", display: "flex", flexDirection: "column" }}>
        {element}
      </V1Boundary>,
    );
  });
  return {
    host,
    rerender: async (next: ReactNode) => {
      await act(async () => {
        root.render(
          <V1Boundary style={{ width: "100%", height: "100%", display: "flex", flexDirection: "column" }}>
            {next}
          </V1Boundary>,
        );
      });
    },
    async [Symbol.asyncDispose]() {
      await act(async () => {
        root.unmount();
      });
      host.remove();
    },
  };
}

function makeSolidFrame(width: number, height: number, fill: string): HTMLCanvasElement {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = fill;
  ctx.fillRect(0, 0, width, height);
  return canvas;
}

function makeJpegBase64(width: number, height: number, fill: string): string {
  return makeSolidFrame(width, height, fill).toDataURL("image/jpeg", 0.85).split(",")[1] ?? "";
}

function phoneCursorSnap(
  deviceId: string,
  seq: number,
  point: { fx: number; fy: number },
  extra: Partial<AgentCursorSnapshot> = {},
): AgentCursorSnapshot {
  return {
    identity: {
      environmentId: "goat2-local",
      runId: "run-browser-1",
      turnId: "turn-1",
      targetId: `phone:${deviceId}`,
      generation: 1,
      sequence: seq,
    },
    phase: "acting",
    point,
    action: "clicking",
    ...extra,
  };
}

beforeEach(() => {
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
  harness.sink = null;
  harness.events = null;
  harness.sendTouch.mockReset();
  harness.hostClient = null;
});

afterEach(() => {
  resetAgentCursorStoreForTests();
  resetAgentCursorSettingsForTests();
});

describe("Device panel PhoneLiveMirrorCursor in real Chromium", () => {
  it("aligns cursor accurately across 3D phone, framed flat portrait & landscape views, respects pointer-events-none and showAgentCursor: false", async () => {
    await page.viewport(640, 860);
    let latestControls: DeviceViewControls | null = null;
    const deviceId = "7F48C86F-2ED9-4006-9172-0D77F2046F44";
    const threadId = "thr-chromium-device";

    await using screen = await renderScreen(
      <AppAtomRegistryProvider>
        <DeviceStreamView
          environmentId={EnvironmentId.make("goat2-local")}
          platform="ios"
          deviceId={deviceId}
          deviceName="iPhone 17e"
          hostId="local"
          threadId={threadId}
          visible
          allowPhoneView
          renderControls={(view) => {
            latestControls = view;
            return null;
          }}
        />
      </AppAtomRegistryProvider>,
    );

    await vi.waitFor(() => {
      expect(harness.sink).not.toBeNull();
      expect(harness.events).not.toBeNull();
    });

    const portraitScreen: DeviceScreenSize = { width: 1170, height: 2532, orientation: "portrait" };
    harness.events!.onScreen(portraitScreen);
    expect(harness.sink!.present(makeSolidFrame(390, 844, "#1e3a8a"), 390, 844)).toBe(true);
    harness.events!.onStatus("streaming");
    harness.events!.onInputConnected(true);

    // Emit swipe cursor frame for this thread & device.
    act(() => {
      applyAgentCursorFrame(
        threadId,
        phoneCursorSnap(deviceId, 1, { fx: 0.5, fy: 0.25 }, {
          action: "swiping",
          swipeTrail: { from: { fx: 0.5, fy: 0.75 }, to: { fx: 0.5, fy: 0.25 } },
        }),
      );
    });

    // 1. Default 3D Phone mode: projected screen overlay renders cursor & swipe trail above WebGL canvas.
    await vi.waitFor(
      () => {
        expect(latestControls?.phone).toBe(true);
        expect(screen.host.querySelector("[data-phone-live-mirror-cursor]")).not.toBeNull();
        expect(screen.host.querySelector("[data-agent-cursor]")).not.toBeNull();
        expect(screen.host.querySelector("[data-agent-cursor-swipe-trail]")).not.toBeNull();
      },
      { timeout: 15_000 },
    );

    const phoneViewport3d = screen.host.querySelector<HTMLElement>("[data-phone-live-mirror-viewport]")!;
    const rect3d = phoneViewport3d.getBoundingClientRect();
    expect(rect3d.width).toBeGreaterThan(80);
    expect(rect3d.height).toBeGreaterThan(rect3d.width);
    expect(getComputedStyle(screen.host.querySelector("[data-phone-live-mirror-cursor]")!).pointerEvents).toBe("none");

    // Hit-test directly over the cursor point in 3D mode: must hit the underlying 3D canvas, never the cursor overlay.
    const cursorEl3d = screen.host.querySelector<HTMLElement>("[data-agent-cursor]")!;
    const hitPoint3d = cursorEl3d.getBoundingClientRect();
    const topEl3d = document.elementFromPoint(hitPoint3d.left + 2, hitPoint3d.top + 2);
    expect(topEl3d?.closest("[data-phone-live-mirror-cursor]")).toBeNull();

    // 2. Switch to Framed Flat Portrait view: exact 1:1 alignment with [data-device-screen].
    act(() => {
      latestControls!.showFlat();
    });
    await vi.waitFor(() => {
      expect(latestControls?.phone).toBe(false);
      expect(screen.host.querySelector("[data-device-screen] [data-agent-cursor]")).not.toBeNull();
    });

    const screenDiv = screen.host.querySelector<HTMLElement>("[data-device-screen]")!;
    const flatViewport = screen.host.querySelector<HTMLElement>("[data-phone-live-mirror-viewport]")!;
    const screenRect = screenDiv.getBoundingClientRect();
    const viewportRect = flatViewport.getBoundingClientRect();
    expect(Math.abs(viewportRect.left - screenRect.left)).toBeLessThan(1.5);
    expect(Math.abs(viewportRect.top - screenRect.top)).toBeLessThan(1.5);
    expect(Math.abs(viewportRect.width - screenRect.width)).toBeLessThan(1.5);
    expect(Math.abs(viewportRect.height - screenRect.height)).toBeLessThan(1.5);

    // Cursor coordinate (fx=0.5, fy=0.25) aligns to screen center-X and quarter-Y.
    const flatCursor = screen.host.querySelector<HTMLElement>("[data-agent-cursor]")!;
    const flatCursorRect = flatCursor.getBoundingClientRect();
    expect(Math.abs(flatCursorRect.left - (screenRect.left + screenRect.width * 0.5))).toBeLessThan(3);
    expect(Math.abs(flatCursorRect.top - (screenRect.top + screenRect.height * 0.25))).toBeLessThan(3);

    // Hit-test over cursor lands on underlying screen media, never cursor overlay.
    const topFlatEl = document.elementFromPoint(flatCursorRect.left + 2, flatCursorRect.top + 2);
    expect(topFlatEl?.closest("[data-phone-live-mirror-cursor]")).toBeNull();

    // 3. Rotate to Landscape (2532x1170): viewport becomes horizontal and cursor aligns to new dimensions.
    harness.events!.onScreen({ width: 2532, height: 1170, orientation: "landscape_left" });
    expect(harness.sink!.present(makeSolidFrame(844, 390, "#065f46"), 844, 390)).toBe(true);
    await vi.waitFor(() => {
      const r = screenDiv.getBoundingClientRect();
      expect(r.width).toBeGreaterThan(r.height);
      const vp = screen.host.querySelector<HTMLElement>("[data-phone-live-mirror-viewport]")!.getBoundingClientRect();
      expect(Math.abs(vp.width - r.width)).toBeLessThan(1.5);
      expect(Math.abs(vp.height - r.height)).toBeLessThan(1.5);
    });

    // 4. showAgentCursor: false hides overlay completely.
    act(() => {
      updateAgentCursorSettings({ showAgentCursor: false });
    });
    await vi.waitFor(() => {
      expect(screen.host.querySelector("[data-phone-live-mirror-cursor]")).toBeNull();
    });
  }, 30_000);

  it("renders aligned PhoneLiveMirrorCursor in RemoteDeviceView and preserves click passthrough", async () => {
    await page.viewport(520, 860);
    const studio: MachineRef = { nodeId: "mac-studio", name: "Mac Studio" };
    const dataBase64 = makeJpegBase64(390, 844, "#1e293b");
    const command = vi.fn(async (body: { request: { kind: string } }) => {
      if (body.request.kind === "state") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              hostStatus: "ready",
              devices: [
                { id: "ios-remote-1", hostId: "local", name: "Studio iPhone", platform: "ios", physical: true, booted: true, version: "18.4" },
              ],
              sessions: [{ threadId: "thr_r1", hostId: "local", deviceId: "ios-remote-1", platform: "ios" }],
            },
          },
        };
      }
      if (body.request.kind === "phoneFrame") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              secureScreen: false,
              frame: { mimeType: "image/jpeg", width: 390, height: 844, dataBase64 },
            },
          },
        };
      }
      return { ok: true, value: { deviceSettings: { accepted: true } } };
    });
    harness.hostClient = { command };

    act(() => {
      applyAgentCursorFrame(
        threadKey("thr_r1", studio),
        phoneCursorSnap("ios-remote-1", 1, { fx: 0.5, fy: 0.5 }),
      );
    });

    await using screen = await renderScreen(
      <RemoteDeviceView machine={studio} threadId="thr_r1" visible />,
      "width:480px;display:flex;flex-direction:column",
    );

    await vi.waitFor(() => {
      const img = screen.host.querySelector<HTMLImageElement>("[data-remote-device-screen] img");
      expect(img?.complete).toBe(true);
      expect(screen.host.querySelector("[data-remote-device-screen] [data-agent-cursor]")).not.toBeNull();
    });

    const imgRect = screen.host.querySelector<HTMLImageElement>("[data-remote-device-screen] img")!.getBoundingClientRect();
    const cursorEl = screen.host.querySelector<HTMLElement>("[data-agent-cursor]")!;
    const cursorRect = cursorEl.getBoundingClientRect();
    expect(Math.abs(cursorRect.left - (imgRect.left + imgRect.width * 0.5))).toBeLessThan(3);
    expect(Math.abs(cursorRect.top - (imgRect.top + imgRect.height * 0.5))).toBeLessThan(3);
    expect(getComputedStyle(screen.host.querySelector("[data-phone-live-mirror-cursor]")!).pointerEvents).toBe("none");

    // Element at cursor coordinates must be the underlying image, never the cursor overlay.
    const hit = document.elementFromPoint(cursorRect.left + 2, cursorRect.top + 2);
    expect(hit?.closest("[data-phone-live-mirror-cursor]")).toBeNull();
  }, 30_000);
});
