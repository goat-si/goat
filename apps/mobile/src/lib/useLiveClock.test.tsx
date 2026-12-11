// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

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
