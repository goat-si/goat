// @vitest-environment jsdom
import { act, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, type DeviceServiceState } from "@goat2/contracts";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { V1Boundary } from "../surfaces.ts";
import { resetDeviceStateStoreForTests } from "../state/device";
import { DeviceAuthModal, DeviceRuntimeAuthCard } from "./DeviceAuthModal";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const ENV_ID = EnvironmentId.make("goat2-local");
const originalFetch = globalThis.fetch;
const mounted: Array<{ root: Root; container: HTMLDivElement }> = [];
let restoreVisibility: (() => void) | null = null;

function sampleState(overrides: Partial<DeviceServiceState> = {}): DeviceServiceState {
  return {
    hosts: [{
      id: "local", kind: "local", label: "This machine",
      platforms: [{ platform: "ios", available: true }, { platform: "android", available: true }],
      hubInstalled: true, agentDeviceInstalled: true,
    }],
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

function iosDevice(overrides: Record<string, unknown> = {}) {
  return { udid: "USB-1", name: "USB phone", transport: "usb", paired_wifi: false, allow_control: false, ...overrides };
}

function usbmuxdError(withRecovery = true): Response {
  return Response.json(
    { ok: false, code: "sidecar_unavailable", message: "Device service unavailable", ...(withRecovery ? { recovery: "usbmuxd_unreachable" } : {}) },
    { status: 503 },
  );
}

function setInputValue(input: HTMLInputElement, value: string): void {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
  input.dispatchEvent(new Event("change", { bubbles: true }));
}

const inputByPlaceholder = (ph: string) => document.body.querySelector<HTMLInputElement>(`input[placeholder="${ph}"]`)!;
const findButton = (label: string, root: ParentNode = document.body) =>
  [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);
const findTab = (label: string) =>
  [...document.body.querySelectorAll<HTMLButtonElement>('[role="tab"]')].find((b) => b.textContent?.trim() === label)!;
const alertText = () => document.body.querySelector('[role="alert"]')?.textContent ?? "";
const clickEl = (el: HTMLElement | null | undefined) => act(async () => { el?.click(); });

function mockFetch(handler: (url: string, init?: RequestInit) => Response | Promise<Response | undefined> | undefined): void {
  globalThis.fetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => (await handler(String(input), init)) ?? Response.json(sampleState())) as typeof fetch;
}

function mockVisibility(): (next: DocumentVisibilityState) => void {
  let visibility: DocumentVisibilityState = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  restoreVisibility = () => { delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState; };
  return (next) => { visibility = next; document.dispatchEvent(new Event("visibilitychange")); };
}

async function mountModal(props: Partial<ComponentProps<typeof DeviceAuthModal>> = {}, afterRender?: () => Promise<void>) {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  mounted.push({ root, container });
  const rerender = async (next: Partial<ComponentProps<typeof DeviceAuthModal>> = {}) => {
    await act(async () => {
      root.render(
        <V1Boundary>
          <AppAtomRegistryProvider>
            <DeviceAuthModal open onOpenChange={() => {}} environmentId={ENV_ID} state={sampleState()} canConfigure {...props} {...next} />
          </AppAtomRegistryProvider>
        </V1Boundary>,
      );
      if (afterRender) await afterRender();
    });
  };
  await rerender();
  return { container, rerender };
}

beforeEach(() => {
  resetDeviceStateStoreForTests();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "bearer" };
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  }
  if (typeof Element.prototype.getAnimations !== "function") Element.prototype.getAnimations = () => [];
});

