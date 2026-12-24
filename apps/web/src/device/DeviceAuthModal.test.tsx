// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, type DeviceServiceState } from "@goat2/contracts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { V1Boundary } from "../surfaces.ts";
import { resetDeviceStateStoreForTests } from "../state/device";
import { DeviceAuthModal, DeviceRuntimeAuthCard } from "./DeviceAuthModal";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
const originalFetch = globalThis.fetch;

function sampleState(overrides: Partial<DeviceServiceState> = {}): DeviceServiceState {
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
        hubInstalled: true,
        agentDeviceInstalled: true,
      },
    ],
    hostStatus: "ready",
    hostStatuses: { local: { status: "ready" } },
    devices: [],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
    ...overrides,
  };
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

beforeEach(() => {
  resetDeviceStateStoreForTests();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "bearer" };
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
});

afterEach(() => {
  resetDeviceStateStoreForTests();
  delete window.goat2Host;
  globalThis.fetch = originalFetch;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("DeviceAuthModal", () => {
  it("confirms USB transport via physicalList, rejects Wi-Fi-only for Step 1, shows LAN/Pen 2 copy, and shows Paired. Agent control is off.", async () => {
    const wifiPayloads: unknown[] = [];
    let physicalDevicesPayload: unknown = {
      devices: [
        { udid: "WIFI-ONLY", name: "Wi-Fi iPhone", transport: "wifi", paired_wifi: true },
      ],
    };

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json(physicalDevicesPayload);
      }
      if (url.endsWith("/api/device/physical-ios/USB-IPHONE-1/pair-wifi")) {
        wifiPayloads.push(JSON.parse(String(init?.body)));
        return Response.json({});
      }
      return Response.json(sampleState());
    }) as typeof fetch;

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onOpenChange = vi.fn();

    // Wi-Fi-only device must NOT falsely satisfy USB Step 1.
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open
              onOpenChange={onOpenChange}
              environmentId={ENV_ID}
              state={sampleState({
                devices: [
                  {
                    hostId: "local",
                    id: "WIFI-ONLY",
                    platform: "ios",
                    name: "Wi-Fi iPhone",
                    version: "iOS 27.0",
                    booted: true,
                    physical: true,
                  },
                ],
              })}
              canConfigure
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });

    await vi.waitFor(() => {
      expect(document.body.querySelector('[role="dialog"]')).not.toBeNull();
    });
    expect(document.body.textContent).toContain("Ethernet");
    expect(document.body.textContent).toContain("Pen 2");
    expect(document.body.textContent).toContain("start read-only");
    const saveWifiDisabled = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Save Wi-Fi pairing",
    );
    expect(saveWifiDisabled?.disabled).toBe(true);

    // Now re-render with a confirmed USB physical iPhone whose allow_control is explicitly false.
    physicalDevicesPayload = {
      devices: [
        { udid: "USB-IPHONE-1", name: "Jun iPhone 18", transport: "usb", paired_wifi: false, allow_control: false },
      ],
    };
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open={false}
              onOpenChange={onOpenChange}
              environmentId={ENV_ID}
              state={sampleState()}
              canConfigure
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open
              onOpenChange={onOpenChange}
              environmentId={ENV_ID}
              state={sampleState()}
              canConfigure
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });

    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("Jun iPhone 18");
    });

    // Safe focus: initial focus lands on the dialog heading (NOT Save Wi-Fi pairing).
    const title = document.body.querySelector('[data-slot="dialog-title"]');
    expect(title).not.toBeNull();
    // Base UI schedules initial focus on the next animation frame.
    await vi.waitFor(() => expect(document.activeElement).toBe(title));

    // Wi-Fi toggle defaults to ON.
    const wifiSwitch = document.body.querySelector<HTMLElement>('[role="switch"]');
    expect(wifiSwitch?.getAttribute("aria-checked")).toBe("true");

    const saveWifiButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Save Wi-Fi pairing",
    );
    expect(saveWifiButton?.disabled).toBe(false);
    await act(async () => {
      saveWifiButton?.click();
    });

    await vi.waitFor(() => {
      expect(wifiPayloads).toEqual([{ enabled: true }]);
      expect(document.body.textContent).toContain("Paired. Agent control is off.");
    });

    // Turning Wi-Fi toggle OFF asks for confirmation first, then sends { enabled: false } and refreshes the device
    // list without a false Paired banner.
    await act(async () => {
      wifiSwitch?.click();
    });
    expect(wifiSwitch?.getAttribute("aria-checked")).toBe("false");
    await act(async () => {
      saveWifiButton?.click();
    });
    const confirmAlert = document.body.querySelector<HTMLElement>('[role="alert"]');
    expect(confirmAlert).not.toBeNull();
    expect(wifiPayloads).toEqual([{ enabled: true }]);
    const confirmButton = [...(confirmAlert?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find(
      (btn) => btn.textContent?.trim() === "Confirm",
    );
    expect(confirmButton).toBeDefined();
    await act(async () => {
      confirmButton?.click();
    });
    await vi.waitFor(() => {
      expect(wifiPayloads).toEqual([{ enabled: true }, { enabled: false }]);
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });

    act(() => root.unmount());
    container.remove();
  });

  it("handles Android 2-port Wireless Debugging pairing, clears pairing code on success/close, and never leaks code in errors", async () => {
    let failPair = true;
    const pairBodies: unknown[] = [];
    const connectBodies: unknown[] = [];

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/adb/pair")) {
        pairBodies.push(JSON.parse(String(init?.body)));
        if (failPair) {
          return new Response(JSON.stringify({ error: "bad code 987654" }), { status: 400 });
        }
        return Response.json({});
      }
      if (url.endsWith("/api/device/adb/connect")) {
        connectBodies.push(JSON.parse(String(init?.body)));
        return Response.json({ ok: true, address: "192.168.1.42:40123", duplicateTransport: true });
      }
      return Response.json(sampleState());
    }) as typeof fetch;

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    const onOpenChange = vi.fn();

    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open
              onOpenChange={onOpenChange}
              environmentId={ENV_ID}
              state={sampleState()}
              canConfigure
              initialTab="android"
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });

    await vi.waitFor(() => expect(document.body.textContent).toContain("pairing address"));
    expect(document.body.textContent).not.toContain("5555");

    const pairAddrInput = document.body.querySelector<HTMLInputElement>('input[placeholder="192.168.1.42:37123"]')!;
    const codeInput = document.body.querySelector<HTMLInputElement>('input[placeholder="123456"]')!;
    const connectAddrInput = document.body.querySelector<HTMLInputElement>('input[placeholder="192.168.1.42:40123"]')!;
    const pairButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Pair device",
    )!;
    const connectButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Connect",
    )!;

    // Carry the pairing host without copying the pairing port, unless the user edits it.
    await act(async () => {
      setInputValue(pairAddrInput, "192.168.1.42:37123");
    });
    expect(connectAddrInput.value).toBe("192.168.1.42:");
    await act(async () => {
      setInputValue(connectAddrInput, "10.0.0.5:40000");
      setInputValue(pairAddrInput, "192.168.1.43:37123");
    });
    expect(connectAddrInput.value).toBe("10.0.0.5:40000");

    // Validation rejects invalid 6-digit code.
    await act(async () => {
      setInputValue(pairAddrInput, "192.168.1.42:37123");
      setInputValue(codeInput, "12");
    });
    await act(async () => {
      pairButton.click();
    });
    expect(document.body.querySelector('[role="alert"]')?.textContent).toContain("6-digit");
    expect(codeInput.getAttribute("aria-invalid")).toBe("true");
    expect(document.getElementById(codeInput.getAttribute("aria-describedby")!)?.textContent).toContain("6-digit");
    expect(pairBodies).toEqual([]);

    // Failed pair must NOT echo the pairing code in error alert.
    await act(async () => {
      setInputValue(codeInput, "987654");
    });
    await act(async () => {
      pairButton.click();
    });
    await vi.waitFor(() => {
      const alertText = document.body.querySelector('[role="alert"]')?.textContent ?? "";
      expect(alertText.length).toBeGreaterThan(0);
      expect(alertText).not.toContain("987654");
    });

    // Successful pair clears pairing code and displays "Paired. Agent control is off."
    failPair = false;
    await act(async () => {
      pairButton.click();
    });
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("Paired. Agent control is off.");
    });
    expect(codeInput.value).toBe("");
    expect(pairBodies.at(-1)).toEqual({ address: "192.168.1.42:37123", pairingCode: "987654" });

    // Separate IP:CONNECT_PORT triggers /api/device/adb/connect and surfaces duplicate transport status.
    await act(async () => {
      setInputValue(connectAddrInput, "192.168.1.42:40123");
    });
    await act(async () => {
      connectButton.click();
    });
    await vi.waitFor(() => {
      expect(connectBodies).toEqual([{ address: "192.168.1.42:40123" }]);
      expect(document.body.textContent).toContain("USB");
    });

    // Closing modal clears any typed pairing code.
    await act(async () => {
      setInputValue(codeInput, "654321");
    });
    const closeButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Close",
    )!;
    await act(async () => {
      closeButton.click();
    });
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(codeInput.value).toBe("");

    act(() => root.unmount());
    container.remove();
  });

  it("never falsely claims agent control is off when Apple allowControl is true/unknown or Android machine access is on, and allows turning off Apple control", async () => {
    const controlModeBodies: unknown[] = [];
    let currentAllowControl: boolean | undefined = true;

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json({
          devices: [
            {
              udid: "USB-AUTHED",
              name: "Authorized iPhone",
              transport: "usb",
              paired_wifi: false,
              ...(currentAllowControl !== undefined ? { allow_control: currentAllowControl } : {}),
            },
          ],
        });
      }
      if (url.endsWith("/api/device/physical-ios/USB-AUTHED/pair-wifi")) {
        return Response.json({});
      }
      if (url.endsWith("/api/device/physical-ios/USB-AUTHED/control-mode")) {
        const body = JSON.parse(String(init?.body)) as { allowControl: boolean };
        controlModeBodies.push(body);
        currentAllowControl = body.allowControl;
        return Response.json({});
      }
      if (url.endsWith("/api/device/adb/pair")) {
        return Response.json({});
      }
      return Response.json(sampleState({ agentAccessEnabled: true }));
    }) as typeof fetch;

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    // 1) Previously authorized Apple device (allow_control: true): must warn & offer Turn off device control.
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open
              onOpenChange={() => {}}
              environmentId={ENV_ID}
              state={sampleState()}
              canConfigure
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });
    await vi.waitFor(() => expect(document.body.textContent).toContain("Authorized iPhone"));
    const saveWifi = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Save Wi-Fi pairing",
    )!;
    await act(async () => {
      saveWifi.click();
    });
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("currently enabled on this device");
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });

    // Clicking Turn off device control sends POST /control-mode { allowControl: false } and updates to confirmed off.
    const disableBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Turn off device control",
    )!;
    await act(async () => {
      disableBtn.click();
    });
    await vi.waitFor(() => {
      expect(controlModeBodies).toEqual([{ allowControl: false }]);
      expect(document.body.textContent).toContain("Paired. Agent control is off.");
    });

    // 2) Unknown allowControl (omitted): must ask user to confirm in Settings → Devices, never claim off.
    currentAllowControl = undefined;
    await act(async () => {
      saveWifi.click();
    });
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("Confirm agent control in Settings");
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });

    // 3) Android pair when machine agentAccessEnabled is true: must NOT falsely claim control is off.
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open
              onOpenChange={() => {}}
              environmentId={ENV_ID}
              state={sampleState({ agentAccessEnabled: true })}
              canConfigure
              initialTab="android"
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });
    const androidTab = [...document.body.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(
      (b) => b.textContent?.trim() === "Android",
    )!;
    await act(async () => {
      androidTab.click();
    });
    const pairAddrInput = document.body.querySelector<HTMLInputElement>('input[placeholder="192.168.1.42:37123"]')!;
    const codeInput = document.body.querySelector<HTMLInputElement>('input[placeholder="123456"]')!;
    const pairButton = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (btn) => btn.textContent?.trim() === "Pair device",
    )!;
    await act(async () => {
      setInputValue(pairAddrInput, "192.168.1.42:37123");
      setInputValue(codeInput, "123456");
    });
    await act(async () => {
      pairButton.click();
    });
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("Agent access is on");
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });

    act(() => root.unmount());
    container.remove();
  });
});

