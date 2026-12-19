// Composer controls v23 (Wave 5E) in a real browser: pointer drag and click-to-jump on both effort sliders, Claude's
// Ultracode top step, the picker's fixed 3-column silhouette across models, and monochrome slider colours in light and dark.
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "./deferredModelPicker.ts";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { ScopedProviderEntries } from "./context.tsx";
import { ModelChip, type Selection } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type Descriptors = NonNullable<NonNullable<ServerProviderEntry["probe"]["models"][number]["capabilities"]>["optionDescriptors"]>;
const context: Descriptors[number] = { type: "select", id: "contextWindow", label: "Context", currentValue: "200k", options: [{ id: "200k", label: "200K", isDefault: true }, { id: "1m", label: "1M" }] };
const OPUS: Descriptors = [
  { type: "select", id: "effort", label: "Reasoning", currentValue: "high", options: [{ id: "low", label: "Low" }, { id: "medium", label: "Medium" }, { id: "high", label: "High", isDefault: true }, { id: "xhigh", label: "Extra High" }] },
  { type: "boolean", id: "ultracode", label: "Ultracode", currentValue: false },
  { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: false },
  context,
];

function claudeEntry(): ServerProviderEntry {
  const base = demoProviderEntries("2026-12-18T00:00:00Z").find((e) => e.driver === "claudeAgent")!;
  const { message: _message, ...probe } = base.probe;
  return { ...base, enabled: true, probe: { ...probe, status: "ready", auth: { status: "authenticated", label: "Claude Max" },
    models: [
      { slug: "claude-opus-5-5", name: "Claude Opus 5.5", isCustom: false, isDefault: true, capabilities: { optionDescriptors: OPUS } },
      { slug: "claude-haiku-5-5", name: "Claude Haiku 5.5", isCustom: false, capabilities: { optionDescriptors: [] } },
      { slug: "claude-thinking", name: "Claude Thinking", isCustom: false, capabilities: { optionDescriptors: [{ type: "boolean", id: "thinking", label: "Thinking", currentValue: true }, context] } },
    ] } };
}

let unmount: (() => void) | null = null;
afterEach(() => { unmount?.(); unmount = null; document.documentElement.classList.remove("dark"); vi.restoreAllMocks(); });

async function mountChip(initial: Selection) {
  await page.viewport(1100, 760);
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;right:40px;bottom:40px";
  document.body.append(host);
  const root = createRoot(host);
  const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: null });
  const onChange = vi.fn();
  let setSelection!: (s: Selection) => void;
  function Harness() {
    const [selection, set] = useState(initial);
    setSelection = set;
    return <ModelChip selection={selection} label="Thread" onChange={(next) => { onChange(next); set(next); }} />;
  }
  await act(async () => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date() }}>
      <ScopedProviderEntries entries={[claudeEntry()]}><Harness /></ScopedProviderEntries>
    </HostProvider>,
  ));
  unmount = () => { act(() => root.unmount()); host.remove(); };
  return { host, onChange, select: (s: Selection) => act(async () => setSelection(s)) };
}

/** A real pointer gesture on an element at ratio 0..1 along its track (setPointerCapture needs an active pointer). */
async function pointer(el: HTMLElement, type: "pointerdown" | "pointermove" | "pointerup", x: number, y: number) {
  await act(async () => { el.dispatchEvent(new PointerEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0, pointerId: 1, isPrimary: true })); });
}

/** Every colour in a computed colour or gradient (rgb() or color(srgb ...)) is grey: no hue beyond the ink's own few units. */
function expectMonochrome(css: string) {
  const rgb = [...css.matchAll(/rgba?\(([^)]+)\)/g)].map((m) => m[1]!.split(/[ ,/]+/).slice(0, 3).map(Number));
  const srgb = [...css.matchAll(/color\(srgb ([^)]+)\)/g)].map((m) => m[1]!.split(/[ /]+/).slice(0, 3).map((v) => Number(v) * 255));
  const colours = [...rgb, ...srgb];
  expect(colours.length, css).toBeGreaterThan(0);
  for (const [r, g, b] of colours) expect(Math.max(r!, g!, b!) - Math.min(r!, g!, b!), css).toBeLessThanOrEqual(12);
}

