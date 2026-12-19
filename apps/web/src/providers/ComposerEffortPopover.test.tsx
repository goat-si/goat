// @vitest-environment jsdom
// Composer controls v23 (Wave 5E): the compact effort popover's Persistent circle and its speed / options sub-cards.
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip, type Selection } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => { cleanup?.(); cleanup = null; document.body.innerHTML = ""; });

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return host;
}

const keyDownEvent = (key: string) => new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });

function makePort(entries: ServerProviderEntry[]): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => { listener(entries); return () => {}; },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined),
  } as unknown as HostProviderPort;
}

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("compact effort popover (v23)", () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");
  const initialSelection: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

  it("offers Persistent as the ∞ circle beside the slider and shows only ∞ in the rail's effort slot while it is on", () => {
    const port = makePort(entries);
    const onChange = vi.fn();
    function Chip() {
      const [enabled, set] = useState(false);
      const selection = enabled ? { ...initialSelection, options: [{ id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value: true }] } : initialSelection;
      return <ModelChip selection={selection} onChange={onChange} label="Thread"
        persistence={{ enabled, supported: true, disabled: false, toggle: () => set(!enabled) }} />;
    }
    render(<ProvidersProvider port={port}><Chip /></ProvidersProvider>);
    const effort = () => document.querySelector<HTMLButtonElement>("[data-model-effort]")!;
    expect(document.querySelector('[data-persistence-toggle="composer"]')).toBeNull();
    expect(effort().hasAttribute("data-persistent")).toBe(false);
    act(() => effort().click());
    const circle = document.querySelector<HTMLButtonElement>('[data-effort-slider-row] [data-persistence-toggle="panel"]')!;
    expect(circle.getAttribute("aria-pressed")).toBe("false");
    act(() => circle.click());
    expect(circle.getAttribute("aria-pressed")).toBe("true");
    // The rail keeps only the ∞ glyph (no text) and the slider steps back.
    expect(effort().hasAttribute("data-persistent")).toBe(true);
    expect(effort().querySelector("[data-infinity-glyph]")).not.toBeNull();
    expect(effort().textContent).toBe("");
    expect(document.querySelector("[data-effort-level]")?.textContent).toBe("Persistent");
    const slider = document.querySelector<HTMLElement>('[data-effort-layer] [role="slider"]')!;
    expect(slider.hasAttribute("data-dimmed")).toBe(true);
    // Moving the slider leaves Persistent in the same change.
    act(() => { slider.dispatchEvent(keyDownEvent("ArrowLeft")); });
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "reasoningEffort", value: "medium" }, { id: "persistenceMode", value: false }]) }));
    act(() => circle.click());
    expect(effort().hasAttribute("data-persistent")).toBe(false);
    expect(document.querySelector('[data-persistence-toggle="composer"]')).toBeNull();
  });

  it("opens the speed and options sub-cards from the effort popover corners", () => {
    const altered = structuredClone(entries);
    const model = altered.find((entry) => entry.instanceId === "codex")!.probe.models.find((item) => item.slug === initialSelection.model)!;
    model.capabilities!.optionDescriptors!.push({ type: "select", id: "contextWindow", label: "Context", currentValue: "200k",
      options: [{ id: "200k", label: "200K", isDefault: true }, { id: "1m", label: "1M" }] });
    const onChange = vi.fn();
    render(<ProvidersProvider port={makePort(altered)}><ModelChip selection={{ ...initialSelection, options: [{ id: "contextWindow", value: "1m" }] }} onChange={onChange} label="Thread" /></ProvidersProvider>);
    act(() => document.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    const speedCorner = document.querySelector<HTMLButtonElement>('[data-effort-corner="speed"]')!;
    const optionsCorner = document.querySelector<HTMLButtonElement>('[data-effort-corner="options"]')!;
    // A non-default option (1M) marks the options corner with a quiet dot.
    expect(optionsCorner.querySelector("[data-effort-corner-dot]")).not.toBeNull();
    act(() => speedCorner.click());
    const speedCard = document.querySelector<HTMLElement>('[data-effort-subcard="speed"]')!;
    // The sub-card takes focus on its chosen row.
    expect(document.activeElement).toBe(speedCard.querySelector('[data-choice-row="default"]'));
    expect([...speedCard.querySelectorAll("[data-choice-row]")].map((b) => b.getAttribute("data-choice-row"))).toEqual(["default", "fast", "ultrafast"]);
    expect(speedCard.querySelector('[data-choice-row="default"]')?.getAttribute("aria-checked")).toBe("true");
    act(() => speedCard.querySelector<HTMLButtonElement>('[data-choice-row="ultrafast"]')!.click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "serviceTier", value: "ultrafast" }]) }));
    expect(document.querySelector('[data-effort-subcard="speed"]')).toBeNull();
    expect(document.activeElement).toBe(speedCorner);
    act(() => optionsCorner.click());
    const optionsCard = document.querySelector<HTMLElement>('[data-effort-subcard="options"]')!;
    expect(optionsCard.querySelector('[data-extra-option="contextWindow"] [data-choice-row="1m"]')?.getAttribute("aria-checked")).toBe("true");
    // Escape closes the sub-card first and leaves the popover open.
    act(() => { optionsCard.dispatchEvent(keyDownEvent("Escape")); });
    expect(document.querySelector('[data-effort-subcard="options"]')).toBeNull();
    expect(document.querySelector("[data-effort-layer]")).not.toBeNull();
    expect(document.activeElement).toBe(optionsCorner);
  });

  it("locks Persistent while a model change is applying", () => {
    const toggle = vi.fn();
    render(<ProvidersProvider port={makePort(entries)}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread"
      persistence={{ enabled: false, supported: true, disabled: false, toggle }} /></ProvidersProvider>);
    act(() => document.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    expect(document.querySelector<HTMLButtonElement>('[data-effort-layer] [data-persistence-toggle]')?.disabled).toBe(false);
    cleanup?.();
    render(<ProvidersProvider port={makePort(entries)}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread" applying
      persistence={{ enabled: false, supported: true, disabled: false, toggle }} /></ProvidersProvider>);
    act(() => document.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
    const fader = document.querySelector<HTMLButtonElement>('[data-effort-column] [data-persistence-toggle]')!;
    expect(fader.disabled).toBe(true);
    act(() => fader.click());
    expect(toggle).not.toHaveBeenCalled();
  });

  it("shows the chosen step's description under the slider", () => {
    const altered = structuredClone(entries);
    const model = altered.find((entry) => entry.instanceId === "codex")!.probe.models.find((item) => item.slug === initialSelection.model)!;
    const reasoning = model.capabilities!.optionDescriptors!.find((d) => d.id === "reasoningEffort")!;
    if (reasoning.type !== "select") throw new Error("expected select descriptor");
    reasoning.options = reasoning.options.map((o) => o.id === "high" ? { ...o, description: "Deeper analysis" } : o);
    render(<ProvidersProvider port={makePort(altered)}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread" /></ProvidersProvider>);
    act(() => document.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    expect(document.querySelector("[data-effort-description]")?.textContent).toBe("Deeper analysis");
  });
});
