// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const appState = vi.hoisted(() => ({ active: true }));
vi.mock("../lib/appState", () => ({ useAppActive: () => appState.active }));

import { useNowMinuteMs } from "../lib/clock";
import { PaneVisibilityProvider } from "../lib/paneVisibility";
import { RelativeTime } from "./RelativeTime";

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  vi.setSystemTime(new Date("2026-01-01T00:00:00Z"));
  appState.active = true;
});
afterEach(() => {
  vi.useRealTimers();
});

it("stops a relative time in a hidden pane and shows the current text once on return", () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  let renders = 0;
  function Row() {
    renders += 1;
    return <RelativeTime timestamp="2026-01-01T00:00:00Z" />;
  }
  const row = <Row />;
  const render = (visible: boolean) =>
    act(() => root.render(<PaneVisibilityProvider visible={visible}>{row}</PaneVisibilityProvider>));
  render(true);
  expect(vi.getTimerCount()).toBe(1);
  expect(container.textContent).toBe("<1m");

  render(false);
  expect(vi.getTimerCount(), "no relative-time timer in a hidden pane").toBe(0);
  act(() => vi.advanceTimersByTime(3 * 60_000));
  expect(container.textContent, "a hidden pane keeps the text it had").toBe("<1m");

  render(true);
  expect(container.textContent).toBe("3m");
  expect(vi.getTimerCount()).toBe(1);
  expect(renders, "the row itself never re-renders; only the label does").toBe(1);
  act(() => root.unmount());
  expect(vi.getTimerCount()).toBe(0);
});

it("stops the shared minute clock for a hidden pane and catches up with one render on return", () => {
  const root = createRoot(document.createElement("div"));
  let renders = 0;
  let shown = 0;
  function Clock() {
    shown = useNowMinuteMs();
    renders += 1;
    return null;
  }
  const clock = <Clock />;
  const render = (visible: boolean) =>
    act(() => root.render(<PaneVisibilityProvider visible={visible}>{clock}</PaneVisibilityProvider>));
  const start = Date.parse("2026-01-01T00:00:00Z");
  render(true);
  expect(shown).toBe(start);
  expect(vi.getTimerCount()).toBe(1);

  render(false);
  expect(vi.getTimerCount(), "the minute timer stops with its only subscriber hidden").toBe(0);
  const hiddenRenders = renders;
  act(() => vi.advanceTimersByTime(4 * 60_000));
  expect(renders).toBe(hiddenRenders);

  render(true);
  expect(shown).toBe(start + 4 * 60_000);
  expect(renders, "one catch-up render").toBe(hiddenRenders + 1);
  expect(vi.getTimerCount()).toBe(1);

  appState.active = false;
  act(() => root.render(<PaneVisibilityProvider visible>{<Clock />}</PaneVisibilityProvider>));
  expect(vi.getTimerCount(), "and in the background").toBe(0);
  act(() => root.unmount());
});
