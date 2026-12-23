// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { WelcomePreferences } from "./WelcomePreferences.tsx";

const state = vi.hoisted(() => ({ callback: null as null | ((feed: unknown) => void), update: vi.fn() }));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => ({ watchMemoryStatus: (cb: (feed: unknown) => void) => { state.callback = cb; return () => {}; } }) }));
vi.mock("../host/memory.ts", () => ({ updateMemorySettings: (...args: unknown[]) => state.update(...args) }));
(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let cleanup = () => {};
afterEach(() => { cleanup(); vi.clearAllMocks(); state.callback = null; });

function mount() {
  const el = document.createElement("div"); document.body.append(el);
  const root = createRoot(el); const next = vi.fn();
  act(() => root.render(<WelcomePreferences onContinue={next} />));
  cleanup = () => { act(() => root.unmount()); el.remove(); };
  return { el, next };
}
function feed(syncEnabled: boolean) { act(() => state.callback?.({ state: "ready", status: { syncEnabled }, message: null })); }

it("explains the default access mode and where to change it", () => {
  const { el } = mount();
  expect(el.textContent).toContain("New threads start with Full access. Change it using the access control in the composer.");
});

it("shows the actual state, saves explicit changes and allows skipping", async () => {
  const { el, next } = mount(); feed(false);
  const control = el.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  expect(control.checked).toBe(false);
  state.update.mockResolvedValue({ ok: true, value: undefined });
  await act(async () => control.click());
  expect(state.update).toHaveBeenCalledWith(expect.anything(), { memorySyncEnabled: true });
  expect(control.checked).toBe(true);
  await act(async () => control.click());
  expect(state.update).toHaveBeenLastCalledWith(expect.anything(), { memorySyncEnabled: false });
  act(() => el.querySelector<HTMLButtonElement>('[data-welcome-continue]')!.click());
  expect(next).toHaveBeenCalledOnce();
});

it("preserves the current state on failure and allows retry", async () => {
  const { el } = mount(); feed(false);
  state.update.mockResolvedValueOnce({ ok: false, message: "Denied" }).mockResolvedValueOnce({ ok: true });
  const control = el.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  await act(async () => control.click());
  expect(control.checked).toBe(false); expect(el.textContent).toContain("Denied");
  await act(async () => control.click());
  expect(control.checked).toBe(true); expect(state.update).toHaveBeenCalledTimes(2);
});

it("explains unavailable memory and still permits continuing", () => {
  const { el, next } = mount();
  act(() => state.callback?.({ state: "unavailable", status: null, message: null }));
  expect(el.textContent).toContain("Memory sharing is unavailable");
  expect(el.querySelector('input[type="checkbox"]')).toBeNull();
  act(() => el.querySelector<HTMLButtonElement>('[data-welcome-continue]')!.click());
  expect(next).toHaveBeenCalledOnce(); expect(state.update).not.toHaveBeenCalled();
});

it("shows existing sharing without changing it on continue", () => {
  const { el, next } = mount(); feed(true);
  expect(el.querySelector<HTMLInputElement>('input[type="checkbox"]')!.checked).toBe(true);
  act(() => el.querySelector<HTMLButtonElement>('[data-welcome-continue]')!.click());
  expect(next).toHaveBeenCalledOnce(); expect(state.update).not.toHaveBeenCalled();
});

it("shows only what works: no history or usage placeholders", () => {
  const { el } = mount(); feed(true);
  expect(el.querySelector('input[type="checkbox"]')).not.toBeNull();
  expect(el.textContent).not.toMatch(/not available|Conversation history|Usage data/);
});
