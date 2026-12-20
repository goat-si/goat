// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DeviceServiceState } from "@goat2/contracts";
import { DeviceSettingsScreen } from "./DeviceSettingsScreen.tsx";
import { V1Boundary } from "../surfaces.ts";
import { resetDeviceStateStoreForTests } from "../state/device.ts";

let grantSettings = true;
vi.mock("../state/session.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/session.ts")>();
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
          agent: { requiredVersion: "", installedVersions: [], runningVersion: null },
        },
        hubInstalled: true,
        agentDeviceInstalled: false,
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
    expect(container.textContent).not.toContain('"agent"');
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

  it("auto-discovers physical iOS & Android devices in Devices settings and opens DeviceAuthModal on the matching tab", async () => {
    let physicalCalls = 0;
    let iosControl = false;
    const controlRequests: boolean[] = [];
    const served = makeState({
      agentAccessEnabled: true,
      devices: [
        { hostId: "local", id: "SIM-1", platform: "ios", name: "iPhone 18 Pro", version: "iOS 26.0", booted: true, physical: false },
        { hostId: "local", id: "00008130-IOS", platform: "ios", name: "Jun iPhone", version: "iOS 27.3", booted: true, physical: true },
        { hostId: "local", id: "192.168.1.42:40123", platform: "android", name: "Pixel 9 Pro", version: "Android 15", booted: true, physical: true, allowControl: true } as DeviceServiceState["devices"][number],
      ],
    });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/physical-ios/00008130-IOS/control-mode")) {
        iosControl = (JSON.parse(String(init?.body)) as { allowControl: boolean }).allowControl;
        controlRequests.push(iosControl);
        return Response.json({});
      }
      if (url.endsWith("/api/device/physical-ios/devices")) {
        physicalCalls += 1;
        return Response.json({
          devices: [
            {
              udid: "00008130-IOS",
              name: "Jun iPhone",
              productType: "iPhone16,2",
              deviceClass: "iPhone",
              iosVersion: "27.3",
              transport: "usb",
              pairedWifi: false,
              locked: true,
              paused: false,
              allowControl: iosControl,
            },
            { udid: "OTHER", name: "Other iPhone", transport: "usb", pairedWifi: false, allowControl: false },
          ],
        });
      }
      return Response.json(served);
    }) as typeof fetch;

    const container = mountScreen();
    await vi.waitFor(() => {
      expect(container.querySelector('[data-physical-device="00008130-IOS"]')).not.toBeNull();
      expect(container.querySelector('[data-physical-device="192.168.1.42:40123"]')).not.toBeNull();
    });
    expect(physicalCalls).toBe(1);

    // Physical iOS row deduplicates with state.devices and displays live model, iOS version, USB badge, and Locked status.
    const iosRow = container.querySelector<HTMLElement>('[data-physical-device="00008130-IOS"]')!;
    expect(iosRow.textContent).toContain("Jun iPhone");
    expect(iosRow.textContent).toContain("iPhone16,2 · iOS 27.3");
    expect(iosRow.querySelector('[data-physical-device-transport="usb"]')?.textContent).toBe("USB");
    expect(iosRow.querySelector('[data-physical-device-status="locked"]')?.textContent).toContain("Locked");

    // Physical Android row displays Wi-Fi transport badge (wireless ADB), Android version, and Control allowed status.
    const androidRow = container.querySelector<HTMLElement>('[data-physical-device="192.168.1.42:40123"]')!;
    expect(androidRow.textContent).toContain("Pixel 9 Pro");
    expect(androidRow.textContent).toContain("Android 15");
    expect(androidRow.querySelector('[data-physical-device-transport="wifi"]')?.textContent).toBe("Wi-Fi");
    expect(androidRow.querySelector('[data-physical-device-status="control-allowed"]')?.textContent).toContain("Control allowed");

    // Control is independently toggleable on physical iOS rows.
    const control = [...iosRow.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Control: Off"));
    expect(control).toBeDefined();
    await act(async () => control!.click());
    await vi.waitFor(() => expect(controlRequests).toEqual([true]));
    await vi.waitFor(() => expect(iosRow.textContent).toContain("Control: On"));
    await act(async () => [...iosRow.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Control: On"))!.click());
    await vi.waitFor(() => expect(controlRequests).toEqual([true, false]));

    // Clicking the Android row button opens DeviceAuthModal focused on the Android tab.
    await act(async () => {
      androidRow.querySelector<HTMLButtonElement>("button")?.click();
    });
    await vi.waitFor(() => {
      const selectedTab = document.body.querySelector<HTMLButtonElement>('[role="tab"][aria-selected="true"]');
      expect(selectedTab?.textContent).toBe("Android");
    });

    // Close modal and click iOS row button -> opens DeviceAuthModal focused on Apple tab.
    const closeBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Close",
    );
    await act(async () => {
      closeBtn?.click();
    });
    await act(async () => {
      [...iosRow.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Manage"))?.click();
    });
    await vi.waitFor(() => {
      const selectedTab = document.body.querySelector<HTMLButtonElement>('[role="tab"][aria-selected="true"]');
      expect(selectedTab?.textContent).toBe("iPhone · iPad");
      expect(document.body.querySelector<HTMLSelectElement>("select")?.value).toBe("00008130-IOS");
    });
  });

  const physicalAndroidState = (allowControl: boolean | undefined) =>
    makeState({
      agentAccessEnabled: true,
      devices: [
        { hostId: "local", id: "R5CT1234", platform: "android", name: "Pixel 9", version: "Android 15", booted: true, physical: true, transport: "usb", ...(allowControl === undefined ? {} : { allowControl }) } as DeviceServiceState["devices"][number],
      ],
    });
  const rowButton = (row: HTMLElement, label: string) => [...row.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);

  it("shows physical Android control from the host, not Agent access, and grants and revokes it", async () => {
    let androidControl = false;
    const controlBodies: unknown[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json({ devices: [] });
      if (url.endsWith("/api/device/android/control-mode")) {
        const body = JSON.parse(String(init?.body)) as { serial: string; allowControl: boolean };
        controlBodies.push(body);
        androidControl = body.allowControl;
        return Response.json({ ok: true, serial: body.serial, allowControl: body.allowControl });
      }
      return Response.json(physicalAndroidState(androidControl));
    }) as typeof fetch;

    const container = mountScreen();
    const row = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>('[data-physical-device="R5CT1234"]');
      expect(found).not.toBeNull();
      return found!;
    });
    // Agent access is on, but the host has not granted control of this phone.
    expect(row.querySelector('[data-physical-device-status="read-only"]')?.textContent).toContain("Read-only");
    expect(row.querySelector('[data-physical-device-status="control-allowed"]')).toBeNull();

    await act(async () => rowButton(row, "Control: Off")!.click());
    await vi.waitFor(() => expect(controlBodies).toEqual([{ serial: "R5CT1234", allowControl: true }]));
    await vi.waitFor(() => expect(row.querySelector('[data-physical-device-status="control-allowed"]')).not.toBeNull());

    await act(async () => rowButton(row, "Control: On")!.click());
    await vi.waitFor(() => expect(controlBodies).toEqual([{ serial: "R5CT1234", allowControl: true }, { serial: "R5CT1234", allowControl: false }]));
    await vi.waitFor(() => expect(row.querySelector('[data-physical-device-status="read-only"]')).not.toBeNull());
    expect(container.querySelector('[role="alert"]')).toBeNull();
  });

  it("offers no physical Android control toggle when the host does not report control", async () => {
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json({ devices: [] });
      return Response.json(physicalAndroidState(undefined));
    }) as typeof fetch;
    const container = mountScreen();
    const row = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>('[data-physical-device="R5CT1234"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(row.querySelector('[data-physical-device-status="control-allowed"]')).toBeNull();
    expect(row.querySelector('[data-physical-device-status="read-only"]')).toBeNull();
    expect(rowButton(row, "Control: Off")).toBeUndefined();
    expect(rowButton(row, "Control: On")).toBeUndefined();
  });

  it("shows why changing physical Android control failed", async () => {
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json({ devices: [] });
      if (url.endsWith("/api/device/android/control-mode")) return Response.json({ ok: false, code: "invalid_input", message: "Not a physical Android phone" }, { status: 400 });
      return Response.json(physicalAndroidState(false));
    }) as typeof fetch;
    const container = mountScreen();
    const row = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>('[data-physical-device="R5CT1234"]');
      expect(found).not.toBeNull();
      return found!;
    });
    await act(async () => rowButton(row, "Control: Off")!.click());
    await vi.waitFor(() => expect(container.querySelector('[role="alert"]')?.textContent).toContain("Not a physical Android phone"));
    expect(rowButton(row, "Control: Off")?.disabled).toBe(false);
  });

  it("handles physical device discovery failure gracefully and never fetches physical devices on remote targets", async () => {
    const served = makeState({ devices: [] });
    let physicalFetches = 0;
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/physical-ios/devices")) {
        physicalFetches += 1;
        return new Response("sidecar busy", { status: 503 });
      }
      return Response.json(served);
    }) as typeof fetch;

    const container = mountScreen();
    await vi.waitFor(() => {
      expect(container.querySelector("[data-physical-devices-error]")).not.toBeNull();
    });
    expect(physicalFetches).toBe(1);
    expect(container.textContent).toContain("Couldn’t check physical iPhone & iPad devices right now.");

    // Remote target renders only the remote notice and never triggers physical device discovery.
    cleanup?.();
    cleanup = null;
    physicalFetches = 0;
    const remoteContainer = document.createElement("div");
    document.body.append(remoteContainer);
    const remoteRoot = createRoot(remoteContainer);
    act(() => {
      remoteRoot.render(
        <V1Boundary>
          <DeviceSettingsScreen target={{ kind: "remote", label: "mac-studio" }} projectTitles={{}} />
        </V1Boundary>,
      );
    });
    cleanup = () => {
      act(() => remoteRoot.unmount());
      remoteContainer.remove();
    };
    expect(remoteContainer.querySelector("[data-device-settings-remote]")?.textContent).toContain("mac-studio");
    expect(remoteContainer.querySelector("[data-physical-devices-list]")).toBeNull();
    expect(physicalFetches).toBe(0);
  });

  it("does not report physical Apple ready when discovery fails", async () => {
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      if (url.endsWith("/api/device/physical-ios/devices")) return new Response("unavailable", { status: 503 });
      return Response.json(makeState({ devices: [] }));
    }) as typeof fetch;
    const container = mountScreen();
    await vi.waitFor(() => expect(container.querySelector("[data-physical-devices-error]")).not.toBeNull());
    const row = [...container.querySelectorAll("#device-platform-support div")].find((el) => el.textContent?.startsWith("Physical iPhone & iPad"));
    expect(row?.textContent).not.toContain("USB / Wi-Fi ready");
    expect(row?.textContent).toContain("Not detected");
  });

  it("renders the opt-in secure Android screen curtain defaulting OFF and sends phoneSecureScreenCurtain", async () => {
    let phoneSecureScreenCurtain = false;
    const configureBodies: Array<Record<string, unknown>> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json({ devices: [] });
      }
      if (url.endsWith("/api/device/configure")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
        configureBodies.push(body);
        if (typeof body.phoneSecureScreenCurtain === "boolean") {
          phoneSecureScreenCurtain = body.phoneSecureScreenCurtain;
        }
      }
      return Response.json({ ...makeState({ agentAccessEnabled: true }), phoneSecureScreenCurtain });
    }) as typeof fetch;

    const container = mountScreen();
    const { row, toggle } = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>("#device-phone-secure-screen-curtain");
      expect(found).not.toBeNull();
      const sw = found!.querySelector<HTMLElement>('[role="switch"]');
      expect(sw).not.toBeNull();
      expect(sw!.hasAttribute("disabled") || sw!.hasAttribute("data-disabled")).toBe(false);
      return { row: found!, toggle: sw! };
    });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(row.textContent).toContain("Curtain secure Android screens");
    expect(row.textContent).toContain("Allowed by default");

    await act(async () => {
      toggle.click();
    });
    await vi.waitFor(() => {
      expect(configureBodies).toContainEqual({ phoneSecureScreenCurtain: true });
      expect(toggle.getAttribute("aria-checked")).toBe("true");
      expect(row.textContent).toContain("Curtain enabled");
    });
  });


  it("renders opt-in Block sensitive apps toggle defaulting OFF and sends blockSensitiveApps via /api/device/configure", async () => {
    let blockSensitiveApps = false;
    const configureBodies: Array<Record<string, unknown>> = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) {
        return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      }
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json({ devices: [] });
      }
      if (url.endsWith("/api/device/configure")) {
        const body = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
        configureBodies.push(body);
        if (typeof body.blockSensitiveApps === "boolean") {
          blockSensitiveApps = body.blockSensitiveApps;
        }
      }
      return Response.json({
        ...makeState({ agentAccessEnabled: true }),
        blockSensitiveApps,
      });
    }) as typeof fetch;

    const container = mountScreen();
    const isSwitchDisabled = (el: HTMLElement) =>
      el.hasAttribute("disabled") ||
      el.getAttribute("aria-disabled") === "true" ||
      el.hasAttribute("data-disabled");

    const { row, toggle } = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>("#device-block-sensitive-apps");
      expect(found).not.toBeNull();
      const sw = found!.querySelector<HTMLElement>('[role="switch"]');
      expect(sw).not.toBeNull();
      expect(isSwitchDisabled(sw!)).toBe(false);
      return { row: found!, toggle: sw! };
    });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(row.textContent).toContain("Allowed by default");
    expect(row.textContent).toContain("Apps are allowed by default");

    await act(async () => {
      toggle.click();
    });
    await vi.waitFor(() => {
      expect(configureBodies).toContainEqual({ blockSensitiveApps: true });
      expect(toggle.getAttribute("aria-checked")).toBe("true");
      expect(row.textContent).toContain("Blocking enabled");
    });

    // Read-only scope disables the opt-in switch even after state loads.
    cleanup?.();
    cleanup = null;
    grantSettings = false;
    const readOnlyContainer = mountScreen();
    const disabledSwitch = await vi.waitFor(() => {
      expect(readOnlyContainer.textContent).toContain("Blocking enabled");
      const found = readOnlyContainer.querySelector<HTMLElement>('#device-block-sensitive-apps [role="switch"]');
      expect(found).not.toBeNull();
      return found!;
    });
    expect(isSwitchDisabled(disabledSwitch)).toBe(true);
  });
});
describe("physical iPhone discovery recovery (issue 5564)", () => {
  const USBMUXD_STEP =
    "This machine can’t reach usbmuxd, the Linux service that finds iPhones and iPads connected by USB. Install usbmuxd, check that it’s running and that GOAT can use it, connect the iPhone or iPad by USB, then select Refresh.";
  const RETRY_STEP = "Select Refresh to try again. If it keeps failing, open Advanced diagnostics below for details.";
  const usbmuxd503 = () =>
    Response.json(
      { ok: false, code: "sidecar_unavailable", message: "Device service unavailable", recovery: "usbmuxd_unreachable", hint: "usbmuxd is not reachable on this Linux machine" },
      { status: 503 },
    );

  function serve(physical: () => Response | Promise<Response>) {
    const served = makeState({ devices: [] });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device-hub/ticket")) return Response.json({ ticket: "t", expiresAtMs: 0, expiresInSecs: 60 });
      if (url.endsWith("/api/device/physical-ios/devices")) return physical();
      return Response.json(served);
    }) as typeof fetch;
  }

  it("names the usbmuxd step beside Refresh, and clears it once Refresh reads the list", async () => {
    let answer: () => Response = usbmuxd503;
    serve(() => answer());
    const container = mountScreen();
    const block = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>("[data-physical-devices-error]");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(block.querySelector('[data-physical-recovery="usbmuxd_unreachable"]')?.textContent).toBe(USBMUXD_STEP);
    const refresh = [...block.querySelectorAll("button")].find((button) => button.textContent === "Refresh");
    expect(refresh).toBeDefined();
    answer = () => Response.json({ devices: [] });
    await act(async () => refresh!.click());
    await vi.waitFor(() => expect(container.querySelector("[data-physical-devices-empty]")).not.toBeNull());
    expect(container.querySelector("[data-physical-recovery]")).toBeNull();
  });

  it("keeps the generic next step for an older host's 503 and for a recovery id it does not know", async () => {
    serve(() => Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable" }, { status: 503 }));
    const container = mountScreen();
    const step = await vi.waitFor(() => {
      const found = container.querySelector<HTMLElement>("[data-physical-recovery]");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(step.dataset.physicalRecovery).toBe("retry");
    expect(step.textContent).toBe(RETRY_STEP);
    expect(container.textContent).not.toContain("usbmuxd");

    cleanup?.();
    cleanup = null;
    resetDeviceStateStoreForTests();
    serve(() => Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable", recovery: "run_this_command" }, { status: 503 }));
    const unknown = mountScreen();
    await vi.waitFor(() => expect(unknown.querySelector('[data-physical-recovery="retry"]')).not.toBeNull());
    expect(unknown.textContent).not.toContain("usbmuxd");
  });

  it("never lets an older usbmuxd reply replace a newer reply's step", async () => {
    let releaseFirst: ((response: Response) => void) | null = null;
    let calls = 0;
    serve(() => {
      calls += 1;
      return calls === 1
        ? new Promise<Response>((resolve) => { releaseFirst = resolve; })
        : Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable" }, { status: 503 });
    });
    const container = mountScreen();
    await vi.waitFor(() => expect(releaseFirst).not.toBeNull());
    const refreshAll = await vi.waitFor(() => {
      const found = [...container.querySelectorAll("button")].find((button) => button.textContent === "Refresh" && !button.disabled);
      expect(found).toBeDefined();
      return found!;
    });
    await act(async () => refreshAll.click());
    await vi.waitFor(() => expect(container.querySelector('[data-physical-recovery="retry"]')).not.toBeNull());
    expect(calls).toBe(2);
    // The older reply is dropped silently, so wait for the screen to read its body, then let its promise chain finish.
    const stale = usbmuxd503();
    const readBody = stale.text.bind(stale);
    let bodyRead: () => void = () => {};
    const read = new Promise<void>((resolve) => { bodyRead = resolve; });
    stale.text = async () => {
      const body = await readBody();
      bodyRead();
      return body;
    };
    await act(async () => {
      releaseFirst!(stale);
      await read;
      for (let turn = 0; turn < 50; turn += 1) await Promise.resolve();
    });
    expect(container.querySelector<HTMLElement>("[data-physical-recovery]")?.dataset.physicalRecovery).toBe("retry");
    expect(container.textContent).not.toContain("usbmuxd");
  });
});
