// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ComputerUseEmergencyStopCoordinator } from "./ComputerUseEmergencyStopCoordinator.tsx";

const s = vi.hoisted(() => ({ desktop: false, stop: vi.fn(), pause: vi.fn(), list: vi.fn(), toast: vi.fn(), devices: [] as Array<Record<string, unknown>>, sessions: [] as Array<Record<string, unknown>> }));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ desktopActive: s.desktop, client: { stopComputerUse: s.stop } }) }));
vi.mock("../../state/device.ts", () => ({ useDeviceState: () => ({ state: { hostStatus: "ready", devices: s.devices, sessions: s.sessions } }), devicePhysicalPause: s.pause, devicePhysicalList: s.list, readDevicePhysicalMeta: (device: any) => ({ allowControl: device.allowControl ?? null, paused: device.paused ?? null }) }));
vi.mock("../../../components/ui/toast.tsx", () => ({ toastManager: { add: s.toast } }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
const session = { threadId: "t", hostId: "local", deviceId: "phone", platform: "ios" };
const device = { hostId: "local", id: "phone", platform: "ios", physical: true, allowControl: true, paused: false };
const escape = async () => act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); });
afterEach(() => { act(() => root.render(null)); s.desktop = false; s.devices = []; s.sessions = []; vi.resetAllMocks(); });
it("pauses a controlled physical iOS session on Escape", async () => {
  s.sessions = [session]; s.devices = [device]; s.pause.mockResolvedValue({ ok: true });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await escape();
  expect(s.pause).toHaveBeenCalledWith({ udid: "phone" }, expect.anything());
});
it("arms while device summaries are loading", async () => {
  s.sessions = [session]; s.list.mockResolvedValue([{ udid: "phone", allowControl: true, paused: false }]); s.pause.mockResolvedValue({ ok: true });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await escape();
  expect(s.pause).toHaveBeenCalledWith({ udid: "phone" }, expect.anything());
});
it("does not pause a device whose control permission is off", async () => {
  s.sessions = [session]; s.devices = [{ ...device, allowControl: false }];
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await escape();
  expect(s.pause).not.toHaveBeenCalled();
});
it.each(["reject", "failure"])("reports physical pause %s", async (mode) => {
  s.sessions = [session]; s.devices = [device];
  if (mode === "reject") s.pause.mockRejectedValue(new Error("failed")); else s.pause.mockResolvedValue({ ok: false });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await escape();
  expect(s.toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
});
it.each(["reject", "failure"])("reports desktop stop %s", async (mode) => {
  s.desktop = true;
  if (mode === "reject") s.stop.mockRejectedValue(new Error("failed")); else s.stop.mockResolvedValue({ ok: false });
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await escape();
  expect(s.toast).toHaveBeenCalledWith(expect.objectContaining({ type: "error" }));
});

it("never pauses a simulator when summaries have not loaded", async () => {
  s.sessions = [session]; s.list.mockResolvedValue([]);
  await act(async () => root.render(<ComputerUseEmergencyStopCoordinator />)); await escape();
  expect(s.pause).not.toHaveBeenCalled();
});
