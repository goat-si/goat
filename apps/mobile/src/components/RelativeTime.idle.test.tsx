// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const state = vi.hoisted(() => ({ active: true }));
vi.mock("../lib/appState", () => ({ useAppActive: () => state.active }));
import { RelativeTime } from "./RelativeTime";

afterEach(() => {
  vi.useRealTimers();
  state.active = true;
});

it("stops the relative clock in the background and refreshes on return", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = () => root.render(<RelativeTime timestamp="2026-01-01T00:00:00Z" />);
  await act(async () => render());
  expect(vi.getTimerCount()).toBe(1);
  state.active = false;
  await act(async () => render());
  expect(vi.getTimerCount()).toBe(0);
  await act(async () => vi.advanceTimersByTime(120_000));
  state.active = true;
  await act(async () => render());
  expect(container.textContent).toBe("2m");
  expect(vi.getTimerCount()).toBe(1);
  await act(async () => root.unmount());
});