const OPUS_SELECTION: Selection = { instanceId: "claudeAgent", model: "claude-opus-5-5" };

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
for (const theme of ["light", "dark"] as const) {
  describe("composer controls v23 (" + theme + ")", () => {
    it("drags the popover slider once to Ultracode and back, committing one change per gesture", async () => {
      document.documentElement.classList.toggle("dark", theme === "dark");
      vi.spyOn(HTMLElement.prototype, "setPointerCapture").mockImplementation(() => {});
      const { host, onChange } = await mountChip(OPUS_SELECTION);
      await act(async () => host.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
      const slider = document.querySelector<HTMLElement>('[data-effort-layer] [role="slider"]')!;
      expect(slider.getAttribute("aria-valuemax")).toBe("4");
      const box = slider.getBoundingClientRect();
      const y = box.top + box.height / 2;
      await pointer(slider, "pointerdown", box.left + box.width / 2, y);
      await pointer(slider, "pointermove", box.left + box.width * 0.8, y);
      await pointer(slider, "pointermove", box.right - 2, y);
      expect(onChange).not.toHaveBeenCalled();
      expect(slider.getAttribute("aria-valuetext")).toBe("Ultracode");
      await pointer(slider, "pointerup", box.right - 2, y);
      expect(onChange).toHaveBeenCalledTimes(1);
      expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "effort", value: "xhigh" }, { id: "ultracode", value: true }]) }));
      expect(host.querySelector("[data-model-effort-label]")?.textContent).toBe("Ultracode");
      // Click-to-jump: one press and release at the first stop writes that effort and turns Ultracode off.
      await pointer(slider, "pointerdown", box.left + 4, y);
      await pointer(slider, "pointerup", box.left + 4, y);
      expect(onChange).toHaveBeenCalledTimes(2);
      expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "effort", value: "low" }, { id: "ultracode", value: false }]) }));
      // Monochrome fill and knob: no accent hue in either theme.
      expectMonochrome(getComputedStyle(slider.querySelector("[data-effort-slider-fill]")!).backgroundImage);
      expectMonochrome(getComputedStyle(slider.querySelector("[data-effort-slider-thumb]")!).backgroundColor);
    });

    it("keeps one picker silhouette across reasoning, thinking-switch and option-less models, with a click-to-jump fader", async () => {
      document.documentElement.classList.toggle("dark", theme === "dark");
      vi.spyOn(HTMLElement.prototype, "setPointerCapture").mockImplementation(() => {});
      const { host, onChange, select } = await mountChip(OPUS_SELECTION);
      await act(async () => host.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
      const tray = () => document.querySelector<HTMLElement>("[data-model-tray]")!;
      const size = () => { const r = tray().getBoundingClientRect(); return [Math.round(r.width), Math.round(r.height)]; };
      const opus = size();
      expect(document.querySelector('[data-model-row-item][data-selected="true"] [data-check-glyph], [data-model-row-item][data-selected="true"] svg path[d^="M20 6"]')).toBeNull();
      expect(document.querySelector("[data-speed-dropdown]")?.textContent).toContain("Standard");
      expect(document.querySelector('[data-option-dropdown="contextWindow"]')?.textContent).toContain("200K");
      // The fader: click near the top jumps to Ultracode.
      const fader = document.querySelector<HTMLElement>('[data-effort-column] [role="slider"]')!;
      expect(fader.getAttribute("aria-valuetext")).toBe("High");
      const fb = fader.getBoundingClientRect();
      await pointer(fader, "pointerdown", fb.left + fb.width / 2, fb.top + 3);
      await pointer(fader, "pointerup", fb.left + fb.width / 2, fb.top + 3);
      expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "ultracode", value: true }]) }));
      expectMonochrome(getComputedStyle(fader.querySelector("[data-effort-slider-fill]")!).backgroundImage);

      await select({ instanceId: "claudeAgent", model: "claude-haiku-5-5" });
      expect(size()).toEqual(opus);
      expect(document.querySelector("[data-effort-column]")?.hasAttribute("data-disabled")).toBe(true);
      expect(document.querySelector('[data-effort-column] [role="slider"]')?.getAttribute("aria-disabled")).toBe("true");
      expect(document.querySelector("[data-model-footer-static]")?.textContent).toBe("Standard");

      await select({ instanceId: "claudeAgent", model: "claude-thinking" });
      expect(size()).toEqual(opus);
      const thinking = document.querySelector<HTMLElement>('[data-effort-column] [role="slider"]')!;
      expect(thinking.getAttribute("aria-valuemax")).toBe("1");
      expect(thinking.getAttribute("aria-valuetext")).toBe("On");
    });
  });
}
