// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { WelcomeMachines } from "./WelcomeMachines.tsx";
import { CODE_JOIN_DISMISSED_KEY } from "./codeJoinEligibility.ts";

const add = vi.hoisted(() => ({ available: false, open: vi.fn(), dialog: null, lastOnJoined: undefined as (() => void) | undefined }));
vi.mock("../fleet/useAddMachine.tsx", () => ({
  useAddMachine: (opts?: { readonly onJoined?: () => void }) => {
    add.lastOnJoined = opts?.onJoined;
    return add;
  },
}));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("offers the real add action when supported and explains how to enable Tailscale", () => {
  add.available = true;
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  act(() => root.render(<WelcomeMachines tailscale="stopped" onContinue={() => {}} />));
  expect(el.textContent).toContain("You can connect other machines over your private network (Tailscale) later.");
  expect(el.textContent).toContain("Turn on Tailscale when you're ready to add one.");
  act(() => [...el.querySelectorAll("button")].find((button) => button.textContent === "Add a machine")!.click());
  expect(add.open).toHaveBeenCalledOnce();
  act(() => root.unmount()); el.remove();
});

it("explains unavailable adding and allows continuing", () => {
  add.available = false;
  const next = vi.fn(); const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  act(() => root.render(<WelcomeMachines tailscale="stopped" onContinue={next} />));
  expect(el.textContent).toContain("once this computer supports it");
  expect(el.textContent).not.toMatch(/\bhost\b/);
  expect(el.textContent).toContain("You can continue on this computer now.");
  expect(el.textContent).toContain("Turn on Tailscale");
  act(() => el.querySelector("button")!.click());
  expect(next).toHaveBeenCalledOnce();
  act(() => root.unmount()); el.remove();
});

it("shows connected count and primary Continue when multiple machines are linked or after onJoined, and dismisses CodeJoinGate when choosing Just this computer", () => {
  localStorage.clear();
  add.available = true;
  const next = vi.fn();
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  act(() => root.render(<WelcomeMachines tailscale="running" machines={1} onContinue={next} />));
  // Triggering onJoined transitions the step to the connected confirmation.
  act(() => { add.lastOnJoined?.(); });
  expect(el.textContent).toContain("2 machines connected");
  expect([...el.querySelectorAll("button")].some((b) => b.textContent === "Continue")).toBe(true);
  expect([...el.querySelectorAll("button")].some((b) => b.textContent === "Add another machine")).toBe(true);
  act(() => root.unmount()); el.remove();

  // Choosing "Just this computer" on a solo machine sets CODE_JOIN_DISMISSED_KEY so CodeJoinGate won't ambush.
  const el2 = document.createElement("div"); document.body.append(el2);
  const root2 = createRoot(el2);
  act(() => root2.render(<WelcomeMachines tailscale="running" machines={1} onContinue={next} />));
  act(() => [...el2.querySelectorAll("button")].find((b) => b.textContent === "Just this computer")!.click());
  expect(localStorage.getItem(CODE_JOIN_DISMISSED_KEY)).toBe("1");
  act(() => root2.unmount()); el2.remove();
});
