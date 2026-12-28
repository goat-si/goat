// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import { __resetFavoritesCacheForTests, favoriteKey } from "./favorites.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip, type Selection } from "./ModelChip.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { setProvidersOpener } from "./navigation.ts";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function keyDownEvent(
  key: string,
  options: { isComposing?: boolean; keyCode?: number; bubbles?: boolean; cancelable?: boolean; shiftKey?: boolean } = {},
): KeyboardEvent {
  const { keyCode, ...init } = options;
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  if (keyCode !== undefined) Object.defineProperty(event, "keyCode", { value: keyCode, configurable: true });
  return event;
}

function makePort(entries: ServerProviderEntry[], callImpl?: HostProviderPort["call"]): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl ?? (vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"]),
  } as unknown as HostProviderPort;
}

beforeEach(() => {
  document.body.innerHTML = "";
  localStorage.removeItem("goat2.favoriteModels");
  __resetFavoritesCacheForTests();
  setProvidersOpener(() => {});
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  localStorage.removeItem("goat2.favoriteModels");
  __resetFavoritesCacheForTests();
  setProvidersOpener(null);
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  vi.restoreAllMocks();
});
beforeAll(() => import("./deferredModelPicker.ts").then((m) => m.ModelPicker.preload())); // Its own chunk: loaded first, as the idle preload does.
describe("ModelChip IME guards (W7-3c)", () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");
  const initialSelection: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

  it("prompts for an explicit model and opens the picker when empty", () => {
    const onChange = vi.fn();
    render(<ProvidersProvider port={makePort(entries)}><ModelChip selection={null} onChange={onChange} label="Thread" /></ProvidersProvider>);
    const trigger = document.querySelector<HTMLButtonElement>("button[data-model-chip-trigger]");
    expect(trigger?.textContent).toContain("Choose a model");
    expect(onChange).not.toHaveBeenCalled();
    act(() => trigger!.click());
    expect(trigger?.getAttribute("aria-expanded")).toBe("true");
  });

  it("opens the compact effort popover with one horizontal slider and no native select or range input", () => {
    const onChange = vi.fn();
    render(<ProvidersProvider port={makePort(entries)}><ModelChip selection={initialSelection} onChange={onChange} label="Thread" /></ProvidersProvider>);
    const trigger = document.querySelector<HTMLButtonElement>("button[data-model-effort]");
    expect(trigger).not.toBeNull();
    expect(document.querySelector("select[data-model-effort]")).toBeNull();
    act(() => trigger!.click());
    expect(document.querySelector('[data-effort-layer] input[type="range"], [data-effort-layer] [role="radiogroup"]')).toBeNull();
    const slider = document.querySelector<HTMLElement>('[data-effort-layer] [role="slider"]')!;
    expect(slider.getAttribute("aria-orientation")).toBe("horizontal");
    expect(slider.getAttribute("aria-valuetext")).toBe("High");
    expect(document.querySelector("[data-effort-level]")?.textContent).toBe("High");
    // Keyboard steps commit one change each and stay on the slider.
    act(() => { slider.dispatchEvent(keyDownEvent("ArrowLeft")); });
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "reasoningEffort", value: "medium" }]) }));
    act(() => document.dispatchEvent(keyDownEvent("Escape")));
    expect(document.querySelector("[data-effort-layer]")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("moves focus to the effort slider on open and keeps user focus across pending changes", async () => {
    let setApplying!: (value: boolean) => void;
    const port = makePort(entries);
    function Harness() {
      const [applying, set] = useState(false);
      setApplying = set;
      return <ProvidersProvider port={port}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread" applying={applying} /></ProvidersProvider>;
    }
    const host = render(<Harness />);
    const trigger = document.querySelector<HTMLButtonElement>("[data-model-effort]")!;
    trigger.focus();
    await act(async () => { trigger.click(); });
    const activeRadio = document.querySelector<HTMLElement>('[data-effort-layer] [role="slider"]')!;
    expect(document.activeElement).toBe(activeRadio);
    act(() => setApplying(true));
    expect(document.activeElement).toBe(activeRadio);
    expect(activeRadio.getAttribute("aria-disabled")).toBe("true");
    const other = document.createElement("button");
    host.appendChild(other);
    other.focus();
    act(() => setApplying(false));
    expect(document.activeElement).toBe(other);
  });

  it("hides the effort control when there is only one reasoning choice", () => {
    const altered = structuredClone(entries);
    const model = altered.find((entry) => entry.instanceId === "codex")!.probe.models.find((item) => item.slug === initialSelection.model)!;
    const reasoning = model.capabilities!.optionDescriptors!.find((option) => option.id === "reasoningEffort")!;
    if (reasoning.type !== "select") throw new Error("expected select descriptor");
    reasoning.options.splice(1);
    render(<ProvidersProvider port={makePort(altered)}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread" /></ProvidersProvider>);
    expect(document.querySelector("[data-model-effort]")).toBeNull();
  });

  it("restores effort focus after Escape during a pending change", () => {
    let setApplying!: (value: boolean) => void;
    const port = makePort(entries);
    function Harness() {
      const [applying, set] = useState(false);
      setApplying = set;
      return <ProvidersProvider port={port}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread" applying={applying} /></ProvidersProvider>;
    }
    const host = render(<Harness />);
    const trigger = document.querySelector<HTMLButtonElement>("[data-model-effort]")!;
    act(() => trigger.click());
    act(() => setApplying(true));
    act(() => document.dispatchEvent(keyDownEvent("Escape")));
    expect(document.querySelector("[data-effort-layer]")).toBeNull();
    act(() => setApplying(false));
    expect(document.activeElement).toBe(trigger);
    act(() => trigger.click());
    act(() => setApplying(true));
    act(() => document.dispatchEvent(keyDownEvent("Escape")));
    const other = document.createElement("button");
    host.appendChild(other);
    other.focus();
    act(() => setApplying(false));
    expect(document.activeElement).toBe(other);
    other.blur();
    act(() => setApplying(true));
    act(() => setApplying(false));
    expect(document.activeElement).toBe(document.body);
  });

  it("disables the effort control and explains an in-flight model change", () => {
    render(<ProvidersProvider port={makePort(entries)}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Thread" applying /></ProvidersProvider>);
    const trigger = document.querySelector<HTMLButtonElement>("[data-model-effort]")!;
    expect(trigger.disabled).toBe(true);
    expect(trigger.getAttribute("aria-description")).toBe("Applying model change…");
  });

  it("never exposes persistence in generic model or effort controls", async () => {
    const altered = structuredClone(entries);
    const model = altered.find((entry) => entry.instanceId === initialSelection.instanceId)!.probe.models.find((item) => item.slug === initialSelection.model)!;
    model.capabilities!.optionDescriptors!.push({ type: "boolean", id: "persistenceMode", label: "Persistence mode" });
    render(<ProvidersProvider port={makePort(altered)}><ModelChip selection={initialSelection} onChange={vi.fn()} label="Default" /></ProvidersProvider>);
    await act(async () => document.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    expect(document.querySelector('[data-extra-option="persistenceMode"]')).toBeNull();
    expect(document.querySelector("[data-persistence-toggle]")).toBeNull();
    await act(async () => document.querySelector<HTMLButtonElement>("[data-model-chip-trigger]")!.click());
    expect(document.querySelector("[data-model-panel]")).not.toBeNull();
    expect(document.querySelector('[data-option-row="persistenceMode"]')).toBeNull();
    expect(document.querySelector('[aria-label="Persistence mode"]')).toBeNull();
  });

  it("shows the rail bolt only off Standard and cycles a Fast Mode switch back to Standard in one click", () => {
    const altered = structuredClone(entries);
    const model = altered.find((entry) => entry.instanceId === "codex")!.probe.models.find((item) => item.slug === initialSelection.model)!;
    model.capabilities!.optionDescriptors = [
      ...model.capabilities!.optionDescriptors!.filter((d) => d.id !== "serviceTier"),
      { type: "boolean", id: "fastMode", label: "Fast Mode", currentValue: false },
    ];
    const onChange = vi.fn();
    function Chip() {
      const [selection, set] = useState<Selection>(initialSelection);
      return <ModelChip selection={selection} onChange={(next) => { onChange(next); set(next); }} label="Thread" />;
    }
    render(<ProvidersProvider port={makePort(altered)}><Chip /></ProvidersProvider>);
    // Standard: no bolt on the rail.
    expect(document.querySelector("[data-model-speed-cycle]")).toBeNull();
    act(() => document.querySelector<HTMLButtonElement>("[data-model-effort]")!.click());
    act(() => document.querySelector<HTMLButtonElement>('[data-effort-corner="speed"]')!.click());
    act(() => document.querySelector<HTMLButtonElement>('[data-effort-subcard="speed"] [data-choice-row="fast"]')!.click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: [{ id: "fastMode", value: true }] }));
    const bolt = document.querySelector<HTMLButtonElement>("[data-model-speed-cycle]")!;
    expect(bolt.getAttribute("data-model-speed-cycle")).toBe("fast");
    expect(bolt.getAttribute("data-model-chip-speed")).toBe("fast");
    expect(bolt.querySelector('[data-speed-glyph="fast"]')).not.toBeNull();
    act(() => document.dispatchEvent(keyDownEvent("Escape")));
    act(() => bolt.click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ options: [{ id: "fastMode", value: false }] }));
    // One click changed the speed, opened nothing, and Standard hides the bolt again.
    expect(document.querySelector("[data-effort-layer], [data-model-panel]")).toBeNull();
    expect(document.querySelector("[data-model-speed-cycle]")).toBeNull();
  });

  it("ignores document Escape during IME composition (isComposing: true and keyCode: 229) without closing the popover", () => {
    const onChange = vi.fn();
    const host = render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip selection={initialSelection} onChange={onChange} label="Thread" />
      </ProvidersProvider>,
    );

    const trigger = document.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    expect(trigger).not.toBeNull();
    act(() => {
      trigger?.click();
    });
    expect(document.querySelector("[data-model-panel]")).not.toBeNull();

    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search models"]');
    expect(search).not.toBeNull();
    search?.focus();

    // IME Escape from search input (bubbles to document) and directly on document.
    act(() => {
      search?.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      search?.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
      document.dispatchEvent(keyDownEvent("Escape", { isComposing: true, keyCode: 27 }));
      document.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 229 }));
    });
    expect(document.querySelector("[data-model-panel]")).not.toBeNull();

    // Normal Escape closes the popover.
    act(() => {
      document.dispatchEvent(keyDownEvent("Escape", { isComposing: false, keyCode: 27 }));
    });
    expect(document.querySelector("[data-model-panel]")).toBeNull();
  });

  it("ignores ArrowDown, ArrowUp, and Enter in Search models and model list during IME composition", () => {
    const onPick = vi.fn();
    const onClose = vi.fn();
    const host = render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={initialSelection}
          width={406}
          onPick={onPick}
          onClose={onClose}
        />
      </ProvidersProvider>,
    );

    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search models"]');
    const rows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)")];
    expect(search).not.toBeNull();
    expect(rows.length).toBeGreaterThanOrEqual(2);
    search?.focus();
    expect(document.activeElement).toBe(search);

    const imeKeys: Array<{ key: string; isComposing: boolean; keyCode: number }> = [
      { key: "ArrowDown", isComposing: true, keyCode: 40 },
      { key: "ArrowDown", isComposing: false, keyCode: 229 },
      { key: "ArrowUp", isComposing: true, keyCode: 38 },
      { key: "ArrowUp", isComposing: false, keyCode: 229 },
      { key: "Enter", isComposing: true, keyCode: 13 },
      { key: "Enter", isComposing: false, keyCode: 229 },
    ];

    for (const spec of imeKeys) {
      const event = keyDownEvent(spec.key, { isComposing: spec.isComposing, keyCode: spec.keyCode });
      act(() => {
        search?.dispatchEvent(event);
      });
      expect(event.defaultPrevented).toBe(false);
      expect(document.activeElement).toBe(search);
      expect(onPick).not.toHaveBeenCalled();
      expect(onClose).not.toHaveBeenCalled();
    }

    // Normal ArrowDown from Search models focuses the first pickable model row.
    const normalDown = keyDownEvent("ArrowDown", { isComposing: false, keyCode: 40 });
    act(() => {
      search?.dispatchEvent(normalDown);
    });
    expect(normalDown.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(rows[0]);

    // While focused inside [data-model-list], IME ArrowDown / ArrowUp / Enter do not hijack navigation.
    for (const spec of imeKeys) {
      const event = keyDownEvent(spec.key, { isComposing: spec.isComposing, keyCode: spec.keyCode });
      act(() => {
        rows[0]?.dispatchEvent(event);
      });
      expect(event.defaultPrevented).toBe(false);
      expect(document.activeElement).toBe(rows[0]);
      expect(onPick).not.toHaveBeenCalled();
    }

    // Normal ArrowDown advances to second row; normal ArrowUp returns to first row.
    const nextDown = keyDownEvent("ArrowDown", { isComposing: false, keyCode: 40 });
    act(() => {
      rows[0]?.dispatchEvent(nextDown);
    });
    expect(nextDown.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(rows[1]);

    const prevUp = keyDownEvent("ArrowUp", { isComposing: false, keyCode: 38 });
    act(() => {
      rows[1]?.dispatchEvent(prevUp);
    });
    expect(prevUp.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(rows[0]);
  });
});

