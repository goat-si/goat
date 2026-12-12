// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { WelcomeShell } from "./WelcomeShell.tsx";
import { AddMachineDialog, type AddMachinePort } from "../fleet/AddMachineDialog.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../test/imeKeyEvents.ts";
vi.mock("../surfaces.ts", () => ({ V1BotFaceAt: ({ state }: { state: string }) => <span data-face-state={state} /> }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
it("keeps keyboard focus inside the popup and restores it on close", () => {
  const opener = document.createElement("button"); document.body.appendChild(opener); opener.focus();
  const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={1} machineName="home"><button>First</button><button>Last</button></WelcomeShell>));
  const dialog = container.querySelector('[role="dialog"]') as HTMLElement;
  const buttons = container.querySelectorAll("button");
  expect(document.activeElement).toBe(dialog);
  buttons[1]!.focus();
  act(() => buttons[1]!.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(buttons[0]);
  act(() => buttons[0]!.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey: true, bubbles: true, cancelable: true })));
  expect(document.activeElement).toBe(buttons[1]);
  expect(container.textContent).toContain("This machine: home");
  act(() => root.unmount()); expect(document.activeElement).toBe(opener); container.remove(); opener.remove();
});

 it("wakes the greeting and skips the sleeping pose for reduced motion", () => {
  vi.useFakeTimers();
  const original = window.matchMedia;
  window.matchMedia = () => ({ matches: false } as MediaQueryList);
  const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={0}>Hello</WelcomeShell>));
  expect(container.querySelector('[data-face-state="sleeping"]')).not.toBeNull();
  act(() => vi.advanceTimersByTime(800));
  expect(container.querySelector('[data-face-state="idle"]')).not.toBeNull();
  act(() => root.unmount());
  window.matchMedia = () => ({ matches: true } as MediaQueryList);
  const reducedRoot = createRoot(container);
  act(() => reducedRoot.render(<WelcomeShell stage={0}>Hello</WelcomeShell>));
  expect(container.querySelector('[data-face-state="idle"]')).not.toBeNull();
  act(() => reducedRoot.unmount()); container.remove(); window.matchMedia = original; vi.useRealTimers();
});
it("closes on Escape only for the topmost dialog", () => {
  const close = vi.fn(); const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={1} onClose={close}><div role="dialog"><button>Nested</button></div></WelcomeShell>));
  const nested = container.querySelector('[role="dialog"] [role="dialog"] button')!;
  act(() => nested.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
  expect(close).not.toHaveBeenCalled();
  const button = container.querySelector('button[aria-label="Close"]')!;
  act(() => button.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })));
  expect(close).toHaveBeenCalledOnce();
  act(() => root.unmount()); container.remove();
});

// #5616: advancing from the identity step unmounted the focused Continue button; focus fell out of the dialog and the
// background composer took it while the modal was still open.
it("keeps focus inside the dialog when a step change removes the focused control", async () => {
  const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={1}><button data-step="identity">Continue</button></WelcomeShell>));
  const dialog = container.querySelector('[role="dialog"]') as HTMLElement;
  container.querySelector<HTMLButtonElement>('[data-step="identity"]')!.focus();
  act(() => root.render(<WelcomeShell stage={2}><div data-step="machines"><button>Just this computer</button></div></WelcomeShell>));
  await act(async () => { await Promise.resolve(); });
  expect(dialog.contains(document.activeElement)).toBe(true);
  act(() => root.unmount()); container.remove();
});

it("pulls focus back from the background composer while open, and leaves it alone after close", () => {
  const composer = document.createElement("textarea"); composer.setAttribute("aria-label", "Message GOAT"); document.body.appendChild(composer);
  const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={2}><button>Just this computer</button></WelcomeShell>));
  const dialog = container.querySelector('[role="dialog"]') as HTMLElement;
  act(() => composer.focus());
  expect(document.activeElement).toBe(dialog);
  act(() => root.unmount()); container.remove();
  composer.focus();
  expect(document.activeElement).toBe(composer);
  composer.remove();
});

it("leaves focus in a layer opened above the welcome flow, not in one that was already behind it", () => {
  const behind = document.createElement("div"); behind.setAttribute("role", "dialog"); behind.innerHTML = "<button>Background</button>"; document.body.appendChild(behind);
  const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={2}><button>Add a machine</button></WelcomeShell>));
  const dialog = container.querySelector('[role="dialog"]') as HTMLElement;
  const above = document.createElement("div"); above.setAttribute("role", "dialog"); above.setAttribute("aria-modal", "true"); above.innerHTML = "<button>Cancel</button>"; document.body.appendChild(above);
  const cancel = above.querySelector("button")!;
  act(() => cancel.focus());
  expect(document.activeElement).toBe(cancel);
  act(() => behind.querySelector("button")!.focus());
  expect(document.activeElement).toBe(dialog);
  act(() => root.unmount()); container.remove(); above.remove(); behind.remove();
});
it("leaves an IME composition's Escape to the composition: neither the topmost nor the outer dialog closes (issue 5566)", () => {
  const close = vi.fn(); const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={1} onClose={close}><div role="dialog"><button>Nested</button></div></WelcomeShell>));
  const nested = container.querySelector('[role="dialog"] [role="dialog"] button')!;
  const closeButton = container.querySelector('button[aria-label="Close"]')!;
  for (const shape of IME_ESCAPE_SHAPES) {
    for (const target of [nested, closeButton]) {
      const event = imeEscape(shape);
      act(() => target.dispatchEvent(event));
      expect(event.defaultPrevented, shape).toBe(false);
    }
  }
  expect(close).not.toHaveBeenCalled();
  act(() => closeButton.dispatchEvent(plainEscape()));
  expect(close).toHaveBeenCalledOnce();
  act(() => root.unmount()); container.remove();
});
it("closes neither Add a machine nor the welcome popup under it for an IME composition's Escape (issue 5566)", () => {
  Object.defineProperty(globalThis, "IS_REACT_ACT_ENVIRONMENT", { configurable: true, value: true });
  const closeShell = vi.fn(); const closeAdd = vi.fn();
  const port: AddMachinePort = { listHosts: vi.fn().mockResolvedValue({ ok: true, value: { hosts: [] } }), connect: vi.fn() };
  const container = document.createElement("div"); document.body.appendChild(container); const root = createRoot(container);
  act(() => root.render(<WelcomeShell stage={1} onClose={closeShell}><AddMachineDialog port={port} onClose={closeAdd} /></WelcomeShell>));
  const inside = [...document.body.querySelectorAll<HTMLElement>('[role="dialog"]')].at(-1)!;
  for (const shape of IME_ESCAPE_SHAPES) act(() => inside.dispatchEvent(imeEscape(shape)));
  expect(closeAdd).not.toHaveBeenCalled();
  expect(closeShell).not.toHaveBeenCalled();
  act(() => inside.dispatchEvent(plainEscape()));
  expect(closeAdd).toHaveBeenCalledOnce();
  expect(closeShell).not.toHaveBeenCalled();
  act(() => root.unmount()); container.remove();
});
