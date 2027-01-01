// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { Goat2DesktopBridge } from "../desktop/useDesktopBridges.ts";
import { DeviceSystemCoordinator } from "./DeviceSystemCoordinator.tsx";

beforeAll(() => DeviceSystemCoordinator.preload());

const deviceMocks = vi.hoisted(() => ({
  state: { hostStatus: "disabled", hosts: [] as Array<{ id: string; kind: string }>, devices: [] as Array<{ hostId: string; id: string; physical: boolean }>, sessions: [] as Array<{ hostId: string; deviceId: string }> },
  list: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("../state/device.ts", () => ({
  useDeviceState: () => ({ state: deviceMocks.state, loaded: true }),
  usePassiveDeviceState: () => ({ state: deviceMocks.state, loaded: true }),
  deviceList: deviceMocks.list,
}));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let unmount: (() => void) | null = null;
afterEach(() => {
  unmount?.(); unmount = null;
  deviceMocks.state = { hostStatus: "disabled", hosts: [], devices: [], sessions: [] };
  deviceMocks.list.mockClear();
  delete (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop;
});
function mountHook(_props: unknown) {
  const root = createRoot(document.createElement("div"));
  act(() => root.render(createElement(DeviceSystemCoordinator)));
  unmount = () => act(() => root.unmount());
  return { rerender(_next: unknown) { act(() => root.render(createElement(DeviceSystemCoordinator))); }, unmount() { unmount?.(); unmount = null; } };
}
describe("DeviceSystemCoordinator", () => {
  it("refreshes enabled devices on resume and unlock from the desktop bridge", () => {
    let wake!: (event: { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null }) => void;
    const unsubscribe = vi.fn();
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { onSystemWake: (listener) => { wake = listener; return unsubscribe; } };
    const mounted = mountHook({ cards: {}, rows: [], activeThreadId: null, setUi: vi.fn() });
    expect(wake).toBeTypeOf("function");
    act(() => wake({ reason: "resume", asleepMs: 100 }));
    expect(deviceMocks.list).not.toHaveBeenCalled();
    deviceMocks.state = { ...deviceMocks.state, hostStatus: "ready" };
    mounted.rerender({ cards: {}, rows: [], activeThreadId: null, setUi: vi.fn() });
    act(() => wake({ reason: "suspend", asleepMs: null }));
    expect(deviceMocks.list).not.toHaveBeenCalled();
    act(() => wake({ reason: "resume", asleepMs: 100 }));
    act(() => wake({ reason: "unlock-screen", asleepMs: null }));
    expect(deviceMocks.list).toHaveBeenCalledTimes(2);
    mounted.unmount();
    expect(unsubscribe).toHaveBeenCalledOnce();
  });

  it("holds sleep for local physical sessions until the last closes", () => {
    const setPowerSaveBlock = vi.fn().mockResolvedValue(undefined);
    (window as { goat2Desktop?: Goat2DesktopBridge }).goat2Desktop = { setPowerSaveBlock };
    const props = { cards: {}, rows: [], activeThreadId: null, setUi: vi.fn() };
    deviceMocks.state = { hostStatus: "ready", hosts: [{ id: "local", kind: "local" }, { id: "remote", kind: "ssh" }], devices: [{ hostId: "local", id: "phone", physical: true }, { hostId: "local", id: "sim", physical: false }, { hostId: "remote", id: "phone", physical: true }], sessions: [{ hostId: "remote", deviceId: "phone" }, { hostId: "local", deviceId: "sim" }] };
    const mounted = mountHook(props);
    expect(setPowerSaveBlock).not.toHaveBeenCalled();
    deviceMocks.state = { ...deviceMocks.state, sessions: [...deviceMocks.state.sessions, { hostId: "local", deviceId: "phone" }, { hostId: "local", deviceId: "phone" }] };
    mounted.rerender(props);
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith("goat2:open-local-physical-devices", "prevent-app-suspension");
    deviceMocks.state = { ...deviceMocks.state, sessions: deviceMocks.state.sessions.slice(0, 3) };
    mounted.rerender(props);
    expect(setPowerSaveBlock).toHaveBeenCalledTimes(1);
    deviceMocks.state = { ...deviceMocks.state, sessions: deviceMocks.state.sessions.slice(0, 2) };
    mounted.rerender(props);
    expect(setPowerSaveBlock).toHaveBeenLastCalledWith("goat2:open-local-physical-devices", null);
  });

 });