describe("ModelChip CSS tokens & zero raw hex literals (W7-3c)", () => {
  it("uses :root CSS tokens for StatusDot, error alert, effort thumb shadow, switch thumb shadow, and the setup strip's failure", async () => {
    const baseEntries = demoProviderEntries("2026-11-30T11:55:00.000Z");
    const entriesWithBoolOption: ServerProviderEntry[] = baseEntries.map((entry) => {
      if (entry.instanceId !== "codex") return entry;
      return {
        ...entry,
        probe: {
          ...entry.probe,
          models: entry.probe.models.map((model) => {
            if (model.slug !== "gpt-6.1-sol") return model;
            return {
              ...model,
              capabilities: {
                ...model.capabilities,
                optionDescriptors: [
                  ...(model.capabilities?.optionDescriptors ?? []),
                  {
                    type: "boolean" as const,
                    id: "cyberAccess",
                    label: "Cyber Access",
                    currentValue: true,
                  },
                ],
              },
            };
          }),
        },
      };
    });

    const failingCall = vi.fn().mockRejectedValue(new Error("Auth start failed"));
    const host = render(
      <ProvidersProvider port={makePort(entriesWithBoolOption, failingCall as unknown as HostProviderPort["call"])}>
        <ModelChip
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          onChange={vi.fn()}
          label="Thread"
          error="Could not change model."
        />
      </ProvidersProvider>,
    );

    const chipAlert = document.querySelector<HTMLElement>('[role="alert"]');
    expect(chipAlert?.style.color).toBe("var(--goat2-danger, #D83A3A)");

    const trigger = document.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    act(() => {
      trigger?.click();
    });

    // StatusDot on rail providers that need you: red for repair, the amber of "needs you" for a sign-in (owner 2026-12-25).
    const repairDot = document.querySelector<HTMLElement>('[data-status-dot="repair"]');
    expect(repairDot?.style.backgroundColor).toBe("var(--goat2-danger, #D83A3A)");
    const signInDot = document.querySelector<HTMLElement>('[data-status-dot="sign-in"]');
    expect(signInDot?.style.backgroundColor).toBe("var(--signal-needs)");

    // v23: the vertical fader carries the effort, and a boolean option is a footer dropdown (no switch).
    expect(document.querySelector('[data-model-panel] input[type="range"]')).toBeNull();
    expect(document.querySelector('[data-effort-column] [role="slider"]')?.getAttribute("aria-valuetext")).toBe("High");
    expect(document.querySelector('button[role="switch"]')).toBeNull();
    const cyber = document.querySelector<HTMLButtonElement>('[data-option-dropdown="cyberAccess"]');
    expect(cyber?.textContent).toContain("Cyber Access");

    // The setup strip's failure alert uses --goat2-danger token (open Claude's needs-you tab first under single-tab view).
    const claudeTab = document.querySelector<HTMLButtonElement>('button[aria-label="Claude (needs you)"]');
    expect(claudeTab).not.toBeNull();
    act(() => {
      claudeTab?.click();
    });
    const signInBtn = document.querySelector<HTMLButtonElement>('[data-needs-you="claudeAgent"] button');
    expect(signInBtn).not.toBeNull();
    await act(async () => {
      signInBtn?.click();
      await Promise.resolve();
    });
    const alerts = [...document.querySelectorAll<HTMLElement>('[role="alert"]')];
    const failureAlert = alerts.find((el) => el.textContent === "Auth start failed") ?? null;
    expect(failureAlert).not.toBeNull();
    expect(failureAlert?.style.color).toBe("var(--goat2-danger, #D83A3A)");
  });

  it("defines the 3 ModelChip tokens in :root (with dark-mode --goat2-danger override) and zero raw non-fallback hexes in ModelChip.tsx", () => {
    const appCss = readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";

    expect(rootBlock).toContain("--goat2-danger: #B51D2B;");
    expect(rootBlock).toContain(
      "--goat2-shadow-effort-thumb: rgb(0 0 0 / 10%) 0px 4px 6px -1px, rgb(0 0 0 / 10%) 0px 2px 4px -2px, rgb(0 0 0 / 8%) 0px 0px 0px 1px;",
    );
    expect(rootBlock).toContain("--goat2-shadow-switch-thumb: rgb(0 0 0 / 5%) 0px 1px 2px;");

    expect(darkBlock).toContain("--goat2-danger: #FF7B86;");
    expect(darkBlock).not.toContain("--goat2-shadow-effort-thumb:");
    expect(darkBlock).not.toContain("--goat2-shadow-switch-thumb:");

    const modelChipSrc = readFileSync(path.resolve(import.meta.dirname, "./ModelChip.tsx"), "utf8");
    const withoutComments = modelChipSrc.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
    const withoutVarFallbacks = withoutComments.replace(/var\(--goat2-[a-z0-9-]+,\s*[^)]+\)/g, "VAR_TOKEN");
    expect(withoutVarFallbacks.match(/#[0-9A-Fa-f]{3,8}/g)).toBeNull();
  });

  it("renders theme-aware provider glyphs and distinct active/inactive rail backgrounds + status dot rings", () => {
    const baseEntries = demoProviderEntries("2026-11-30T11:55:00.000Z");
    // Enable cursor, opencode, pi, omo, grok, fx alongside codex so all dark-fill DefIcon drivers appear on the rail.
    const railEntries: ServerProviderEntry[] = baseEntries.map((entry) =>
      ["codex", "cursor", "opencode", "pi", "omo", "grok", "fx"].includes(entry.driver)
        ? { ...entry, enabled: true }
        : entry,
    );

    render(
      <ProvidersProvider port={makePort(railEntries)}>
        <ModelPicker
          entries={railEntries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const rail = document.querySelector<HTMLElement>('[role="group"][aria-label="Providers"]');
    expect(rail).not.toBeNull();

    // Every dark-ink provider mark on the rail emits auto theme-aware CSS vars.
    const themeIcons = [...(rail?.querySelectorAll<SVGElement>("[data-goat2-provider-icon]") ?? [])];
    expect(themeIcons.length).toBeGreaterThanOrEqual(4);
    for (const icon of themeIcons) {
      expect(icon.style.getPropertyValue("--goat2-icon-light")).not.toBe("");
      expect(icon.style.getPropertyValue("--goat2-icon-dark")).not.toBe("");
    }

    // The active rail tile is styled by composerControls.css (tonal tile, no side accent bar).
    const activeBtn = rail?.querySelector<HTMLButtonElement>('button[data-rail-btn][aria-pressed="true"]');
    expect(activeBtn).not.toBeNull();
    expect(activeBtn?.style.backgroundColor).toBe("");

    // Needs-you rail button keeps dimmed icon at 0.55 opacity and StatusDot at full opacity with matching rail ring.
    const statusDot = rail?.querySelector<HTMLElement>("[data-status-dot]");
    expect(statusDot).not.toBeNull();
    expect(statusDot?.style.boxShadow).toContain("--surface-bevel-outer");
    const iconWrapper = statusDot?.previousElementSibling as HTMLElement | null;
    expect(iconWrapper?.style.opacity).toBe("0.55");
  });
});

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

describe("ModelPicker single-tab UX & Favorites (GOAT 1 parity)", () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");

  it("does not auto-focus Search models on open and still supports arrow-key navigation without focusing search", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} onChange={vi.fn()} label="Thread" />
      </ProvidersProvider>,
    );

    const trigger = document.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    expect(trigger).not.toBeNull();
    act(() => {
      trigger?.focus();
      trigger?.click();
    });

    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search models"]');
    expect(search).not.toBeNull();
    expect(search?.autofocus).toBe(false);
    expect(document.activeElement).not.toBe(search);

    // ArrowDown from the open trigger moves focus cleanly into the first pickable model row.
    const rows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)")];
    expect(rows.length).toBeGreaterThanOrEqual(2);
    const downFromTrigger = keyDownEvent("ArrowDown");
    act(() => {
      trigger?.dispatchEvent(downFromTrigger);
    });
    expect(downFromTrigger.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(rows[0]);

    // ArrowDown from a rail button also moves focus cleanly to the active tab's first pickable model row.
    const openCodeRail = document.querySelector<HTMLButtonElement>('button[aria-label="OpenCode"]');
    expect(openCodeRail).not.toBeNull();
    act(() => {
      openCodeRail?.click();
      openCodeRail?.focus();
    });
    const openCodeRows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]:not(:disabled)")];
    expect(openCodeRows.length).toBeGreaterThanOrEqual(1);
    const downFromRail = keyDownEvent("ArrowDown");
    act(() => {
      openCodeRail?.dispatchEvent(downFromRail);
    });
    expect(downFromRail.defaultPrevented).toBe(true);
    expect(document.activeElement).toBe(openCodeRows[0]);
  });

  it("ignores Shift+ArrowUp and Shift+ArrowDown in Search models and on the trigger so text selection is not hijacked", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip selection={{ instanceId: "codex", model: "gpt-6.1-sol" }} onChange={vi.fn()} label="Thread" />
      </ProvidersProvider>,
    );

    const trigger = document.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]');
    expect(trigger).not.toBeNull();
    act(() => {
      trigger?.focus();
      trigger?.click();
    });

    // Shift+ArrowDown / Shift+ArrowUp from trigger must not hijack focus into model rows.
    for (const key of ["ArrowDown", "ArrowUp"]) {
      const event = keyDownEvent(key, { shiftKey: true });
      act(() => {
        trigger?.dispatchEvent(event);
      });
      expect(event.defaultPrevented).toBe(false);
      expect(document.activeElement).toBe(trigger);
    }

    // Shift+ArrowDown / Shift+ArrowUp inside Search models must not hijack native text selection.
    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search models"]');
    expect(search).not.toBeNull();
    search?.focus();
    expect(document.activeElement).toBe(search);
    for (const key of ["ArrowDown", "ArrowUp"]) {
      const event = keyDownEvent(key, { shiftKey: true });
      act(() => {
        search?.dispatchEvent(event);
      });
      expect(event.defaultPrevented).toBe(false);
      expect(document.activeElement).toBe(search);
    }
  });

  it("does not hijack ArrowUp/ArrowDown when focus is on the effort fader", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const effortRadio = document.querySelector<HTMLElement>('[data-effort-column] [role="slider"]')!;
    effortRadio.focus();
    const firstRow = document.querySelector<HTMLButtonElement>("button[data-model-row]:not(:disabled)");
    act(() => { effortRadio.dispatchEvent(keyDownEvent("ArrowUp")); });
    expect(document.activeElement).not.toBe(firstRow);
  });

  it("opens on selection.instanceId and renders ONLY that single provider tab (never concatenating other providers)", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "opencode", model: "openai/gpt-5" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const sections = [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
      el.getAttribute("data-model-section"),
    );
    expect(sections).toEqual(["opencode"]);
    expect(document.querySelector('button[aria-label="OpenCode"]')?.getAttribute("aria-pressed")).toBe("true");
    expect(document.querySelector("[data-needs-you]")).toBeNull();

    // Switching to a needs-you provider renders ONLY that provider's section + its setup strip (no Pi/Codex below it).
    const agyRail = document.querySelector<HTMLButtonElement>('button[aria-label="Antigravity (needs you)"]');
    expect(agyRail).not.toBeNull();
    act(() => {
      agyRail?.click();
    });

    const agySections = [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
      el.getAttribute("data-model-section"),
    );
    expect(agySections).toEqual(["antigravity"]);
    expect(document.querySelector('[data-needs-you="antigravity"]')).not.toBeNull();
    expect(document.querySelector('[data-model-section="pi"]')).toBeNull();
  });

  it("falls back to the first unlocked provider when selection.instanceId is unavailable", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "missing-provider", model: "missing-model" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    expect(
      [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
        el.getAttribute("data-model-section"),
      ),
    ).toEqual(["codex"]);

    // With every provider off the picker says a provider is needed (#5664): ModelPickerNoProviders.test.tsx.
  });

  it("searches across all unlocked providers when query is non-empty, and returns to active tab on clear or rail click", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "opencode", model: "openai/gpt-5" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search models"]');
    expect(search).not.toBeNull();

    // Cross-provider search matches multiple unlocked providers (e.g. "default" matches Pi, Kimi Code, Antigravity, Kilo).
    act(() => {
      setInputValue(search!, "default");
    });
    const matchedSections = [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
      el.getAttribute("data-model-section"),
    );
    expect(matchedSections).toContain("pi");
    expect(matchedSections).toContain("acp-kimi-code");
    expect(matchedSections).not.toContain("opencode");
    expect(matchedSections).not.toContain("codex");

    // Clearing search returns cleanly to the previously active single-provider tab (OpenCode).
    act(() => {
      setInputValue(search!, "");
    });
    expect(
      [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
        el.getAttribute("data-model-section"),
      ),
    ).toEqual(["opencode"]);

    // Clicking a provider rail icon while searching clears search and switches cleanly to that provider tab.
    act(() => {
      setInputValue(search!, "default");
    });
    const codexRail = document.querySelector<HTMLButtonElement>('button[aria-label="Codex"]');
    expect(codexRail).not.toBeNull();
    act(() => {
      codexRail?.click();
    });
    expect(search?.value).toBe("");
    expect(
      [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
        el.getAttribute("data-model-section"),
      ),
    ).toEqual(["codex"]);
  });

  it("opens dedicated Favorites tab even when empty, lists only starred models when populated, and updates immediately + persistently", () => {
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const favRail = document.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]');
    expect(favRail).not.toBeNull();

    // 0 favorites -> clicking ★ switches to dedicated Favorites tab with empty-state message.
    act(() => {
      favRail?.click();
    });
    expect(favRail?.getAttribute("aria-pressed")).toBe("true");
    expect(
      [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
        el.getAttribute("data-model-section"),
      ),
    ).toEqual(["favorites"]);
    expect(document.querySelector('[data-model-section="favorites"]')?.textContent).toContain(
      "Star a model to keep it here.",
    );

    // Switch to OpenCode, star "Big Pickle", switch to Codex, star "GPT-6.1 Terra".
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="OpenCode"]')?.click();
    });
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Add Big Pickle to favorites"]')?.click();
    });
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Codex"]')?.click();
    });
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Add GPT-6.1 Terra to favorites"]')?.click();
    });

    const persisted = JSON.parse(localStorage.getItem("goat2.favoriteModels") ?? "[]") as string[];
    expect(persisted).toContain(favoriteKey("opencode", "opencode/big-pickle"));
    expect(persisted).toContain(favoriteKey("codex", "gpt-6.1-terra"));

    // Click ★ Favorites -> renders ONLY starred models with their provider names.
    act(() => {
      favRail?.click();
    });
    expect(
      [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
        el.getAttribute("data-model-section"),
      ),
    ).toEqual(["favorites"]);
    const favRows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].map((b) =>
      b.textContent?.trim(),
    );
    expect(favRows).toEqual(["GPT-6.1 Terra · Codex · Personal", "Big Pickle · OpenCode"]);

    // Unstarring right inside Favorites removes the row immediately and persists.
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Remove Big Pickle from favorites"]')?.click();
    });
    expect(
      [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].map((b) =>
        b.textContent?.trim(),
      ),
    ).toEqual(["GPT-6.1 Terra · Codex · Personal"]);
    expect(JSON.parse(localStorage.getItem("goat2.favoriteModels") ?? "[]")).toEqual([
      favoriteKey("codex", "gpt-6.1-terra"),
    ]);

    // Unstarring the last favorite immediately transitions to the empty-state message (without bouncing tabs).
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Remove GPT-6.1 Terra from favorites"]')?.click();
    });
    expect(favRail?.getAttribute("aria-pressed")).toBe("true");
    expect(document.querySelector('[data-model-section="favorites"]')?.textContent).toContain(
      "Star a model to keep it here.",
    );
  });

  it("filters locked-out providers out of Favorites and cross-provider search", () => {
    localStorage.setItem(
      "goat2.favoriteModels",
      JSON.stringify([favoriteKey("codex", "gpt-6.1-terra"), favoriteKey("opencode", "opencode/big-pickle")]),
    );
    __resetFavoritesCacheForTests();

    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
          locked={{ driver: "codex", acpAgentId: null }}
        />
      </ProvidersProvider>,
    );

    // Favorites shows only unlocked Codex favorite, never locked-out OpenCode favorite.
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]')?.click();
    });
    const favRows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].map((b) =>
      b.textContent?.trim(),
    );
    expect(favRows).toEqual(["GPT-6.1 Terra · Codex · Personal"]);

    // Cross-provider search never returns locked-out OpenCode models.
    const search = document.querySelector<HTMLInputElement>('input[aria-label="Search models"]');
    act(() => {
      setInputValue(search!, "Composer");
    });
    expect(document.querySelectorAll("[data-model-section]").length).toBe(0);
    expect(document.querySelector("[data-model-list]")?.textContent).toContain("No model matches.");

    // Clicking Favorites while searching clears query and switches back to Favorites.
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]')?.click();
    });
    expect(search?.value).toBe("");
    expect(
      [...document.querySelectorAll<HTMLElement>("[data-model-section]")].map((el) =>
        el.getAttribute("data-model-section"),
      ),
    ).toEqual(["favorites"]);
  });
});

