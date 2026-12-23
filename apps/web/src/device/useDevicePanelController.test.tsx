// @vitest-environment jsdom
// "Remove from thread" ends the thread's device session and leaves the device running. Closing the panel only hides it,
// and Power off stays its own action.
import { act, type ComponentProps } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceHostId, DeviceId, EnvironmentId, ThreadId, type DeviceServiceState } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { DeviceControlsRail } from "../components/device/DeviceControlsRail";
import { selectThreadRightPanelState, useRightPanelStore, type RightPanelSurface } from "../rightPanelStore";
import { AppAtomRegistryProvider } from "../rpc/atomRegistry";
import { resetDeviceStateStoreForTests } from "../state/device";
import { useDevicePanelController } from "./useDevicePanelController";

const mock = vi.hoisted(() => ({ state: null as unknown }));
vi.mock("~/state/session", async (original) => ({ ...(await original<typeof import("../state/session")>()), useEnvironmentScope: () => true }));
vi.mock("~/state/device", async (original) => {
  const actual = await original<typeof import("../state/device")>();
  return { ...actual, useDeviceState: () => ({ state: mock.state, loaded: true, error: null, refresh: vi.fn() }), useThreadDeviceProjectId: () => undefined };
});

const env = EnvironmentId.make("goat2-local");
const hostId = DeviceHostId.make("local");
const deviceId = DeviceId.make("SIM-1");
const threadId = ThreadId.make("t-device");
const threadRef = scopeThreadRef(env, threadId);

function state(physical: boolean): DeviceServiceState {
  return {
    hosts: [], hostStatus: "ready", hostStatuses: { [hostId]: { status: "ready" } },
    devices: [{ hostId, id: deviceId, platform: "ios", name: "iPhone 18 Pro", version: "27", booted: true, physical } as DeviceServiceState["devices"][number]],
    sessions: [{ threadId, hostId, deviceId, platform: "ios", openedAt: "2026-01-01T00:00:00Z" }],
    onboardingCompleted: true, agentAccessEnabled: false, hubBasePath: "/api/device-hub", revision: 1,
  };
}

const container = document.createElement("div");
let root: ReturnType<typeof createRoot>;
const originalFetch = globalThis.fetch;
let controller: ReturnType<typeof useDevicePanelController>;
function Probe({ surface }: { readonly surface: Extract<RightPanelSurface, { kind: "device" }> }) {
  controller = useDevicePanelController({ threadRef, surface, visible: true });
  return <p>{controller.operationError}</p>;
}

async function mount(physical: boolean, respond: () => Response) {
  mock.state = state(physical);
  const closes: unknown[] = [];
  globalThis.fetch = vi.fn(async (url, init?: RequestInit) => {
    if (!String(url).endsWith("/api/device/close")) return Response.json(mock.state);
    closes.push(JSON.parse(String(init?.body)));
    return respond();
  }) as typeof fetch;
  useRightPanelStore.getState().openDevice(threadRef, { hostId, deviceId, platform: "ios", name: "iPhone 18 Pro" });
  const surface = panel().find((item): item is Extract<RightPanelSurface, { kind: "device" }> => item.kind === "device")!;
  await act(async () => root.render(<AppAtomRegistryProvider><Probe surface={surface} /></AppAtomRegistryProvider>));
  return closes;
}
const panel = () => selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, threadRef).surfaces;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "test-token" };
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  document.body.innerHTML = "";
  globalThis.fetch = originalFetch;
  delete window.goat2Host;
  resetDeviceStateStoreForTests();
  useRightPanelStore.setState({ byThreadKey: {}, closeRevisionByThreadKey: {} });
});

describe("removing a device from its thread", () => {
  it.each([["virtual", false], ["physical", true]] as const)("ends the session of a %s device without a shutdown, then closes the panel", async (_name, physical) => {
    const closes = await mount(physical, () => Response.json({}));
    await act(async () => controller.removeFromThread());
    await vi.waitFor(() => expect(panel()).toEqual([]));
    expect(closes).toEqual([{ threadId: "t-device", hostId: "local", deviceId: "SIM-1", shutdown: false }]);
  });

  it("keeps the panel and says why when the host refuses", async () => {
    await mount(false, () => Response.json({ ok: false, code: "unavailable", message: "Device host is restarting" }, { status: 503 }));
    await act(async () => controller.removeFromThread());
    await vi.waitFor(() => expect(container.textContent).toContain("Device host is restarting"));
    expect(panel()).toHaveLength(1);
  });

  it("closing the panel still ends nothing, and Power off still shuts a virtual device down", async () => {
    const closes = await mount(false, () => Response.json({}));
    await act(async () => controller.closeActive(false));
    expect(closes).toEqual([]);
    await act(async () => controller.closeActive(true));
    await vi.waitFor(() => expect(closes).toEqual([expect.objectContaining({ shutdown: true })]));
  });

  it.each([["virtual", false], ["physical", true]] as const)("offers it in the menu of a %s device, apart from Power off", async (_name, physical) => {
    const onRemoveFromThread = vi.fn();
    const onPowerOff = vi.fn();
    const props = {
      platform: "ios", physical, hostKind: "local", handle: null, screenshotPending: false, toolsOpen: false,
      controls: { detail: null, pending: false, error: null, foregroundApp: null, disabled: false, act: vi.fn() },
      view: { phone: false, streaming: true, phoneUnavailableReason: null, showPhone: vi.fn(), showFlat: vi.fn(), resetView: vi.fn(), keyboard: null },
      onScreenshot: vi.fn(), onTools: vi.fn(), onClose: vi.fn(), onPowerOff, onRemoveFromThread,
    } as unknown as ComponentProps<typeof DeviceControlsRail>;
    await act(async () => root.render(<DeviceControlsRail {...props} />));
    await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="More device actions"]')!.click());
    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => el.textContent?.trim() === "Remove from thread");
    expect(item).toBeDefined();
    await act(async () => item!.click());
    expect(onRemoveFromThread).toHaveBeenCalledTimes(1);
    expect(onPowerOff).not.toHaveBeenCalled();
  });
});
