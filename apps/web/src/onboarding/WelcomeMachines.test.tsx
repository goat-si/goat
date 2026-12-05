// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { WelcomeMachines } from "./WelcomeMachines.tsx";

const add = vi.hoisted(() => ({ available: false, open: vi.fn(), dialog: null }));
vi.mock("../fleet/useAddMachine.tsx", () => ({ useAddMachine: () => add }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

it("offers the real add action when supported and explains how to enable Tailscale", () => {
  add.available = true;
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  act(() => root.render(<WelcomeMachines tailscale="stopped" onContinue={() => {}} />));
  expect(el.textContent).toContain("Turn on Tailscale");
  act(() => [...el.querySelectorAll("button")].find((button) => button.textContent === "Add a machine")!.click());
  expect(add.open).toHaveBeenCalledOnce();
  act(() => root.unmount()); el.remove();
});

it("explains unavailable adding and allows continuing", () => {
  add.available = false;
  const next = vi.fn(); const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el);
  act(() => root.render(<WelcomeMachines tailscale="stopped" onContinue={next} />));
  expect(el.textContent).toContain("when this host supports it");
  expect(el.textContent).toContain("Turn on Tailscale");
  act(() => el.querySelector("button")!.click());
  expect(next).toHaveBeenCalledOnce();
  act(() => root.unmount()); el.remove();
});