describe("ModelChip cross-provider handoff (G16)", () => {
  const withHandoff = (list: ServerProviderEntry[], disabledIds: ReadonlySet<string> = new Set()): ServerProviderEntry[] =>
    list.map((entry) => {
      const { message: _drop, ...probeRest } = entry.probe;
      return {
        ...entry,
        capabilities: {
          ...entry.capabilities,
          sessions: {
            ...entry.capabilities.sessions,
            supportsProviderSwitchingViaHandoff: !disabledIds.has(entry.instanceId),
          },
        },
        ...(entry.instanceId === "claudeAgent"
          ? {
              probe: {
                ...probeRest,
                status: "ready" as const,
                auth: { status: "authenticated" as const },
              },
            }
          : {}),
      };
    });

  it("unlocks eligible enabled providers on a started thread when handoff is enabled, shows crisp neutral hint, and calls onPick", () => {
    const entries = withHandoff(demoProviderEntries("2026-11-30T11:55:00.000Z"), new Set(["pi"]));
    const onPick = vi.fn();

    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={onPick}
          onClose={vi.fn()}
          locked={{ driver: "codex", acpAgentId: null, handoff: true }}
        />
      </ProvidersProvider>,
    );

    // Current provider tab does not show handoff hint.
    expect(document.querySelector("[data-handoff-hint]")).toBeNull();

    // Eligible other provider (Claude) is unlocked on the rail and its models are clickable.
    const claudeRail = document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]');
    expect(claudeRail).not.toBeNull();
    expect(claudeRail?.hasAttribute("data-locked-out")).toBe(false);
    act(() => {
      claudeRail?.click();
    });

    const hint = document.querySelector<HTMLElement>("[data-handoff-hint]");
    expect(hint?.textContent).toBe("Context carries on next message");

    const claudeRows = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")];
    expect(claudeRows.length).toBeGreaterThanOrEqual(1);
    expect(claudeRows[0]?.disabled).toBe(false);
    act(() => {
      claudeRows[0]?.click();
    });
    expect(onPick).toHaveBeenCalledWith({ instanceId: "claudeAgent", model: "claude-opus-5-5" });

    // A provider that does not support handoff (Pi) stays disabled on the rail with a clear mid-thread reason.
    const piRail = document.querySelector<HTMLButtonElement>('button[data-locked-out][aria-label*="Pi"]');
    expect(piRail).not.toBeNull();
    expect(piRail?.getAttribute("aria-label")).toContain("does not support switching mid-thread");
  });

  it("keeps other providers disabled on a started thread when providerHandoff is false", () => {
    const entries = withHandoff(demoProviderEntries("2026-11-30T11:55:00.000Z"));
    const onPick = vi.fn();

    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={onPick}
          onClose={vi.fn()}
          locked={{ driver: "codex", acpAgentId: null }}
        />
      </ProvidersProvider>,
    );

    const claudeRail = document.querySelector<HTMLButtonElement>('button[data-locked-out][aria-label*="Claude"]');
    expect(claudeRail).not.toBeNull();
    expect(claudeRail?.getAttribute("aria-label")).toContain("Start a new thread to switch providers.");
    expect(document.querySelector("[data-handoff-hint]")).toBeNull();
  });

  it("shows restrained neutral handoffReady status when staged and never while applying or errored", () => {
    const entries = withHandoff(demoProviderEntries("2026-11-30T11:55:00.000Z"));

    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip
          selection={{ instanceId: "claudeAgent", model: "claude-opus-5-5" }}
          onChange={vi.fn()}
          label="Thread"
          handoffReady
        />
      </ProvidersProvider>,
    );

    const ready = document.querySelector<HTMLElement>("[data-handoff-ready]");
    expect(ready?.textContent).toBe("Context carries on next message");
    expect(document.body.textContent).not.toContain("Applying model");

    cleanup?.();
    cleanup = null;

    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelChip
          selection={{ instanceId: "claudeAgent", model: "claude-opus-5-5" }}
          onChange={vi.fn()}
          label="Thread"
          applying
          handoffReady
        />
      </ProvidersProvider>,
    );

    expect(document.querySelector("[data-handoff-ready]")).toBeNull();
    expect(document.body.textContent).toContain("Applying model…");
  });

  it("shows next-turn handoff hint in the picker when a turn is active (never claims a click stops the turn)", () => {
    const entries = withHandoff(demoProviderEntries("2026-11-30T11:55:00.000Z"));
    render(
      <ProvidersProvider port={makePort(entries)}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={vi.fn()}
          onClose={vi.fn()}
          locked={{ driver: "codex", acpAgentId: null, handoff: true }}
          switchingStopsTurn
        />
      </ProvidersProvider>,
    );

    const claudeRail = document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]');
    act(() => {
      claudeRail?.click();
    });
    const hint = document.querySelector<HTMLElement>("[data-handoff-hint]");
    expect(hint?.textContent).toBe("Applies on next turn · Context carries on next message");
  });
});