describe("DeviceAuthModal management", () => {
  it("preselects Wi-Fi paired devices, preserves USB pairing check, and toggles control both ways", async () => {
    let allowed = false;
    const changes: boolean[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json({ devices: [
        { udid: "USB-1", name: "USB phone", transport: "usb", paired_wifi: false, allow_control: false },
        { udid: "WIFI-1", name: "Wi-Fi phone", transport: "wifi", paired_wifi: true, allow_control: allowed },
      ] });
      if (url.endsWith("/api/device/physical-ios/WIFI-1/control-mode")) {
        allowed = (JSON.parse(String(init?.body)) as { allowControl: boolean }).allowControl;
        changes.push(allowed);
        return Response.json({});
      }
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    await act(async () => root.render(<V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure initialDeviceId="WIFI-1" /></AppAtomRegistryProvider></V1Boundary>));
    await vi.waitFor(() => expect(document.body.querySelector<HTMLSelectElement>("select")?.value).toBe("WIFI-1"));
    expect(document.body.textContent).toContain("Wi-Fi phone");
    expect(document.body.textContent).toContain("Connect your device using USB.");
    const save = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Save Wi-Fi pairing")!;
    expect(save.disabled).toBe(true);
    const control = () => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Control: "))!;
    expect(control().textContent).toContain("Control: Off");
    await act(async () => control().click());
    await vi.waitFor(() => expect(changes).toEqual([true]));
    await vi.waitFor(() => expect(control().textContent).toContain("Control: On"));
    await act(async () => control().click());
    await vi.waitFor(() => expect(changes).toEqual([true, false]));
    act(() => root.unmount()); container.remove();
  });

  it("confirms before disabling Wi-Fi pairing", async () => {
    const changes: unknown[] = [];
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json({ devices: [{ udid: "USB-1", name: "USB phone", transport: "usb", paired_wifi: true, allow_control: false }] });
      if (url.endsWith("/api/device/physical-ios/USB-1/pair-wifi")) { changes.push(JSON.parse(String(init?.body))); return Response.json({}); }
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
    await act(async () => root.render(<V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure /></AppAtomRegistryProvider></V1Boundary>));
    await vi.waitFor(() => expect(document.body.textContent).toContain("USB phone"));
    await act(async () => document.body.querySelector<HTMLElement>('[role="switch"]')!.click());
    await act(async () => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Save Wi-Fi pairing")!.click());
    expect(changes).toEqual([]);
    expect(document.body.textContent).toContain("Turn off Wi-Fi pairing?");
    await act(async () => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Confirm")!.click());
    await vi.waitFor(() => expect(changes).toEqual([{ enabled: false }]));
    act(() => root.unmount()); container.remove();
  });

  it("names the usbmuxd step when this machine's discovery answers with it, and keeps the host's message otherwise (issue 5564)", async () => {
    let answer = () =>
      Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable", recovery: "usbmuxd_unreachable" }, { status: 503 });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device/physical-ios/devices")) return answer();
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
    await act(async () => root.render(<V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure /></AppAtomRegistryProvider></V1Boundary>));
    try {
      await vi.waitFor(() =>
        expect(document.body.textContent).toContain(
          "This machine can’t reach usbmuxd, the Linux service that finds iPhones and iPads connected by USB. Install usbmuxd, check that it’s running and that GOAT can use it, connect the iPhone or iPad by USB, then select Refresh.",
        ),
      );
      answer = () => Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable" }, { status: 503 });
      await act(async () => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === "Refresh")!.click());
      await vi.waitFor(() => expect(document.body.textContent).toContain("Device service unavailable"));
      expect(document.body.textContent).not.toContain("usbmuxd");
    } finally {
      act(() => root.unmount()); container.remove();
    }
  });

  it("drops the usbmuxd step once a later background scan reads the list (issue 5564)", async () => {
    let answer = () =>
      Response.json({ ok: false, code: "sidecar_unavailable", message: "Device service unavailable", recovery: "usbmuxd_unreachable" }, { status: 503 });
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/api/device/physical-ios/devices")) return answer();
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
    vi.useFakeTimers();
    try {
      await act(async () => {
        root.render(<V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure /></AppAtomRegistryProvider></V1Boundary>);
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(document.body.textContent).toContain("This machine can’t reach usbmuxd");
      answer = () => Response.json({ devices: [{ udid: "USB-1", name: "Work iPhone", transport: "usb", paired_wifi: false, allow_control: false }] });
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(document.body.textContent).toContain("Work iPhone");
      expect(document.body.textContent).not.toContain("usbmuxd");
    } finally {
      vi.useRealTimers(); act(() => root.unmount()); container.remove();
    }
  });

  it("refreshes periodically without overlap and stops on tab change or close", async () => {
    let calls = 0;
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/api/device/physical-ios/devices")) { calls++; return Response.json({ devices: [] }); }
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
    const render = (open: boolean) => <V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open={open} onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure /></AppAtomRegistryProvider></V1Boundary>;
    vi.useFakeTimers();
    await act(async () => { root.render(render(true)); await Promise.resolve(); });
    expect(calls).toBe(1);
    // Advance far enough for bounded discovery to repeat without waiting in real time.
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(calls).toBeGreaterThan(1);
    expect(calls).toBeLessThanOrEqual(7);
    const android = [...document.body.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.textContent?.trim() === "Android")!;
    await act(async () => android.click());
    const afterTab = calls;
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(calls).toBe(afterTab);
    const appleTab = [...document.body.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.textContent?.trim() === "iPhone · iPad")!;
    await act(async () => appleTab.click());
    expect(calls).toBe(afterTab + 1);
    await act(async () => root.render(render(false)));
    const afterClose = calls;
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(calls).toBe(afterClose);
    vi.useRealTimers(); act(() => root.unmount()); container.remove();
  });

  it("pauses the device scan while the window is hidden and scans once when it shows again (PR-059)", async () => {
    let calls = 0;
    let visibility: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
    const setVisibility = (next: DocumentVisibilityState) => { visibility = next; document.dispatchEvent(new Event("visibilitychange")); };
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/api/device/physical-ios/devices")) { calls++; return Response.json({ devices: [] }); }
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
    vi.useFakeTimers();
    try {
      await act(async () => {
        root.render(<V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure /></AppAtomRegistryProvider></V1Boundary>);
        await Promise.resolve();
      });
      expect(calls).toBe(1);
      await act(async () => { setVisibility("hidden"); });
      await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
      expect(calls).toBe(1);
      await act(async () => { setVisibility("visible"); await Promise.resolve(); });
      expect(calls).toBe(2);
      await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
      expect(calls).toBe(3);
    } finally {
      vi.useRealTimers(); act(() => root.unmount()); container.remove();
      delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
    }
  });

  it("scans again after a scan still running when the window shows again (PR-059 review)", async () => {
    let calls = 0;
    const pending: Array<() => void> = [];
    let visibility: DocumentVisibilityState = "visible";
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
    const setVisibility = (next: DocumentVisibilityState) => { visibility = next; document.dispatchEvent(new Event("visibilitychange")); };
    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      if (String(input).endsWith("/api/device/physical-ios/devices")) {
        calls++;
        await new Promise<void>((resolve) => pending.push(resolve));
        return Response.json({ devices: [] });
      }
      return Response.json(sampleState());
    }) as typeof fetch;
    const container = document.createElement("div"); document.body.append(container); const root = createRoot(container);
    try {
      await act(async () => {
        root.render(<V1Boundary><AppAtomRegistryProvider><DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure /></AppAtomRegistryProvider></V1Boundary>);
      });
      await vi.waitFor(() => expect(calls).toBe(1));
      // The first scan is still running when the window hides and shows again.
      await act(async () => { setVisibility("hidden"); setVisibility("visible"); });
      expect(calls).toBe(1);
      await act(async () => { pending.shift()?.(); });
      await vi.waitFor(() => expect(calls).toBe(2));
      await act(async () => { pending.shift()?.(); });
    } finally {
      act(() => root.unmount()); container.remove();
      delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
    }
  });
});

