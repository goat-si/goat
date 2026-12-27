// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ToastProvider } from "../components/ui/toast";
import { deferredSurface } from "../deferredSurface.ts";
import { ApprovalLoadFailed } from "./ApprovalLoadFailed.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const TOAST_MS = 5_000;
let container: HTMLElement;
let unmount: () => void;
const load = vi.fn<() => Promise<() => string>>();
const wait = (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const failures = () => document.querySelectorAll('[data-slot="toast-close"]').length;

beforeEach(async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  load.mockReset().mockRejectedValueOnce(new Error("offline")).mockRejectedValueOnce(new Error("offline")).mockResolvedValue(() => "dock");
  const Dock = deferredSurface<object>(load, { failed: ApprovalLoadFailed });
  container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  unmount = () => { act(() => root.unmount()); container.remove(); };
  await act(async () => root.render(
    <ToastProvider timeout={TOAST_MS} activeThreadRef={null} watchPlacement={() => () => {}}><p id="dock">{createElement(Dock)}</p></ToastProvider>,
  ));
  await wait(0);
});
afterEach(() => {
  unmount();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("fetches a waiting request's dock again each time the failure toast runs out, and no sooner", async () => {
  expect(failures()).toBe(1);
  await wait(TOAST_MS - 100);
  expect(load).toHaveBeenCalledTimes(1);
  await wait(200);
  expect(load).toHaveBeenCalledTimes(2);
  expect(container.querySelector("#dock")!.textContent).toBe("");
  await wait(TOAST_MS + 100);
  expect(load).toHaveBeenCalledTimes(3);
  expect(container.querySelector("#dock")!.textContent).toBe("dock");
});

it("fetches it again when the person closes the toast", async () => {
  await act(async () => document.querySelector<HTMLElement>('[data-slot="toast-close"]')!.click());
  await wait(0);
  expect(load).toHaveBeenCalledTimes(2);
});