afterEach(() => {
  while (mounted.length > 0) {
    const { root, container } = mounted.pop()!;
    act(() => root.unmount());
    container.remove();
  }
  restoreVisibility?.();
  restoreVisibility = null;
  vi.useRealTimers();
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
      devices: [iosDevice({ udid: "WIFI-ONLY", name: "Wi-Fi iPhone", transport: "wifi", paired_wifi: true })],
    };

    mockFetch((url, init) => {
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json(physicalDevicesPayload);
      if (url.endsWith("/api/device/physical-ios/USB-IPHONE-1/pair-wifi")) {
        wifiPayloads.push(JSON.parse(String(init?.body)));
        return Response.json({});
      }
      return undefined;
    });

    const { rerender } = await mountModal({
      onOpenChange: vi.fn(),
      state: sampleState({
        devices: [{ hostId: "local", id: "WIFI-ONLY", platform: "ios", name: "Wi-Fi iPhone", version: "iOS 27.0", booted: true, physical: true }],
      }),
    });

    await vi.waitFor(() => expect(document.body.querySelector('[role="dialog"]')).not.toBeNull());
    for (const copy of ["Ethernet", "Pen 2", "start read-only"]) expect(document.body.textContent).toContain(copy);
    expect(findButton("Save Wi-Fi pairing")?.disabled).toBe(true);

    // Re-open with a confirmed USB physical iPhone whose allow_control is explicitly false.
    physicalDevicesPayload = { devices: [iosDevice({ udid: "USB-IPHONE-1", name: "Jun iPhone 18" })] };
    await rerender({ open: false, state: sampleState() });
    await rerender({ open: true, state: sampleState() });
    await vi.waitFor(() => expect(document.body.textContent).toContain("Jun iPhone 18"));

    // Safe focus lands on the dialog heading, not Save Wi-Fi pairing.
    const title = document.body.querySelector('[data-slot="dialog-title"]');
    expect(title).not.toBeNull();
    await vi.waitFor(() => expect(document.activeElement).toBe(title));

    const wifiSwitch = document.body.querySelector<HTMLElement>('[role="switch"]');
    expect(wifiSwitch?.getAttribute("aria-checked")).toBe("true");
    const saveWifiButton = findButton("Save Wi-Fi pairing");
    expect(saveWifiButton?.disabled).toBe(false);
    await clickEl(saveWifiButton);

    await vi.waitFor(() => {
      expect(wifiPayloads).toEqual([{ enabled: true }]);
      expect(document.body.textContent).toContain("Paired. Agent control is off.");
    });

    // Turning Wi-Fi OFF requires confirmation first, then sends { enabled: false } and clears Paired banner.
    await clickEl(wifiSwitch);
    expect(wifiSwitch?.getAttribute("aria-checked")).toBe("false");
    await clickEl(saveWifiButton);
    const confirmAlert = document.body.querySelector<HTMLElement>('[role="alert"]');
    expect(confirmAlert).not.toBeNull();
    expect(wifiPayloads).toEqual([{ enabled: true }]);
    const confirmButton = findButton("Confirm", confirmAlert!);
    expect(confirmButton).toBeDefined();
    await clickEl(confirmButton);
    await vi.waitFor(() => {
      expect(wifiPayloads).toEqual([{ enabled: true }, { enabled: false }]);
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });
  });

  it("handles Android 2-port Wireless Debugging pairing, clears pairing code on success/close, and never leaks code in errors", async () => {
    let failPair = true;
    const pairBodies: unknown[] = [];
    const connectBodies: unknown[] = [];

    mockFetch((url, init) => {
      if (url.endsWith("/api/device/adb/pair")) {
        pairBodies.push(JSON.parse(String(init?.body)));
        return failPair ? new Response(JSON.stringify({ error: "bad code 987654" }), { status: 400 }) : Response.json({});
      }
      if (url.endsWith("/api/device/adb/connect")) {
        connectBodies.push(JSON.parse(String(init?.body)));
        return Response.json({ ok: true, address: "192.168.1.42:40123", duplicateTransport: true });
      }
      return undefined;
    });

    const onOpenChange = vi.fn();
    await mountModal({ onOpenChange, initialTab: "android" });
    await vi.waitFor(() => expect(document.body.textContent).toContain("pairing address"));
    expect(document.body.textContent).not.toContain("5555");

    const pairAddrInput = inputByPlaceholder("192.168.1.42:37123");
    const codeInput = inputByPlaceholder("123456");
    const connectAddrInput = inputByPlaceholder("192.168.1.42:40123");
    const pairButton = findButton("Pair device")!;
    const connectButton = findButton("Connect")!;

    // Carry pairing host without port unless the user edits connectAddrInput.
    await act(async () => setInputValue(pairAddrInput, "192.168.1.42:37123"));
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
    await clickEl(pairButton);
    expect(alertText()).toContain("6-digit");
    expect(codeInput.getAttribute("aria-invalid")).toBe("true");
    expect(document.getElementById(codeInput.getAttribute("aria-describedby")!)?.textContent).toContain("6-digit");
    expect(pairBodies).toEqual([]);

    // Failed pair must never echo the pairing code in error alert.
    await act(async () => setInputValue(codeInput, "987654"));
    await clickEl(pairButton);
    await vi.waitFor(() => {
      expect(alertText().length).toBeGreaterThan(0);
      expect(alertText()).not.toContain("987654");
    });

    // Successful pair clears code and shows "Paired. Agent control is off."
    failPair = false;
    await clickEl(pairButton);
    await vi.waitFor(() => expect(document.body.textContent).toContain("Paired. Agent control is off."));
    expect(codeInput.value).toBe("");
    expect(pairBodies.at(-1)).toEqual({ address: "192.168.1.42:37123", pairingCode: "987654" });

    // Separate connect address triggers /api/device/adb/connect and surfaces duplicate transport status.
    await act(async () => setInputValue(connectAddrInput, "192.168.1.42:40123"));
    await clickEl(connectButton);
    await vi.waitFor(() => {
      expect(connectBodies).toEqual([{ address: "192.168.1.42:40123" }]);
      expect(document.body.textContent).toContain("USB");
    });

    // Closing modal clears any typed pairing code.
    await act(async () => setInputValue(codeInput, "654321"));
    await clickEl(findButton("Close"));
    expect(onOpenChange).toHaveBeenCalledWith(false);
    expect(codeInput.value).toBe("");
  });

  it("never falsely claims agent control is off when Apple allowControl is true/unknown or Android machine access is on, and allows turning off Apple control", async () => {
    const controlModeBodies: unknown[] = [];
    let currentAllowControl: boolean | undefined = true;

    mockFetch((url, init) => {
      if (url.endsWith("/api/device/physical-ios/devices")) {
        const dev = iosDevice({ udid: "USB-AUTHED", name: "Authorized iPhone" });
        if (currentAllowControl === undefined) delete (dev as Record<string, unknown>).allow_control;
        else dev.allow_control = currentAllowControl;
        return Response.json({ devices: [dev] });
      }
      if (url.endsWith("/api/device/physical-ios/USB-AUTHED/pair-wifi") || url.endsWith("/api/device/adb/pair")) return Response.json({});
      if (url.endsWith("/api/device/physical-ios/USB-AUTHED/control-mode")) {
        const body = JSON.parse(String(init?.body)) as { allowControl: boolean };
        controlModeBodies.push(body);
        currentAllowControl = body.allowControl;
        return Response.json({});
      }
      return Response.json(sampleState({ agentAccessEnabled: true }));
    });

    const { rerender } = await mountModal();
    await vi.waitFor(() => expect(document.body.textContent).toContain("Authorized iPhone"));
    const saveWifi = findButton("Save Wi-Fi pairing")!;
    await clickEl(saveWifi);
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("currently enabled on this device");
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });

    await clickEl(findButton("Turn off device control"));
    await vi.waitFor(() => {
      expect(controlModeBodies).toEqual([{ allowControl: false }]);
      expect(document.body.textContent).toContain("Paired. Agent control is off.");
    });

    currentAllowControl = undefined;
    await clickEl(saveWifi);
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("Confirm agent control in Settings");
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });

    await rerender({ state: sampleState({ agentAccessEnabled: true }), initialTab: "android" });
    await clickEl(findTab("Android"));
    await act(async () => {
      setInputValue(inputByPlaceholder("192.168.1.42:37123"), "192.168.1.42:37123");
      setInputValue(inputByPlaceholder("123456"), "123456");
    });
    await clickEl(findButton("Pair device"));
    await vi.waitFor(() => {
      expect(document.body.textContent).toContain("Agent access is on");
      expect(document.body.textContent).not.toContain("Paired. Agent control is off.");
    });
  });
});

