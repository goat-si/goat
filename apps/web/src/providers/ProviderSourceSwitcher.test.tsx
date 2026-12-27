// @vitest-environment jsdom
// Aside 3-column ModelPicker: brand rail icon, dynamic connected-source switcher, cross-source search,
// Ultrabrowse top fader stop with data-ultra, and Standard / Fast / Ultrafast footer speed dropdown.
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { asideIcon } from "@goat2/provider-icons";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { accountsTestHost, click, type } from "./__tests__/accountsTestHost.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { modelMatchesProviderSource, resolveActiveProviderSource } from "./ProviderSourceSwitcher.tsx";
import type { Selection } from "./defaultSelection.ts";
import type { ProviderModelSource, ServerProviderEntry, ServerProviderModel } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-27T00:00:00.000Z";

function asideSources(): ProviderModelSource[] {
  return [
    { id: "opencodex", label: "Opencodex", available: true },
    { id: "aside-free", label: "Aside Free", remainingPercent: 100, available: true },
    { id: "chatgpt", label: "ChatGPT", status: "Expired", available: false },
  ];
}

function asideModels(): ServerProviderModel[] {
  return [
    {
      slug: "opencodex/gpt-5.4",
      name: "GPT-5.4",
      subProvider: "Opencodex",
      isCustom: false,
      isDefault: true,
      capabilities: {
        optionDescriptors: [
          {
            id: "reasoningEffort",
            label: "Reasoning",
            type: "select",
            role: "reasoning",
            options: [
              { id: "low", label: "Low" },
              { id: "medium", label: "Medium", isDefault: true },
              { id: "high", label: "High" },
              { id: "ultrabrowse", label: "Ultrabrowse" },
            ],
          },
          {
            id: "serviceTier",
            label: "Speed",
            type: "select",
            options: [
              { id: "standard", label: "Standard", isDefault: true },
              { id: "fast", label: "Fast" },
              { id: "ultrafast", label: "Ultrafast" },
            ],
          },
        ],
      },
    },
    {
      slug: "opencodex/codex-mini",
      name: "Codex Mini",
      subProvider: "Opencodex",
      isCustom: false,
      capabilities: null,
    },
    {
      slug: "aside/normal",
      name: "Aside Normal",
      subProvider: "Aside Free",
      isCustom: false,
      capabilities: null,
    },
    {
      slug: "aside/deep",
      name: "Aside Deep",
      subProvider: "Aside Free",
      isCustom: false,
      capabilities: null,
    },
  ];
}

function makeAsideEntry(overrides?: {
  sources?: ProviderModelSource[];
  models?: ServerProviderModel[];
}): ServerProviderEntry {
  return {
    instanceId: "aside",
    driver: "aside",
    enabled: true,
    capabilities: demoProviderEntries(AT)[0]!.capabilities,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", label: "Aside" },
      models: overrides?.models ?? asideModels(),
      providerSources: overrides?.sources ?? asideSources(),
      checkedAt: AT,
    },
  };
}

let host: ReturnType<typeof accountsTestHost>;
beforeEach(() => {
  host = accountsTestHost([makeAsideEntry()]);
});
afterEach(() => {
  host.unmount();
});

const $ = (selector: string) => document.querySelector<HTMLElement>(selector);
const $$ = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];
const rowNames = () => $$("[data-model-row]").map((el) => el.textContent?.trim());

function show(selection: Selection, entries: ServerProviderEntry[] = [makeAsideEntry()]) {
  const onPick = vi.fn();
  host.render(
    <ModelPicker
      entries={entries}
      selection={selection}
      width={420}
      accountScope="thread"
      onPick={onPick}
      onClose={vi.fn()}
    />,
  );
  return onPick;
}

