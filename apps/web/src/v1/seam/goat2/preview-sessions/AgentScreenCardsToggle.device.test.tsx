// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AgentScreenCardsToggle } from "./AgentScreenCardsToggle.tsx";
const s = vi.hoisted(() => ({ cards: [] as Array<Record<string, unknown>>, sessions: [] as Array<Record<string, unknown>> }));
vi.mock("./useComputerUseSessions.ts", () => ({ useComputerUseSessions: () => ({ cards: s.cards, desktopActive: false, stopped: false, client: null }) }));
vi.mock("../../state/device.ts", () => ({ useDeviceState: () => ({ state: { hostStatus: "ready", sessions: s.sessions, devices: [] } }) }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const host = document.createElement("div"); document.body.append(host); const root = createRoot(host);
afterEach(() => { act(() => root.render(null)); s.cards = []; s.sessions = []; });
it("shows a toggle for a phone-only thread", async () => {
  s.sessions = [{ threadId: "one", hostId: "local", deviceId: "phone", platform: "ios" }];
  await act(async () => root.render(<AgentScreenCardsToggle threadId="one" />));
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
