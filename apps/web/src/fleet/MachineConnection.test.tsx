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
it("keeps host state after refusal and hides retry when disabled or stale", async () => {
  const send = vi.fn().mockResolvedValue({ type: "command_result", reqId: "r", ok: false, error: { message: "Refused by host" } });
  const el = document.createElement("div"); const root = createRoot(el);
  await act(async () => root.render(<MachineConnection status={machine} live send={send} />));
  await act(async () => (el.querySelector('[role="switch"]') as HTMLButtonElement).click());
  expect(el.querySelector('[role="alert"]')?.textContent).toContain("Refused by host");
  expect(el.querySelector('[role="switch"]')?.getAttribute("aria-checked")).toBe("true");
  expect((el.querySelector('[role="switch"]') as HTMLButtonElement).disabled).toBe(false);
  await act(async () => root.render(<MachineConnection status={{ ...machine, enabled: false }} live send={send} />));
  expect(el.querySelector('[data-machine-retry]')).toBeNull();
  await act(async () => root.render(<MachineConnection status={machine} live={false} send={send} />));
  expect(el.querySelector('[role="switch"]')).toBeNull();
  act(() => root.unmount());
});
it("suppresses duplicate requests while pending and hides unsupported controls", async () => {
  let resolve!: (value: { type: "command_result"; reqId: string; ok: boolean }) => void;
  const send = vi.fn(() => new Promise<{ type: "command_result"; reqId: string; ok: boolean }>((done) => { resolve = done; }));
  const el = document.createElement("div"); const root = createRoot(el);
  await act(async () => root.render(<MachineConnection status={machine} live send={send} />));
  const toggle = el.querySelector('[role="switch"]') as HTMLButtonElement;
  act(() => { toggle.click(); toggle.click(); });
  expect(send).toHaveBeenCalledTimes(1);
  expect(toggle.disabled).toBe(true);
  await act(async () => resolve({ type: "command_result", reqId: "r", ok: true }));
  expect(toggle.disabled).toBe(false);
  await act(async () => root.render(<MachineConnection status={{ machine: machine.machine, state: "offline" }} live send={send} />));
  expect(el.querySelector('[role="switch"]')).toBeNull();
  expect(el.querySelector('[data-machine-retry]')).toBeNull();
  act(() => root.unmount());
});
it("retries a reachable Pen peer whose GOAT probe failed", async () => {
  const send = vi.fn().mockResolvedValue({ ok: true });
  const el = document.createElement("div");
  const root = createRoot(el);
  const status = { ...machine, state: "goat_off", link: { phase: "idle", reason: "unreachable" } } as const;
  await act(async () => root.render(<MachineConnection status={status} live send={send} />));
  expect(el.textContent).toContain("Unreachable");
  const retry = el.querySelector('[data-machine-retry]') as HTMLButtonElement | null;
  expect(retry).not.toBeNull();
  await act(async () => retry!.click());
  expect(send).toHaveBeenCalledWith({ type: "retry_machine", machine: status.machine });
  act(() => root.unmount());
});
it("hides stale errors when the selected machine changes", async () => {
  const send = vi.fn().mockResolvedValue({ ok: false, error: { message: "Refused by host" } });
  const el = document.createElement("div");
  const root = createRoot(el);
  await act(async () => root.render(<MachineConnection status={machine} live send={send} />));
  await act(async () => (el.querySelector('[role="switch"]') as HTMLButtonElement).click());
  expect(el.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () => root.render(<MachineConnection status={{ ...machine, machine: { nodeId: "other", name: "Other" } }} live send={send} />));
  await act(async () => root.render(<MachineConnection status={machine} live send={send} />));
  expect(el.querySelector('[role="alert"]')).toBeNull();
  act(() => root.unmount());
});
