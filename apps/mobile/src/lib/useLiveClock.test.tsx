// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

const appState = vi.hoisted(() => ({ active: true }));
vi.mock("./appState", () => ({ useAppActive: () => appState.active }));

import { PaneVisibilityProvider } from "./paneVisibility";
import { useLiveClock } from "./useLiveClock";

let reads = 0;
const read = () => {
  reads += 1;
  return Date.now();
};
let shown = 0;
function Clock(props: { readonly live: boolean }) {
  [shown] = useLiveClock(props.live, read);
  return null;
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  vi.setSystemTime(0);
  reads = 0;
  appState.active = true;
});
afterEach(() => {
  vi.useRealTimers();
});

it("keeps no interval while hidden or backgrounded and reads the time once on return", () => {
  const root = createRoot(document.createElement("div"));
  act(() => root.render(<Clock live />));
  expect(vi.getTimerCount()).toBe(1);
  act(() => vi.advanceTimersByTime(60_000));
  expect(shown).toBe(60_000);

  act(() => root.render(<Clock live={false} />));
  expect(vi.getTimerCount(), "intervals while not live").toBe(0);
  const readsWhileHidden = reads;
  act(() => vi.advanceTimersByTime(10 * 60_000));
  expect(reads).toBe(readsWhileHidden);
  expect(shown).toBe(60_000);

  act(() => root.render(<Clock live />));
  expect(shown).toBe(11 * 60_000);
  expect(vi.getTimerCount()).toBe(1);
  act(() => root.unmount());
  expect(vi.getTimerCount()).toBe(0);
});

it("pauses while the app is not active even when the caller still asks for a live clock", () => {
  const root = createRoot(document.createElement("div"));
  const clock = <Clock live />;
  act(() => root.render(clock));
  expect(vi.getTimerCount()).toBe(1);

  appState.active = false;
  act(() => root.render(<Clock live />));
  expect(vi.getTimerCount(), "no interval in the background").toBe(0);
  const readsInBackground = reads;
  act(() => vi.advanceTimersByTime(30 * 60_000));
  expect(reads, "no reads in the background").toBe(readsInBackground);

  appState.active = true;
  act(() => root.render(<Clock live />));
  expect(reads, "one catch-up read on return").toBe(readsInBackground + 1);
  expect(shown).toBe(30 * 60_000);
  expect(vi.getTimerCount()).toBe(1);
  act(() => root.unmount());
});

it("pauses while its workspace pane is hidden and reads once when the pane shows again", () => {
  const root = createRoot(document.createElement("div"));
  const clock = <Clock live />;
  const render = (visible: boolean) =>
    act(() => root.render(<PaneVisibilityProvider visible={visible}>{clock}</PaneVisibilityProvider>));
  render(true);
  expect(vi.getTimerCount()).toBe(1);

  render(false);
  expect(vi.getTimerCount(), "no interval in a hidden pane").toBe(0);
  const readsWhileHidden = reads;
  act(() => vi.advanceTimersByTime(5 * 60_000));
  expect(reads).toBe(readsWhileHidden);
  expect(shown).toBe(0);

  render(true);
  expect(reads, "one catch-up read when shown").toBe(readsWhileHidden + 1);
  expect(shown).toBe(5 * 60_000);
  expect(vi.getTimerCount()).toBe(1);
  act(() => root.unmount());
  expect(vi.getTimerCount()).toBe(0);
});