describe("DeviceAuthModal management", () => {
  it("preselects Wi-Fi paired devices, preserves USB pairing check, and toggles control both ways", async () => {
    let allowed = false;
    const changes: boolean[] = [];
    mockFetch((url, init) => {
      if (url.endsWith("/api/device/physical-ios/devices")) {
        return Response.json({
          devices: [
            iosDevice(),
            iosDevice({ udid: "WIFI-1", name: "Wi-Fi phone", transport: "wifi", paired_wifi: true, allow_control: allowed }),
          ],
        });
      }
      if (url.endsWith("/api/device/physical-ios/WIFI-1/control-mode")) {
        allowed = (JSON.parse(String(init?.body)) as { allowControl: boolean }).allowControl;
        changes.push(allowed);
        return Response.json({});
      }
      return undefined;
    });

    await mountModal({ initialDeviceId: "WIFI-1" });
    await vi.waitFor(() => expect(document.body.querySelector<HTMLSelectElement>("select")?.value).toBe("WIFI-1"));
    expect(document.body.textContent).toContain("Wi-Fi phone");
    expect(document.body.textContent).toContain("Connect your device using USB.");
    expect(findButton("Save Wi-Fi pairing")!.disabled).toBe(true);

    const control = () => [...document.body.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Control: "))!;
    expect(control().textContent).toContain("Control: Off");
    await clickEl(control());
    await vi.waitFor(() => expect(changes).toEqual([true]));
    await vi.waitFor(() => expect(control().textContent).toContain("Control: On"));
    await clickEl(control());
    await vi.waitFor(() => expect(changes).toEqual([true, false]));
  });

  it("confirms before disabling Wi-Fi pairing", async () => {
    const changes: unknown[] = [];
    mockFetch((url, init) => {
      if (url.endsWith("/api/device/physical-ios/devices")) return Response.json({ devices: [iosDevice({ paired_wifi: true })] });
      if (url.endsWith("/api/device/physical-ios/USB-1/pair-wifi")) {
        changes.push(JSON.parse(String(init?.body)));
        return Response.json({});
      }
      return undefined;
    });

    await mountModal();
    await vi.waitFor(() => expect(document.body.textContent).toContain("USB phone"));
    await clickEl(document.body.querySelector<HTMLElement>('[role="switch"]'));
    await clickEl(findButton("Save Wi-Fi pairing"));
    expect(changes).toEqual([]);
    expect(document.body.textContent).toContain("Turn off Wi-Fi pairing?");
    await clickEl(findButton("Confirm"));
    await vi.waitFor(() => expect(changes).toEqual([{ enabled: false }]));
  });

  it("names the usbmuxd step when this machine's discovery answers with it, and keeps the host's message otherwise (issue 5564)", async () => {
    let answer = () => usbmuxdError(true);
    mockFetch((url) => (url.endsWith("/api/device/physical-ios/devices") ? answer() : undefined));

    await mountModal();
    await vi.waitFor(() =>
      expect(document.body.textContent).toContain(
        "This machine can’t reach usbmuxd, the Linux service that finds iPhones and iPads connected by USB. Install usbmuxd, check that it’s running and that GOAT can use it, connect the iPhone or iPad by USB, then select Refresh.",
      ),
    );
    answer = () => usbmuxdError(false);
    await clickEl(findButton("Refresh"));
    await vi.waitFor(() => expect(document.body.textContent).toContain("Device service unavailable"));
    expect(document.body.textContent).not.toContain("usbmuxd");
  });

  it("drops the usbmuxd step once a later background scan reads the list (issue 5564)", async () => {
    let answer = () => usbmuxdError(true);
    mockFetch((url) => (url.endsWith("/api/device/physical-ios/devices") ? answer() : undefined));

    vi.useFakeTimers();
    await mountModal({}, async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(document.body.textContent).toContain("This machine can’t reach usbmuxd");
    answer = () => Response.json({ devices: [iosDevice({ name: "Work iPhone" })] });
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(document.body.textContent).toContain("Work iPhone");
    expect(document.body.textContent).not.toContain("usbmuxd");
  });

  it("refreshes periodically without overlap and stops on tab change or close", async () => {
    let calls = 0;
    mockFetch((url) => (url.endsWith("/api/device/physical-ios/devices") ? (calls++, Response.json({ devices: [] })) : undefined));

    vi.useFakeTimers();
    const { rerender } = await mountModal({}, async () => { await Promise.resolve(); });
    expect(calls).toBe(1);
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(calls).toBeGreaterThan(1);
    expect(calls).toBeLessThanOrEqual(7);

    await clickEl(findTab("Android"));
    const afterTab = calls;
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(calls).toBe(afterTab);

    await clickEl(findTab("iPhone · iPad"));
    expect(calls).toBe(afterTab + 1);

    await rerender({ open: false });
    const afterClose = calls;
    await act(async () => { await vi.advanceTimersByTimeAsync(30_000); });
    expect(calls).toBe(afterClose);
  });

  it("pauses the device scan while the window is hidden and scans once when it shows again (PR-059)", async () => {
    let calls = 0;
    const setVisibility = mockVisibility();
    mockFetch((url) => (url.endsWith("/api/device/physical-ios/devices") ? (calls++, Response.json({ devices: [] })) : undefined));

    vi.useFakeTimers();
    await mountModal({}, async () => { await Promise.resolve(); });
    expect(calls).toBe(1);
    await act(async () => setVisibility("hidden"));
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(calls).toBe(1);
    await act(async () => { setVisibility("visible"); await Promise.resolve(); });
    expect(calls).toBe(2);
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(calls).toBe(3);
  });

  it("scans again after a scan still running when the window shows again (PR-059 review)", async () => {
    let calls = 0;
    const pending: Array<() => void> = [];
    const setVisibility = mockVisibility();
    mockFetch(async (url) => {
      if (!url.endsWith("/api/device/physical-ios/devices")) return undefined;
      calls++;
      await new Promise<void>((resolve) => pending.push(resolve));
      return Response.json({ devices: [] });
    });

    await mountModal();
    await vi.waitFor(() => expect(calls).toBe(1));
    await act(async () => { setVisibility("hidden"); setVisibility("visible"); });
    expect(calls).toBe(1);
    await act(async () => pending.shift()?.());
    await vi.waitFor(() => expect(calls).toBe(2));
    await act(async () => pending.shift()?.());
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
    const baseProps = {
      deviceName: "Test phone", platform: "ios" as const, threadLabel: "thr_123", reason: "Face ID required",
      onResume: resume, onDismiss: dismiss, onTakeOver: takeover, onStop: stop,
    };

    act(() => root.render(<DeviceRuntimeAuthCard {...baseProps} transport="usb" canOperate={false} />));
    const dialog = container.querySelector('[role="dialog"]')!;
    expect(document.activeElement).toBe(dialog.querySelector("h3"));
    expect(dialog.getAttribute("aria-describedby")).toBeTruthy();
    expect(dialog.hasAttribute("aria-modal")).toBe(false);
    for (const text of ["Test phone", "USB", "Face ID required", "queued agent inputs"]) expect(dialog.textContent).toContain(text);
    expect(dialog.textContent).not.toContain("thr_123");
    expect(dialog.querySelector('button[aria-label="Close"]')).not.toBeNull();
    expect(findButton("Resume", container)?.disabled).toBe(true);

    act(() => document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(dismiss).toHaveBeenCalledOnce();
    expect(resume).not.toHaveBeenCalled();

    act(() => root.render(<DeviceRuntimeAuthCard {...baseProps} transport="wifi" canOperate />));
    for (const label of ["Resume", "Take over manually", "Stop (keep completed steps)"]) act(() => findButton(label, container)?.click());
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

    mockFetch((url) => {
      if (url.endsWith("/api/device/physical-ios/devices")) {
        listAttempt++;
        return Response.json({
          devices: listAttempt === 1 ? [] : [iosDevice({ name: "Work iPhone" }), iosDevice({ udid: "USB-2", name: "QA iPad" })],
        });
      }
      if (url.endsWith("/api/device/physical-ios/USB-2/pair-wifi")) {
        pairedUdids.push("USB-2");
        return new Response(JSON.stringify({ error: "Device must be unlocked before Wi-Fi pairing" }), { status: 409 });
      }
      if (url.endsWith("/api/device/adb/connect")) {
        return new Response(JSON.stringify({ error: "Connection refused by 192.168.1.42:40123" }), { status: 400 });
      }
      return undefined;
    });

    await mountModal({ onOpenChange: vi.fn() });
    await vi.waitFor(() => expect(document.body.querySelector('[role="dialog"]')).not.toBeNull());
    expect(listAttempt).toBe(1);
    expect(document.body.querySelector('a[href="https://trygoat.ai/phone/#ios-pairing"]')).not.toBeNull();

    const refreshBtn = findButton("Refresh")!;
    expect(refreshBtn).toBeDefined();
    await clickEl(refreshBtn);
    await vi.waitFor(() => expect(document.body.querySelector("select")).not.toBeNull());

    const select = document.body.querySelector<HTMLSelectElement>("select")!;
    expect([...select.options].map((o) => o.value)).toEqual(["USB-1", "USB-2"]);
    await act(async () => { select.value = "USB-2"; select.dispatchEvent(new Event("change", { bubbles: true })); });
    await clickEl(findButton("Save Wi-Fi pairing"));
    await vi.waitFor(() => {
      expect(pairedUdids).toEqual(["USB-2"]);
      expect(alertText()).toContain("Device must be unlocked before Wi-Fi pairing");
    });

    await clickEl(findTab("Android"));
    await act(async () => setInputValue(inputByPlaceholder("192.168.1.42:40123"), "192.168.1.42:40123"));
    await clickEl(findButton("Connect"));
    await vi.waitFor(() => expect(alertText()).toContain("Connection refused by 192.168.1.42:40123"));
  });
});

it("points the setup guide at the Korean page when the document language changes while the modal is open", async () => {
  mockFetch((url) => (url.endsWith("/api/device/physical-ios/devices") ? Response.json({ devices: [] }) : undefined));
  const previousLanguage = document.documentElement.lang;
  document.documentElement.lang = "en";
  try {
    await mountModal({ onOpenChange: vi.fn() });
    await vi.waitFor(() => expect(document.body.querySelector('a[href="https://trygoat.ai/phone/#ios-pairing"]')).not.toBeNull());
    await act(async () => { document.documentElement.lang = "ko"; });
    await vi.waitFor(() => expect(document.body.querySelector('a[href="https://trygoat.ai/ko/phone/#ios-pairing"]')).not.toBeNull());
  } finally {
    document.documentElement.lang = previousLanguage;
  }
});
