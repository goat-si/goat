// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip, ModelPicker, type Selection } from "./ModelChip.tsx";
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
  options: { isComposing?: boolean; keyCode?: number; bubbles?: boolean; cancelable?: boolean } = {},
): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key,
    isComposing: options.isComposing ?? false,
    bubbles: options.bubbles ?? true,
    cancelable: options.cancelable ?? true,
  });
  if (options.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: options.keyCode, configurable: true });
  }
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
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  vi.restoreAllMocks();
});

describe("ModelChip IME guards (W7-3c)", () => {
  const entries = demoProviderEntries("2026-11-30T11:55:00.000Z");
  const initialSelection: Selection = { instanceId: "codex", model: "gpt-6.1-sol" };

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
  it("uses :root CSS tokens for StatusDot, error alert, effort thumb shadow, switch thumb shadow, and NeedsYouPanel failure", async () => {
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

    // StatusDot on rail providers that need sign-in / repair.
    const statusDot = document.querySelector<HTMLElement>("[data-status-dot]");
    expect(statusDot).not.toBeNull();
    expect(statusDot?.style.backgroundColor).toBe("var(--goat2-danger, #D83A3A)");

    // EffortColumn slider thumb shadow token.
    const effortThumb = document.querySelector<HTMLElement>('[data-effort-column] [style*="--goat2-effort-thumb"]');
    expect(effortThumb).not.toBeNull();
    expect(effortThumb?.style.boxShadow).toBe("var(--goat2-shadow-effort-thumb)");

    // TraitSwitch thumb shadow token.
    const switchBtn = document.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Cyber Access"]');
    const switchThumb = switchBtn?.querySelector<HTMLElement>("span") ?? null;
    expect(switchThumb).not.toBeNull();
    expect(switchThumb?.style.boxShadow).toBe("var(--goat2-shadow-switch-thumb)");

    // NeedsYouPanel failure alert uses --goat2-danger token.
    const signInBtn = document.querySelector<HTMLButtonElement>('[data-needs-you] button');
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

  it("defines the 3 ModelChip tokens in :root with exact values, no html.dark overrides, and zero raw non-fallback hexes in ModelChip.tsx", () => {
    const appCss = readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";

    expect(rootBlock).toContain("--goat2-danger: #D83A3A;");
    expect(rootBlock).toContain(
      "--goat2-shadow-effort-thumb: #0000001A 0px 4px 6px -1px, #0000001A 0px 2px 4px -2px, #00000014 0px 0px 0px 1px;",
    );
    expect(rootBlock).toContain("--goat2-shadow-switch-thumb: #0000000D 0px 1px 2px;");

    expect(darkBlock).not.toContain("--goat2-danger:");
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

    // Active rail button uses --goat2-popover-selected (distinct from #282828 --goat2-popover in dark mode).
    const activeBtn = rail?.querySelector<HTMLButtonElement>('button[aria-pressed="true"]');
    expect(activeBtn).not.toBeNull();
    expect(activeBtn?.style.backgroundColor).toBe("var(--goat2-popover-selected, #EDEDED)");

    // Needs-you rail button keeps dimmed icon at 0.55 opacity and StatusDot at full opacity with matching ring.
    const statusDot = rail?.querySelector<HTMLElement>("[data-status-dot]");
    expect(statusDot).not.toBeNull();
    expect(statusDot?.style.boxShadow).toContain("var(--goat2-popover, #FFFFFF)");
    const iconWrapper = statusDot?.previousElementSibling as HTMLElement | null;
    expect(iconWrapper?.style.opacity).toBe("0.55");
  });
});
