// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

const toasts = vi.hoisted(() => ({ add: vi.fn(), close: vi.fn() }));
vi.mock("../components/ui/toast", () => ({ toastManager: toasts }));
import { deferredSurface } from "../deferredSurface.ts";
import { ApprovalLoadFailed } from "./ApprovalLoadFailed.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("brings a waiting request's dock back when the failure toast is closed or times out", async () => {
  const load = vi.fn<() => Promise<() => string>>().mockRejectedValueOnce(new Error("offline")).mockResolvedValue(() => "dock");
  const Dock = deferredSurface<object>(load, { failed: ApprovalLoadFailed });
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(createElement(Dock)));
  expect(toasts.add).toHaveBeenCalledTimes(1);
  expect(container.textContent).toBe("");
  await act(async () => toasts.add.mock.calls[0]![0].onClose());
  expect(load).toHaveBeenCalledTimes(2);
  expect(container.textContent).toBe("dock");
  await act(async () => root.unmount());
});
