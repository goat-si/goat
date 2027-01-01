// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { ComputerUseEmergencyStopCoordinator } from "./ComputerUseEmergencyStopCoordinator.tsx";

beforeAll(() => ComputerUseEmergencyStopCoordinator.preload());

const s = vi.hoisted(() => ({ desktop: false, browser: false, stop: vi.fn(), pause: vi.fn(), devicePause: vi.fn(), list: vi.fn(), toast: vi.fn(), devices: [] as Array<Record<string, unknown>>, sessions: [] as Array<Record<string, unknown>> }));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ desktopActive: s.desktop, browserActive: s.browser, client: { stopComputerUse: s.stop } }) }));
vi.mock("../state/device.ts", () => ({ useDeviceState: () => ({ state: { hostStatus: "ready", devices: s.devices, sessions: s.sessions } }), devicePhysicalPause: s.pause, devicePause: s.devicePause, devicePhysicalList: s.list, readDevicePhysicalMeta: (device: any) => ({ allowControl: device.allowControl ?? null, paused: device.paused ?? null }) }));
vi.mock("../components/ui/toast.tsx", () => ({ toastManager: { add: s.toast } }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
const session = { threadId: "t", hostId: "local", deviceId: "phone", platform: "ios" };
const device = { hostId: "local", id: "phone", platform: "ios", physical: true, allowControl: true, paused: false };
const bareEscape = async () => act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
const panicChord = async () => act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", metaKey: true, shiftKey: true, bubbles: true, cancelable: true })); });
afterEach(() => { act(() => root.render(null)); s.desktop = false; s.browser = false; s.devices = []; s.sessions = []; vi.resetAllMocks(); });
it("ignores bare Escape and pauses a controlled physical iOS session on panic chord", async () => {
  s.sessions = [session]; s.devices = [device]; s.pause.mockResolvedValue({ ok: true });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />));
  await bareEscape();
  expect(s.pause).not.toHaveBeenCalled();
  await panicChord();
  expect(s.pause).toHaveBeenCalledWith({ udid: "phone" }, expect.anything());
});
it("arms while device summaries are loading", async () => {
  s.sessions = [session]; s.list.mockResolvedValue([{ udid: "phone", allowControl: true, paused: false }]); s.pause.mockResolvedValue({ ok: true });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await panicChord();
  expect(s.pause).toHaveBeenCalledWith({ udid: "phone" }, expect.anything());
});
it("does not pause a device whose control permission is off", async () => {
  s.sessions = [session]; s.devices = [{ ...device, allowControl: false }];
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await panicChord();
  expect(s.pause).not.toHaveBeenCalled();
});
it.each(["reject", "failure"])("reports physical pause %s", async (mode) => {
  s.sessions = [session]; s.devices = [device];
  if (mode === "reject") s.pause.mockRejectedValue(new Error("failed")); else s.pause.mockResolvedValue({ ok: false });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await panicChord();
  expect(s.toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
});
it.each(["reject", "failure"])("reports desktop stop %s", async (mode) => {
  s.desktop = true;
  if (mode === "reject") s.stop.mockRejectedValue(new Error("failed")); else s.stop.mockResolvedValue({ ok: false });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />));
  await bareEscape();
  expect(s.stop).not.toHaveBeenCalled();
  await panicChord();
  expect(s.toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
});

it("never pauses a simulator when summaries have not loaded", async () => {
  s.sessions = [session]; s.list.mockResolvedValue([]);
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await panicChord();
  expect(s.pause).not.toHaveBeenCalled();
});

it("pauses active iOS simulator, Android emulator, and physical Android sessions on panic chord", async () => {
  const simSession = { threadId: "t1", hostId: "local", deviceId: "SIM-IOS-1", platform: "ios" };
  const emuSession = { threadId: "t2", hostId: "local", deviceId: "emulator-5554", platform: "android" };
  const androidPhysSession = { threadId: "t3", hostId: "local", deviceId: "R5CT1234", platform: "android" };
  const alreadyPausedSim = { threadId: "t4", hostId: "local", deviceId: "SIM-PAUSED", platform: "ios" };
  s.sessions = [simSession, emuSession, androidPhysSession, alreadyPausedSim];
  s.devices = [
    { hostId: "local", id: "SIM-IOS-1", platform: "ios", physical: false, paused: false },
    { hostId: "local", id: "emulator-5554", platform: "android", physical: false },
    { hostId: "local", id: "R5CT1234", platform: "android", physical: true, paused: false },
    { hostId: "local", id: "SIM-PAUSED", platform: "ios", physical: false, paused: true },
  ];
  s.devicePause.mockResolvedValue({ ok: true });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />));
  await bareEscape();
  expect(s.devicePause).not.toHaveBeenCalled();
  await panicChord();
  expect(s.pause).not.toHaveBeenCalled();
  expect(s.devicePause).toHaveBeenCalledTimes(3);
  expect(s.devicePause).toHaveBeenCalledWith({ deviceId: "SIM-IOS-1", hostId: "local" }, expect.anything());
  expect(s.devicePause).toHaveBeenCalledWith({ deviceId: "emulator-5554", hostId: "local" }, expect.anything());
  expect(s.devicePause).toHaveBeenCalledWith({ deviceId: "R5CT1234", hostId: "local" }, expect.anything());
});

it.each(["reject", "failure"])("reports generic device pause %s", async (mode) => {
  s.sessions = [{ threadId: "t1", hostId: "local", deviceId: "SIM-IOS-1", platform: "ios" }];
  s.devices = [{ hostId: "local", id: "SIM-IOS-1", platform: "ios", physical: false, paused: false }];
  if (mode === "reject") s.devicePause.mockRejectedValue(new Error("failed")); else s.devicePause.mockResolvedValue({ ok: false });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />));
  await panicChord();
  expect(s.toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
});

it("stops a browser-only agent session on the panic chord", async () => {
  s.browser = true; s.stop.mockResolvedValue({ ok: true });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />));
  await bareEscape();
  expect(s.stop).not.toHaveBeenCalled();
  await panicChord();
  expect(s.stop).toHaveBeenCalledTimes(1);
  expect(s.stop).toHaveBeenCalledWith("Stopped computer use");
});

it("stays disarmed with no desktop, browser or device session", async () => {
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />));
  await panicChord();
  expect(s.stop).not.toHaveBeenCalled();
  expect(s.devicePause).not.toHaveBeenCalled();
});
