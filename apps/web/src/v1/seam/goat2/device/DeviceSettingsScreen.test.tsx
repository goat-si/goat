// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceServiceState } from "@goat/contracts";
import { DeviceSettingsScreen } from "./DeviceSettingsScreen.tsx";
import { V1Boundary } from "../surfaces.ts";
import { resetDeviceStateStoreForTests } from "../../state/device.ts";

let grantSettings = true;
vi.mock("../../state/session.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../state/session.ts")>();
  return {
    ...actual,
    useEnvironmentScope: (...args: Parameters<typeof actual.useEnvironmentScope>) =>
      grantSettings && actual.useEnvironmentScope(...args),
    readEnvironmentScope: (...args: Parameters<typeof actual.readEnvironmentScope>) =>
      grantSettings && actual.readEnvironmentScope(...args),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class FakeEventSource {
  onerror: ((event: Event) => void) | null = null;
  constructor(_url: string) {}
  addEventListener() {}
  close() {}
}

function makeState(
  overrides: Partial<DeviceServiceState> & { readonly projectAgentAccess?: Record<string, boolean> } = {},
): DeviceServiceState {
  return {
    hosts: [
      {
        id: "local",
        kind: "local",
        label: "This machine",
        platforms: [
          { platform: "ios", available: true },
          { platform: "android", available: true },
        ],
        tools: {
          hub: { requiredVersion: "0.19.1", installedVersions: ["0.19.1"], runningVersion: "0.19.1" },
          agent: { requiredVersion: "0.21.36", installedVersions: ["0.21.36"], runningVersion: "0.21.36" },
        },
        hubInstalled: true,
        agentDeviceInstalled: true,
      },
    ],
    hostStatus: "ready",
    hostStatuses: { local: { status: "ready", detail: "usbmuxd RSD DDI Device Hub ok" } },
    devices: [
      { hostId: "local", id: "SIM-1", platform: "ios", name: "iPhone 18 Pro", version: "iOS 26.0", booted: true, physical: false },
      { hostId: "local", id: "emulator-5554", platform: "android", name: "Pixel 9", version: "Android 15", booted: true, physical: false },
      { hostId: "local", id: "00008130-IOS", platform: "ios", name: "Jun iPhone", version: "iOS 27.0", booted: true, physical: true },
    ],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
    ...overrides,
  } as DeviceServiceState;
}

const originalFetch = globalThis.fetch;
const originalEventSource = globalThis.EventSource;
let cleanup: (() => void) | null = null;

beforeEach(() => {
  grantSettings = true;
  resetDeviceStateStoreForTests();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "bearer" };
  globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      configurable: true,
      writable: true,
      value: () => ({
        matches: false,
        addEventListener() {},
        removeEventListener() {},
        addListener() {},
        removeListener() {},
      }),
    });
  }
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  resetDeviceStateStoreForTests();
  delete window.goat2Host;
  globalThis.fetch = originalFetch;
  globalThis.EventSource = originalEventSource;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

function mountScreen(projectTitles: Readonly<Record<string, string>> = {}) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() => {
    root.render(
      <V1Boundary>
        <DeviceSettingsScreen target={{ kind: "local" }} projectTitles={projectTitles} />
      </V1Boundary>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return container;
}

describe("DeviceSettingsScreen ($dev-design 3-card layout)", () => {
  it("renders 3 clean cards, hides internal jargon until diagnostics expand, and keeps all 5 search anchors", async () => {
    const served = makeState();
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json({ devices: [] });
      }
      return Response.json(served);
    }) as typeof fetch;

    const container = mountScreen();
    await vi.waitFor(() => {
      expect(container.textContent).toContain("iOS & iPadOS Simulators");
    });

    // All 3 platform rows rendered with glyph + text labels.
    expect(container.textContent).toContain("Android Emulators & Physical");
    expect(container.textContent).toContain("Physical iPhone & iPad");
    expect(container.textContent).toContain("Allow agents to control devices");
    expect(container.textContent).toContain("Auto-reclaim");
    expect(container.textContent).toContain("Connect physical device");

    // All 5 Settings search anchor IDs exist even with 0 project overrides.
    for (const anchorId of [
      "devices",
      "device-support",
      "device-platform-support",
      "agent-device-access",
      "device-project-overrides",
    ]) {
      expect(container.querySelector(`#${anchorId}`)).not.toBeNull();
    }

    // Zero internal jargon visible while Advanced diagnostics is collapsed (panel unmounted or hidden).
    const collapsedPanel = container.querySelector('[data-slot="collapsible-panel"]');
    expect(collapsedPanel === null || collapsedPanel.hasAttribute("hidden")).toBe(true);
    const visibleText = container.textContent ?? "";
    expect(visibleText).not.toContain("Device Hub");
    expect(visibleText).not.toContain("usbmuxd");
    expect(visibleText).not.toContain("RSD");
    expect(visibleText).not.toContain("DDI");

    // Expanding Advanced diagnostics reveals tool versions & host diagnostics.
    const trigger = container.querySelector<HTMLButtonElement>('[data-slot="collapsible-trigger"]');
    expect(trigger).not.toBeNull();
    await act(async () => {
      trigger?.click();
    });
    await vi.waitFor(() => {
      expect(container.textContent).toContain("usbmuxd RSD DDI Device Hub ok");
      expect(container.textContent).toContain("0.19.1");
    });
  });

  it("opens DeviceAuthModal from Connect physical device button and disables it when read-only", async () => {
    const served = makeState();
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json({ devices: [] });
      }
      return Response.json(served);
    }) as typeof fetch;

    const container = mountScreen();
    const connectButton = await vi.waitFor(() => {
      const found = [...container.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
        btn.textContent?.includes("Connect physical device"),
      );
      expect(found).toBeDefined();
      return found!;
    });
    expect(connectButton.disabled).toBe(false);

    await act(async () => {
      connectButton.click();
    });
    await vi.waitFor(() => {
      expect(document.body.querySelector('[role="dialog"]')).not.toBeNull();
      expect(document.body.textContent).toContain("iPhone · iPad");
    });

    // Unmount and verify read-only connection disables the connect button.
    cleanup?.();
    cleanup = null;
    grantSettings = false;
    const readOnlyContainer = mountScreen();
    const disabledButton = await vi.waitFor(() => {
      const found = [...readOnlyContainer.querySelectorAll<HTMLButtonElement>("button")].find((btn) =>
        btn.textContent?.includes("Connect physical device"),
      );
      expect(found).toBeDefined();
      return found!;
    });
    expect(disabledButton.disabled).toBe(true);
  });

  it("shows Needs attention and an alert when initial load fails instead of Checking", async () => {
    globalThis.fetch = vi.fn(async () => new Response("host unavailable", { status: 503 })) as typeof fetch;
    const container = mountScreen();
    await vi.waitFor(() => {
      expect(container.querySelector('[role="alert"]')?.textContent).toContain("host unavailable");
    });
    expect(container.textContent).toContain("Needs attention");
    expect(container.textContent).not.toContain("Checking…");
  });
});
