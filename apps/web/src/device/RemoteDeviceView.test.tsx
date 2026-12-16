// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MachineRef } from "@goat2/contracts-rs";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mockClient = vi.hoisted(() => ({ current: null as unknown }));

vi.mock("../host/HostProvider", () => ({
  useOptionalHostClient: () => mockClient.current,
}));
vi.mock("../host/hostCapabilityHook", () => ({
  useHostCapability: () => true,
}));

const { RemoteDeviceView } = await import("./RemoteDeviceView.tsx");

const studio: MachineRef = { nodeId: "mac-studio", name: "Mac Studio" };

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  mockClient.current = null;
});

async function flushMicrotasks() {
  for (let i = 0; i < 6; i++) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

describe("RemoteDeviceView live phone relay", () => {
  it("streams phoneFrame and relays tap, button, and key inputs over Pen 2", async () => {
    const command = vi.fn(async (body: { type: string; request: { kind: string }; machine: MachineRef }) => {
      if (body.request.kind === "state") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              hostStatus: "ready",
              devices: [
                { id: "sim-1", hostId: "local", name: "GOAT Dev iPhone", platform: "ios", physical: false, booted: true, version: "27.3" },
              ],
              sessions: [{ threadId: "thr_1", hostId: "local", deviceId: "sim-1", platform: "ios" }],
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
              frame: { mimeType: "image/jpeg", width: 390, height: 844, dataBase64: "/9j/4AAQ" },
            },
          },
        };
      }
      if (body.request.kind === "phoneInput") {
        return { ok: true, value: { deviceSettings: { accepted: true } } };
      }
      return { ok: false, error: { message: "unexpected" } };
    });
    mockClient.current = { command };

    act(() => {
      root.render(createElement(RemoteDeviceView, { machine: studio, threadId: "thr_1", visible: true }));
    });
    await flushMicrotasks();

    // Thread session matched on raw threadId and rendered live screen.
    expect(container.querySelector("[data-remote-device-session]")).not.toBeNull();
    const img = container.querySelector("[data-remote-device-screen] img") as HTMLImageElement | null;
    expect(img?.getAttribute("src")).toBe("data:image/jpeg;base64,/9j/4AAQ");

    // Tap on the remote screen dispatches phoneInput tap.
    const screen = container.querySelector("[data-remote-device-screen]") as HTMLDivElement;
    vi.spyOn(screen, "getBoundingClientRect").mockReturnValue({
      left: 0, top: 0, width: 200, height: 400, right: 200, bottom: 400, x: 0, y: 0, toJSON: () => ({}),
    });
    act(() => {
      screen.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, clientX: 100, clientY: 200 }));
      screen.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, clientX: 100, clientY: 200 }));
    });
    await flushMicrotasks();
    expect(command).toHaveBeenCalledWith(expect.objectContaining({
      type: "device_settings",
      machine: studio,
      request: { kind: "phoneInput", hostId: "local", deviceId: "sim-1", input: { type: "tap", x: 5000, y: 5000 } },
    }));

    // Home hardware button dispatches phoneInput button.
    const homeBtn = container.querySelector('button[aria-label="Home"]') as HTMLButtonElement;
    act(() => {
      homeBtn.click();
    });
    await flushMicrotasks();
    expect(command).toHaveBeenCalledWith(expect.objectContaining({
      type: "device_settings",
      machine: studio,
      request: { kind: "phoneInput", hostId: "local", deviceId: "sim-1", input: { type: "button", name: "home" } },
    }));
  });

  it("shows a secure frame and relays owner taps, keyboard and toolbar input", async () => {
    let hasFrame = true;
    const command = vi.fn(async (body: { request: { kind: string } }) => {
      if (body.request.kind === "state") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              hostStatus: "ready",
              devices: [{ id: "ios-1", hostId: "local", name: "iPhone", platform: "ios", physical: true, booted: true, version: "27.3" }],
              sessions: [{ threadId: "thr_2", hostId: "local", deviceId: "ios-1", platform: "ios" }],
            },
          },
        };
      }
      if (body.request.kind === "phoneInput") {
        return { ok: true, value: { deviceSettings: { accepted: true } } };
      }
      const frame = { mimeType: "image/jpeg", width: 390, height: 844, dataBase64: "/9j/4AAQ" };
      return {
        ok: true,
        value: { deviceSettings: hasFrame
          ? { secureScreen: true, reason: "device_locked", frame }
          : { secureScreen: true, reason: "secure_state_unknown" } },
      };
    });
    mockClient.current = { command };

    act(() => {
      root.render(createElement(RemoteDeviceView, { machine: studio, threadId: "thr_2", visible: true }));
    });
    await flushMicrotasks();

    expect(container.querySelector("[data-remote-device-secure]")?.textContent).toContain("Protected screen");
    const screen = container.querySelector<HTMLDivElement>("[data-remote-device-screen]");
    expect(screen?.querySelector("img")?.getAttribute("src")).toBe("data:image/jpeg;base64,/9j/4AAQ");
    if (!screen) throw new Error("Missing interactive screen");
    vi.spyOn(screen, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 200, 400));
    act(() => {
      for (const type of ["pointerdown", "pointerup"]) {
        screen.dispatchEvent(new PointerEvent(type, { bubbles: true, button: 0, clientX: 50, clientY: 200 }));
      }
      screen.dispatchEvent(new KeyboardEvent("keydown", { key: "5", bubbles: true }));
      container.querySelector<HTMLButtonElement>('button[aria-label="Home"]')?.click();
    });
    await flushMicrotasks();
    for (const input of [{ type: "tap", x: 2500, y: 5000 }, { type: "pressKey", key: "5" }, { type: "button", name: "home" }]) {
      expect(command).toHaveBeenCalledWith(expect.objectContaining({
        machine: studio, request: { kind: "phoneInput", hostId: "local", deviceId: "ios-1", input },
      }));
    }

    // A previous host or the device may return only status. Drop stale pixels, say so plainly and
    // keep the hardware buttons usable so the person can still press Home or unlock.
    hasFrame = false;
    act(() => container.querySelector<HTMLButtonElement>('button[aria-label="Home"]')?.click());
    await flushMicrotasks();
    expect(container.querySelector("[data-remote-device-screen] img")).toBeNull();
    expect(container.querySelector("[data-remote-device-secure]")).toBeNull();
    expect(container.querySelector("[data-remote-device-no-picture]")?.textContent).toContain("Mac Studio");
    expect(container.textContent).not.toContain("Reading devices on Mac Studio");
    expect(container.querySelector<HTMLButtonElement>('button[aria-label="Home"]')?.disabled).toBe(false);
  });

  it("clears stale pixels fail-closed and shows frameError when a subsequent phoneFrame fails", async () => {
    let failFrames = false;
    const command = vi.fn(async (body: { request: { kind: string } }) => {
      if (body.request.kind === "state") {
        return {
          ok: true,
          value: {
            deviceSettings: {
              hostStatus: "ready",
              devices: [{ id: "sim-1", hostId: "local", name: "iPhone 18", platform: "ios", physical: false, booted: true, version: "27.3" }],
              sessions: [{ threadId: "thr_3", hostId: "local", deviceId: "sim-1", platform: "ios" }],
            },
          },
        };
      }
      if (body.request.kind === "phoneInput") {
        failFrames = true;
        return { ok: true, value: { deviceSettings: { ok: true } } };
      }
      if (failFrames) {
        return { ok: false, error: { code: "forbidden", message: "Remote Live Access turned off" } };
      }
      return {
        ok: true,
        value: {
          deviceSettings: {
            secureScreen: false,
            frame: { mimeType: "image/jpeg", dataBase64: "/9j/4AAQSkZJRg==", width: 390, height: 844 },
          },
        },
      };
    });
    mockClient.current = { command };

    act(() => {
      root.render(createElement(RemoteDeviceView, { machine: studio, threadId: "thr_3", visible: true }));
    });
    await flushMicrotasks();
    expect(container.querySelector("[data-remote-device-screen] img")).not.toBeNull();

    // Trigger post-input frame refresh which now fails with Remote Live Access off
    const homeBtn = container.querySelector('button[aria-label="Home"]') as HTMLButtonElement;
    act(() => {
      homeBtn.click();
    });
    await flushMicrotasks();

    expect(container.querySelector("[data-remote-device-screen] img")).toBeNull();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain("Remote Live Access turned off");
  });
});