describe("DeviceRuntimeAuthCard", () => {
  it("focuses heading on mount, dismisses via Escape from focused heading without resuming, restores focus on unmount, and disables resume without permission", () => {
    const resume = vi.fn(), dismiss = vi.fn(), takeover = vi.fn(), stop = vi.fn();
    const triggerButton = document.createElement("button");
    triggerButton.textContent = "Prior focus";
    document.body.append(triggerButton);
    triggerButton.focus();
    expect(document.activeElement).toBe(triggerButton);

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);
    act(() =>
      root.render(
        <DeviceRuntimeAuthCard
          deviceName="Test phone"
          platform="ios"
          transport="usb"
          threadLabel="thr_123"
          reason="Face ID required"
          canOperate={false}
          onResume={resume}
          onDismiss={dismiss}
          onTakeOver={takeover}
          onStop={stop}
        />,
      ),
    );
    const dialog = container.querySelector('[role="dialog"]')!;
    const heading = dialog.querySelector("h3")!;
    expect(document.activeElement).toBe(heading);
    expect(dialog.getAttribute("aria-describedby")).toBeTruthy();
    // A card in the device panel covers nothing, so a screen reader must still reach the rest of the page.
    expect(dialog.hasAttribute("aria-modal")).toBe(false);
    expect(dialog.textContent).toContain("Test phone");
    expect(dialog.textContent).toContain("USB");
    expect(dialog.textContent).not.toContain("thr_123");
    expect(heading.className).toContain("focus-visible:ring-2");
    expect(dialog.querySelector('button[aria-label="Close"]')).not.toBeNull();
    expect(dialog.textContent).toContain("Face ID required");
    expect(dialog.textContent).toContain("queued agent inputs");
    const resumeButton = [...container.querySelectorAll("button")].find(
      (item) => item.textContent?.trim() === "Resume",
    );
    expect(resumeButton?.disabled).toBe(true);
    act(() =>
      document.activeElement?.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      ),
    );
    expect(dismiss).toHaveBeenCalledOnce();
    expect(resume).not.toHaveBeenCalled();

    // Operator with permission can invoke Resume, Take over manually, and Stop (keep completed steps).
    act(() =>
      root.render(
        <DeviceRuntimeAuthCard
          deviceName="Test phone"
          platform="ios"
          transport="wifi"
          threadLabel="thr_123"
          reason="Face ID required"
          canOperate
          onResume={resume}
          onDismiss={dismiss}
          onTakeOver={takeover}
          onStop={stop}
        />,
      ),
    );
    const buttons = [...container.querySelectorAll("button")];
    act(() => buttons.find((b) => b.textContent?.trim() === "Resume")?.click());
    act(() => buttons.find((b) => b.textContent?.trim() === "Take over manually")?.click());
    act(() => buttons.find((b) => b.textContent?.trim() === "Stop (keep completed steps)")?.click());
    expect(resume).toHaveBeenCalledOnce();
    expect(takeover).toHaveBeenCalledOnce();
    expect(stop).toHaveBeenCalledOnce();

    act(() => root.unmount());
    expect(document.activeElement).toBe(triggerButton);
    container.remove();
    triggerButton.remove();
  });

  it("supports Refresh button, multi-device USB selector, setup guide deep link, and real host errors without leaking pairing code (PD-209, PD-210)", async () => {
    let listAttempt = 0;
    const pairedUdids: string[] = [];

    globalThis.fetch = vi.fn(async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device/physical-ios/devices")) {
        listAttempt++;
        if (listAttempt === 1) {
          return Response.json({ devices: [] });
        }
        return Response.json({
          devices: [
            { udid: "USB-1", name: "Work iPhone", transport: "usb", paired_wifi: false, allow_control: false },
            { udid: "USB-2", name: "QA iPad", transport: "usb", paired_wifi: false, allow_control: false },
          ],
        });
      }
      if (url.endsWith("/api/device/physical-ios/USB-2/pair-wifi")) {
        pairedUdids.push("USB-2");
        return new Response(JSON.stringify({ error: "Device must be unlocked before Wi-Fi pairing" }), { status: 409 });
      }
      if (url.endsWith("/api/device/adb/connect")) {
        return new Response(JSON.stringify({ error: "Connection refused by 192.168.1.42:40123" }), { status: 400 });
      }
      return Response.json(sampleState());
    }) as typeof fetch;

    const container = document.createElement("div");
    document.body.append(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal
              open
              onOpenChange={vi.fn()}
              environmentId={ENV_ID}
              state={sampleState()}
              canConfigure
            />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });

    await vi.waitFor(() => {
      expect(document.body.querySelector('[role="dialog"]')).not.toBeNull();
    });
    expect(listAttempt).toBe(1);

    // Setup guide link points to live trygoat.ai phone guide.
    const guideLink = document.body.querySelector<HTMLAnchorElement>('a[href="https://trygoat.ai/phone/#ios-pairing"]');
    expect(guideLink).not.toBeNull();

    // Click Refresh to discover two USB devices.
    const refreshBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Refresh",
    )!;
    expect(refreshBtn).toBeDefined();
    await act(async () => {
      refreshBtn.click();
    });
    await vi.waitFor(() => {
      expect(document.body.querySelector("select")).not.toBeNull();
    });
    const select = document.body.querySelector<HTMLSelectElement>("select")!;
    expect([...select.options].map((o) => o.value)).toEqual(["USB-1", "USB-2"]);

    // Select the second USB device and trigger Save Wi-Fi pairing; real host error is surfaced.
    await act(async () => {
      select.value = "USB-2";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const saveBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Save Wi-Fi pairing",
    )!;
    await act(async () => {
      saveBtn.click();
    });
    await vi.waitFor(() => {
      expect(pairedUdids).toEqual(["USB-2"]);
      expect(document.body.querySelector('[role="alert"]')?.textContent).toContain(
        "Device must be unlocked before Wi-Fi pairing",
      );
    });

    // Switch to Android tab: failed connect shows real error message.
    const androidTab = [...document.body.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find(
      (b) => b.textContent?.trim() === "Android",
    )!;
    await act(async () => {
      androidTab.click();
    });
    const connectInput = document.body.querySelector<HTMLInputElement>('input[placeholder="192.168.1.42:40123"]')!;
    await act(async () => {
      setInputValue(connectInput, "192.168.1.42:40123");
    });
    const connectBtn = [...document.body.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Connect",
    )!;
    await act(async () => {
      connectBtn.click();
    });
    await vi.waitFor(() => {
      expect(document.body.querySelector('[role="alert"]')?.textContent).toContain(
        "Connection refused by 192.168.1.42:40123",
      );
    });

    act(() => root.unmount());
    container.remove();
  });
});
it("points the setup guide at the Korean page when the document language changes while the modal is open", async () => {
  globalThis.fetch = vi.fn(async (input: RequestInfo | URL) =>
    String(input).endsWith("/api/device/physical-ios/devices") ? Response.json({ devices: [] }) : Response.json(sampleState())) as typeof fetch;
  const previousLanguage = document.documentElement.lang;
  document.documentElement.lang = "en";
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal open onOpenChange={vi.fn()} environmentId={ENV_ID} state={sampleState()} canConfigure />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
    });
    await vi.waitFor(() => {
      expect(document.body.querySelector('a[href="https://trygoat.ai/phone/#ios-pairing"]')).not.toBeNull();
    });
    // Only the lang attribute changes; the open modal's link follows it.
    await act(async () => { document.documentElement.lang = "ko"; });
    await vi.waitFor(() => {
      expect(document.body.querySelector('a[href="https://trygoat.ai/ko/phone/#ios-pairing"]')).not.toBeNull();
    });
  } finally {
    act(() => root.unmount());
    container.remove();
    document.documentElement.lang = previousLanguage;
  }
});
