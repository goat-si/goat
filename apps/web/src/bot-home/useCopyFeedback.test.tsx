// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useCopyFeedback } from "./useCopyFeedback.ts";

let root: Root | undefined;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
});

function unmount() {
  act(() => root?.unmount());
  root = undefined;
}

afterEach(() => {
  unmount();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function mountCopy(write: () => Promise<void>) {
  function Copy() {
    const feedback = useCopyFeedback();
    return <button onClick={() => feedback.run(write)}>{feedback.state}</button>;
  }
  const container = document.createElement("div");
  const mounted = createRoot(container);
  root = mounted;
  act(() => mounted.render(<StrictMode><Copy /></StrictMode>));
  const button = container.querySelector("button");
  if (!button) throw new Error("Missing copy button");
  return button;
}

it("cancels the feedback reset when the message leaves the chat", async () => {
  const button = mountCopy(async () => {});
  await act(async () => button.click());
  expect(button.textContent).toBe("copied");
  expect(vi.getTimerCount()).toBe(1);
  unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it("does not start feedback after an unmounted copy finishes", async () => {
  const pending = Promise.withResolvers<void>();
  const button = mountCopy(() => pending.promise);
  act(() => button.click());
  unmount();
  await act(async () => pending.resolve());
  expect(vi.getTimerCount()).toBe(0);
});

it("keeps only the latest copy result and clears it after the feedback interval", async () => {
  const first = Promise.withResolvers<void>();
  const write = vi.fn<() => Promise<void>>().mockReturnValueOnce(first.promise).mockResolvedValue(undefined);
  const button = mountCopy(write);
  act(() => button.click());
  await act(async () => button.click());
  await act(async () => first.reject(new Error("Earlier clipboard request failed")));
  expect(button.textContent).toBe("copied");
  act(() => vi.advanceTimersByTime(1_500));
  expect(button.textContent).toBe("idle");
  expect(vi.getTimerCount()).toBe(0);
});

it("restarts the interval after a retry without hiding a clipboard error", async () => {
  const write = vi.fn<() => Promise<void>>().mockImplementationOnce(() => {
    throw new Error("Clipboard blocked");
  }).mockResolvedValue(undefined);
  const button = mountCopy(write);
  act(() => button.click());
  expect(button.textContent).toBe("failed");
  act(() => vi.advanceTimersByTime(1_000));
  await act(async () => button.click());
  expect(vi.getTimerCount()).toBe(1);
  act(() => vi.advanceTimersByTime(500));
  expect(button.textContent).toBe("copied");
  act(() => vi.advanceTimersByTime(1_000));
  expect(button.textContent).toBe("idle");
});
