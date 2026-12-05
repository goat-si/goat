// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { MachineConnection } from "./MachineConnection.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const machine = { machine: { nodeId: "remote", name: "Remote" }, state: "offline", enabled: true, link: { phase: "reconnecting", reason: "timeout", retryAt: 1700000000000 } } as const;
it("sends exact controls while retaining authoritative state and clears recovery detail", async () => {
  const send = vi.fn().mockResolvedValue({ ok: true });
  const el = document.createElement("div"); const root = createRoot(el);
  await act(async () => root.render(<MachineConnection status={machine} live send={send} />));
  expect(el.textContent).toContain("Reconnecting");
  await act(async () => (el.querySelector('[role="switch"]') as HTMLButtonElement).click());
  expect(send).toHaveBeenCalledWith({ type: "set_machine_enabled", machine: machine.machine, enabled: false });
  expect(el.querySelector('[role="switch"]')?.getAttribute("aria-checked")).toBe("true");
  await act(async () => (el.querySelector('[data-machine-retry]') as HTMLButtonElement).click());
  expect(send).toHaveBeenCalledWith({ type: "retry_machine", machine: machine.machine });
  await act(async () => root.render(<MachineConnection status={{ ...machine, state: "online", link: { phase: "connected" } }} live send={send} />));
  expect(el.textContent).not.toContain("Reconnecting");
  expect(el.querySelector('[data-machine-retry]')).toBeNull();
  act(() => root.unmount());
});
