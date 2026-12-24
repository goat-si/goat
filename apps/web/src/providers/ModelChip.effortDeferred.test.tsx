// @vitest-environment jsdom
// The effort popover is its own chunk (deferredModelPicker.ts). This file opens it before that chunk is there.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip } from "./ModelChip.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const chunk = vi.hoisted(() => {
  let arrive = () => {};
  return { arrived: new Promise<void>((resolve) => { arrive = resolve; }), arrive: () => arrive() };
});
vi.mock("./ComposerEffortPopover.tsx", async (original) => {
  await chunk.arrived;
  return original();
});

it("shows the popover, focused, as soon as its chunk arrives after the click", async () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");
  const port = {
    subscribe: (listener: (list: typeof entries) => void) => { listener(entries); return () => {}; },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn(),
  } as unknown as HostProviderPort;
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(<ProvidersProvider port={port}><ModelChip selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} onChange={vi.fn()} label="Thread" /></ProvidersProvider>));

  const trigger = host.querySelector<HTMLButtonElement>("[data-model-effort]")!;
  trigger.focus();
  await act(async () => trigger.click());
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  expect(document.querySelector("[data-effort-layer]")).toBeNull();

  await act(async () => { chunk.arrive(); });
  await vi.waitFor(() => expect(document.querySelector("[data-effort-layer]")).not.toBeNull());
  expect(document.activeElement).toBe(document.querySelector('[data-effort-layer] [role="slider"]'));

  act(() => { document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
  expect(document.querySelector("[data-effort-layer]")).toBeNull();
  expect(document.activeElement).toBe(trigger);
  act(() => root.unmount());
  host.remove();
});
