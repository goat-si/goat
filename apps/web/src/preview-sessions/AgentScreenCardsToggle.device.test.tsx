// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
const s = vi.hoisted(() => ({
  cards: [] as Array<Record<string, unknown>>,
  sessions: [] as Array<Record<string, unknown>>,
  devices: [] as Array<Record<string, unknown>>,
  hostStatuses: {} as Record<string, unknown>,
  pausePhysicalIos: vi.fn().mockResolvedValue({ ok: true }),
  pauseDevice: vi.fn().mockResolvedValue({ ok: true }),
}));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ cards: s.cards, desktopActive: false, stopped: false, client: null }) }));
vi.mock("../state/device.ts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../state/device.ts")>();
  return {
    ...actual,
    useDeviceState: () => ({ state: { hostStatus: "ready", hostStatuses: s.hostStatuses, sessions: s.sessions, devices: s.devices } }),
    devicePhysicalPause: s.pausePhysicalIos,
    devicePause: s.pauseDevice,
  };
});
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
afterEach(() => {
  act(() => root.render(null));
  s.cards = [];
  s.sessions = [];
  s.devices = [];
  s.hostStatuses = {};
  s.pausePhysicalIos.mockClear();
  s.pauseDevice.mockClear();
});
it("shows toggle and stop-all for an active phone-only thread, and hides stop-all when paused", async () => {
  s.devices = [{ hostId: "local", id: "phone", platform: "ios", physical: true, paused: false }];
  s.sessions = [{ threadId: "one", hostId: "local", deviceId: "phone", platform: "ios" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-toggle]")).not.toBeNull();
  const stopBtn = host.querySelector<HTMLButtonElement>("[data-agent-screen-stop-all]");
  expect(stopBtn).not.toBeNull();
  await act(async () => stopBtn!.click());
  expect(s.pausePhysicalIos).toHaveBeenCalledWith({ udid: "phone" }, expect.anything());

  s.devices = [{ hostId: "local", id: "phone", platform: "ios", physical: true, paused: true }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).toBeNull();
  expect(host.querySelector("[data-agent-screen-toggle]")).not.toBeNull();
});
it("keeps the same control mounted between cells of an active run", async () => {
  s.cards = [{ id: "one", threadId: "one", kind: "desktop", status: "working", keepLive: true, activeRunId: "run" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  const bar = host.querySelector("[data-agent-screen-controls]");
  s.cards = [{ ...s.cards[0], status: "stopped" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-controls]")).toBe(bar);
  expect(host.querySelector("[data-agent-screen-toggle]")).not.toBeNull();
});

it("keeps the stop control visible between active-run browser cells", async () => {
  s.cards = [{ id: "one", threadId: "one", kind: "browser", status: "working", keepLive: true, runId: "run" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  const button = host.querySelector("[data-agent-screen-stop-all]");
  expect(button).not.toBeNull();
  s.cards = [{ ...s.cards[0], status: "stopped" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).toBe(button);
});

it("keeps the desktop stop control visible between active-run cells", async () => {
  s.cards = [{ id: "one", threadId: "one", kind: "desktop", status: "working", keepLive: true, runId: "run" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).not.toBeNull();
  s.cards = [{ ...s.cards[0], status: "stopped" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).not.toBeNull();
});

it("offers no stop for a device its host no longer has, and keeps it while the host cannot tell", async () => {
  s.sessions = [{ threadId: "one", hostId: "local", deviceId: "phone", platform: "ios" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).toBeNull();
  s.hostStatuses = { local: { status: "ready", incompletePlatforms: ["ios"] } };
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
  expect(host.querySelector("[data-agent-screen-stop-all]")).not.toBeNull();
});