describe("Aside ModelPicker dynamic provider sources", () => {
  it("renders the Aside rail icon and top-right ProviderSourceSwitcherPill, and filters models when switching sources", async () => {
    show({ instanceId: "aside", model: "opencodex/gpt-5.4" });

    // Aside brand mark on the provider rail
    const railPath = $('[data-rail-provider="aside"] svg path');
    expect(railPath?.getAttribute("d")).toBe(asideIcon.paths[0]?.d);

    // Default active source matches selected model ("Opencodex")
    const pill = $("[data-provider-source-pill]");
    expect(pill).not.toBeNull();
    expect(pill?.querySelector("[data-dot]")?.getAttribute("data-dot")).toBe("green");
    expect(pill?.querySelector("[data-account-pill-name]")?.textContent).toBe("Opencodex");
    expect(rowNames()).toEqual(["GPT-5.4", "Codex Mini"]);

    // Open source menu: shows available sources + disabled expired ChatGPT
    await click(pill);
    const menu = $("[data-provider-source-menu]");
    expect(menu).not.toBeNull();

    const chatgptBtn = $('[data-provider-source-row="chatgpt"] [role="menuitemradio"]') as HTMLButtonElement | null;
    expect(chatgptBtn?.disabled).toBe(true);
    expect(chatgptBtn?.querySelector("[data-dot]")?.getAttribute("data-dot")).toBe("amber");
    expect(chatgptBtn?.querySelector("svg")).not.toBeNull();
    expect(chatgptBtn?.textContent).toContain("ChatGPT");
    expect(chatgptBtn?.textContent).toContain("Expired");

    const asideFreeBtn = $('[data-provider-source-row="aside-free"] [role="menuitemradio"]') as HTMLButtonElement | null;
    expect(asideFreeBtn?.disabled).toBe(false);
    expect(asideFreeBtn?.textContent).toContain("Aside Free");
    expect(asideFreeBtn?.textContent).toContain("100%");

    // Switching to Aside Free updates the pill and filters the model list
    await click(asideFreeBtn);
    expect($("[data-provider-source-menu]")).toBeNull();
    expect(document.activeElement).toBe($("[data-provider-source-pill]"));
    expect($("[data-provider-source-pill] [data-account-pill-name]")?.textContent).toBe("Aside Free");
    expect($("[data-provider-source-pill] [data-account-left]")?.textContent).toBe("100%");
    expect(rowNames()).toEqual(["Aside Normal", "Aside Deep"]);
  });

  it("keeps cross-source search working across all connected sources and returns focus on Escape", async () => {
    show({ instanceId: "aside", model: "aside/normal" });
    expect(rowNames()).toEqual(["Aside Normal", "Aside Deep"]);

    // Escape closes source menu and restores focus to pill
    await click($("[data-provider-source-pill]"));
    expect($("[data-provider-source-menu]")).not.toBeNull();
    const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    await act(async () => {
      document.activeElement?.dispatchEvent(esc);
    });
    expect(esc.defaultPrevented).toBe(true);
    expect($("[data-provider-source-menu]")).toBeNull();
    expect(document.activeElement).toBe($("[data-provider-source-pill]"));

    // Search "opencodex" finds Opencodex models with their subProvider label even while Aside Free is active
    const search = $("[data-model-search] input");
    await type(search, "opencodex");
    expect(rowNames()).toEqual(["GPT-5.4 · Opencodex", "Codex Mini · Opencodex"]);

    // Picking a model from cross-source search syncs the active source so clearing search stays on its source
    await click($$("[data-model-row]")[0]!);
    await type(search, "");
    expect($("[data-provider-source-pill]")?.textContent).toContain("Opencodex");
    expect(rowNames()).toEqual(["GPT-5.4", "Codex Mini"]);

    // Search "aside" finds models across all connected sources under Aside
    await type(search, "aside");
    expect(rowNames()).toEqual([
      "GPT-5.4 · Opencodex",
      "Codex Mini · Opencodex",
      "Aside Normal · Aside Free",
      "Aside Deep · Aside Free",
    ]);
  });

  it("renders Ultrabrowse at the top of the vertical effort fader with data-ultra and Standard / Fast / Ultrafast in the footer speed dropdown", async () => {
    const onPick = show({
      instanceId: "aside",
      model: "opencodex/gpt-5.4",
      options: [{ id: "reasoningEffort", value: "ultrabrowse" }],
    });

    const slider = $('[data-effort-slider="vertical"]');
    expect(slider).not.toBeNull();
    expect(slider?.hasAttribute("data-ultra")).toBe(true);
    expect(slider?.getAttribute("aria-valuemax")).toBe("3");
    expect(slider?.getAttribute("aria-valuenow")).toBe("3");
    const stops = $$('[data-effort-slider="vertical"] [data-effort-slider-stop]');
    expect(stops.map((s) => s.getAttribute("data-effort-slider-stop"))).toEqual([
      "low",
      "medium",
      "high",
      "ultrabrowse",
    ]);
    expect(stops.at(-1)?.hasAttribute("data-current")).toBe(true);

    // Non-ultra step clears data-ultra
    const onPickMedium = show({
      instanceId: "aside",
      model: "opencodex/gpt-5.4",
      options: [{ id: "reasoningEffort", value: "medium" }],
    });
    expect($('[data-effort-slider="vertical"]')?.hasAttribute("data-ultra")).toBe(false);

    // Footer speed dropdown renders Standard / Fast / Ultrafast
    await click($("[data-speed-dropdown]"));
    const speedRows = $$('[data-footer-dropdown-menu] [data-choice-row]');
    expect(speedRows.map((r) => r.getAttribute("data-choice-row"))).toEqual([
      "standard",
      "fast",
      "ultrafast",
    ]);
    expect(speedRows.map((r) => r.textContent?.trim())).toEqual([
      "Standard",
      "Fast",
      "Ultrafast",
    ]);
    await click($('[data-footer-dropdown-menu] [data-choice-row="ultrafast"]'));
    expect(onPickMedium).toHaveBeenCalledWith(
      expect.objectContaining({
        instanceId: "aside",
        model: "opencodex/gpt-5.4",
        options: expect.arrayContaining([{ id: "serviceTier", value: "ultrafast" }]),
      }),
    );
  });

  it("falls back to all models when a malformed catalog omits subProvider and slug prefixes on an available source", () => {
    const malformed = makeAsideEntry({
      sources: [{ id: "opencodex", label: "Opencodex", available: true }],
      models: [
        { slug: "plain-model-a", name: "Plain A", isCustom: false, capabilities: null },
        { slug: "plain-model-b", name: "Plain B", isCustom: false, capabilities: null },
      ],
    });
    show({ instanceId: "aside", model: "plain-model-a" }, [malformed]);
    expect(rowNames()).toEqual(["Plain A", "Plain B"]);
  });

  it("resolves active source and matches models cleanly via pure helpers", () => {
    const entry = makeAsideEntry();
    expect(resolveActiveProviderSource(entry, "aside/normal", null)?.id).toBe("aside-free");
    expect(resolveActiveProviderSource(entry, "aside/normal", "opencodex")?.id).toBe("opencodex");
    expect(resolveActiveProviderSource(entry, null, null)?.id).toBe("opencodex");

    const allUnavailable = makeAsideEntry({
      sources: [{ id: "chatgpt", label: "ChatGPT", status: "Expired", available: false }],
    });
    expect(resolveActiveProviderSource(allUnavailable, null, null)?.id).toBe("chatgpt");

    const byPrefix: ServerProviderModel = {
      slug: "opencodex/o3",
      name: "o3",
      isCustom: false,
      capabilities: null,
    };
    expect(modelMatchesProviderSource(byPrefix, asideSources()[0]!)).toBe(true);
    expect(modelMatchesProviderSource(byPrefix, asideSources()[1]!)).toBe(false);
  });
});
