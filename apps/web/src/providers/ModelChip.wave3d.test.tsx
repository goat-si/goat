// @vitest-environment jsdom
// Wave 3D Recessed Precision regression guards covering:
// - EffortSegmentedControl radiogroup keyboard nav, IME guard, aria-disabled retention & description
// - ModelCapabilityPills borderless 12px tabular-nums context + hover-reveal modalities
// - ProviderLoginBadge calm inline dot + text (zero border/pill box)
// - ModelPicker tonal rail, 28x28 tiles, outer-corner StatusDot, hover-reveal star, zero sliders
// - Runtime mode / ComposerTriggerMenu / CodexArtifactTemplateCard / Thread Details anti-slop & 12px invariants
import fs from "node:fs";
import path from "node:path";
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { EffortSegmentedControl, ModelCapabilityPills, ProviderLoginBadge } from "./ModelCatalogBadges.tsx";
import { ModelPicker } from "./ModelChip.tsx";
import { ProvidersProvider } from "./context.tsx";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

async function mount(element: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    unmount: async () => {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
}

function readWebSrc(relPath: string): string {
  return fs.readFileSync(path.resolve(import.meta.dirname, "..", relPath), "utf8");
}

describe("Wave 3D Recessed Precision — Model Picker, Effort, Runtime Mode & Thread Details", () => {
  it("drives EffortSegmentedControl via ArrowLeft/ArrowRight/Home/End, honors IME composition, and blocks writes when disabled", async () => {
    const onSelect = vi.fn();
    const steps = [
      { id: "low", label: "Low", description: "Fast responses" },
      { id: "medium", label: "Medium", description: "Balanced reasoning" },
      { id: "high", label: "High", description: "Deeper analysis" },
      { id: "xhigh", label: "Max", description: "Maximum reasoning depth" },
    ];
    const view = await mount(
      <EffortSegmentedControl
        steps={steps}
        selectedIndex={1}
        ariaLabel="Reasoning effort"
        onSelect={onSelect}
      />,
    );

    const group = view.container.querySelector<HTMLElement>('[role="radiogroup"]')!;
    const radios = [...view.container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(radios).toHaveLength(4);
    expect(radios[1]?.getAttribute("aria-checked")).toBe("true");
    expect(radios[1]?.tabIndex).toBe(0);
    expect(radios[0]?.tabIndex).toBe(-1);

    // ArrowRight selects next step and moves focus.
    radios[1]?.focus();
    await act(async () => {
      group.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith("high");
    expect(document.activeElement).toBe(radios[2]);

    // End jumps to last step; Home jumps to first.
    await act(async () => {
      group.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith("xhigh");
    await act(async () => {
      group.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    expect(onSelect).toHaveBeenLastCalledWith("low");

    // IME composing keydown is ignored.
    onSelect.mockClear();
    await act(async () => {
      const imeEvent = new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true });
      Object.defineProperty(imeEvent, "isComposing", { value: true });
      group.dispatchEvent(imeEvent);
    });
    expect(onSelect).not.toHaveBeenCalled();

    await view.unmount();

    // Disabled state uses aria-disabled (keeps focusable) and blocks both click and keyboard mutations/focus moves.
    const disabledSelect = vi.fn();
    const disabledView = await mount(
      <EffortSegmentedControl
        steps={steps}
        selectedIndex={2}
        ariaLabel="Reasoning effort"
        disabled
        onSelect={disabledSelect}
      />,
    );
    const disabledGroup = disabledView.container.querySelector<HTMLElement>('[role="radiogroup"]')!;
    const disabledRadios = [...disabledView.container.querySelectorAll<HTMLButtonElement>('[role="radio"]')];
    expect(disabledRadios[2]?.disabled).toBe(false);
    expect(disabledRadios[2]?.getAttribute("aria-disabled")).toBe("true");
    disabledRadios[2]?.focus();
    await act(async () => {
      disabledGroup.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(disabledRadios[2]);
    await act(async () => {
      disabledRadios[0]?.click();
    });
    expect(disabledSelect).not.toHaveBeenCalled();
    await disabledView.unmount();

    // Clamping at boundaries: ArrowRight at Max does not wrap back to Low.
    const clampSelect = vi.fn();
    const clampView = await mount(
      <EffortSegmentedControl
        steps={steps}
        selectedIndex={3}
        ariaLabel="Reasoning effort"
        onSelect={clampSelect}
      />,
    );
    const clampGroup = clampView.container.querySelector<HTMLElement>('[role="radiogroup"]')!;
    await act(async () => {
      clampGroup.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(clampSelect).not.toHaveBeenCalled();
    await clampView.unmount();
  });

  it("renders borderless 12px tabular-nums context window and borderless hover-reveal modalities without pill boxes", async () => {
    const model: ServerProviderModel = {
      slug: "claude-opus-5-5",
      name: "Claude Opus 5.5",
      isCustom: false,
      capabilities: {
        contextWindowTokens: 1_000_000,
        inputModalities: { image: true, video: true, pdf: true },
      },
    };
    const view = await mount(<ModelCapabilityPills model={model} />);
    const ctx = view.container.querySelector<HTMLElement>('[data-model-cap="ctx"]')!;
    expect(ctx.textContent).toBe("1M");
    expect(ctx.style.fontSize).toBe("12px");
    expect(ctx.style.backgroundColor).toBe("");
    expect(ctx.style.border).toBe("");

    const modalities = view.container.querySelector<HTMLElement>("[data-model-cap-modalities]")!;
    expect(modalities).not.toBeNull();
    const vid = view.container.querySelector<HTMLElement>('[data-model-cap="vid"]')!;
    expect(vid.style.fontSize).toBe("12px");
    expect(vid.style.backgroundColor).toBe("");
    await view.unmount();

    const entry: ServerProviderEntry = demoProviderEntries("2026-12-18T00:00:00Z")[0]!;
    const badgeView = await mount(<ProviderLoginBadge entry={entry} />);
    const badgeInner = badgeView.container.querySelector<HTMLElement>("[data-provider-login-badge] > span")!;
    expect(badgeInner.style.boxShadow).toBe("");
    expect(badgeInner.style.backgroundColor).toBe("");
    expect(badgeInner.style.fontSize).toBe("12px");
    await badgeView.unmount();
  });

  it("renders ModelPicker with tonal rail, 28x28 tiles, outer-corner StatusDot, hover-reveal stars, and footer EffortRow", async () => {
    const entries = demoProviderEntries("2026-12-18T00:00:00Z");
    const port: HostProviderPort = {
      subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
        listener(entries);
        return () => {};
      },
      onRefused: () => () => {},
      watchState: () => () => {},
      call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
    } as unknown as HostProviderPort;
    const onPick = vi.fn();
    const view = await mount(
      <ProvidersProvider port={port}>
        <ModelPicker
          entries={entries}
          selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
          width={406}
          onPick={onPick}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    const rail = view.container.querySelector<HTMLElement>("[data-model-rail]")!;
    expect(rail.style.borderRight).toBe("");
    expect(rail.style.backgroundColor).toContain("--surface-bevel-outer");

    const railTile = rail.querySelector<HTMLButtonElement>("[data-rail-btn]")!;
    expect(railTile.style.width).toBe("28px");
    expect(railTile.style.height).toBe("28px");
    expect(railTile.style.borderRadius).toBe("8px");

    const statusDot = rail.querySelector<HTMLElement>("[data-status-dot]")!;
    expect(statusDot.style.right).toBe("2px");
    expect(statusDot.style.top).toBe("2px");

    // Zero chunky sliders in the model picker; segmented EffortRow sits in footer.
    expect(view.container.querySelector('input[type="range"], [data-effort-column]')).toBeNull();
    expect(view.container.querySelector('[data-effort-row] [role="radiogroup"]')).not.toBeNull();

    // Unstarred rows carry data-model-fav="false" for pure CSS hover reveal.
    expect(view.container.querySelectorAll('[data-model-fav="false"]').length).toBeGreaterThan(0);

    // ArrowUp/ArrowDown while focused on Speed row keeps focus on Speed button and never jumps to model list.
    const fastBtn = [...view.container.querySelectorAll<HTMLButtonElement>("[data-speed-row] button")].find(
      (btn) => btn.textContent?.includes("Fast"),
    )!;
    expect(fastBtn).toBeDefined();
    fastBtn.focus();
    await act(async () => {
      fastBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
      fastBtn.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    });
    expect(document.activeElement).toBe(fastBtn);
    expect(onPick).not.toHaveBeenCalled();

    await view.unmount();
  });

  it("eliminates AI-slop icons (Sparkles/Bot/Rocket), legacy redesign: classes, and paper-receipt borders across Wave 3D surfaces", () => {
    const runtimeCfg = readWebSrc("components/chat/runtimeModeConfig.ts");
    expect(runtimeCfg).not.toContain("SparklesIcon");
    expect(runtimeCfg).toContain("SlidersHorizontalIcon");

    const footerCtrl = readWebSrc("components/chat/ComposerFooterControls.tsx");
    expect(footerCtrl).not.toContain("BotIcon");
    expect(footerCtrl).toContain("CheckIcon");
    expect(footerCtrl).toContain("grid-cols-[16px_minmax(0,1fr)_16px]");

    const triggerMenu = readWebSrc("composer/ComposerTriggerMenu.tsx");
    expect(triggerMenu).not.toContain("SparklesIcon");
    expect(triggerMenu).not.toContain("BotIcon");

    const artifactCard = readWebSrc("components/chat/CodexArtifactTemplateCard.tsx");
    expect(artifactCard).not.toContain("SparklesIcon");
    expect(artifactCard).not.toContain("text-2xs");

    for (const rel of [
      "components/chat/ModelListRow.tsx",
      "components/chat/ModelPickerContent.tsx",
      "components/chat/ModelPickerSidebar.tsx",
      "components/chat/TraitsPicker.tsx",
      "components/chat/ThreadDetailsControl.tsx",
    ]) {
      const src = readWebSrc(rel);
      expect(src, `${rel} still has legacy redesign: classes`).not.toContain("redesign:");
      expect(src, `${rel} still references redesignEnabled`).not.toContain("redesignEnabled");
    }

    const detailsControl = readWebSrc("components/chat/ThreadDetailsControl.tsx");
    expect(detailsControl).not.toContain("transition-[box-shadow");

    const detailsSection = readWebSrc("components/chat/ThreadDetailsSection.tsx");
    expect(detailsSection).not.toContain("border-t");
    expect(detailsSection).not.toContain("text-2xs");

    const telemetry = readWebSrc("components/chat/ThreadDetailsTelemetry.tsx");
    expect(telemetry).not.toContain("animate-pulse");
    expect(telemetry).not.toContain("text-[11px]");
    expect(telemetry).toContain("strokeWidth = 1.5");
    expect(telemetry).not.toContain("rounded-full border");

    const prRows = readWebSrc("components/chat/ThreadDetailsPrRows.tsx");
    expect(prRows).not.toContain("text-[10px]");

    const agentsSection = readWebSrc("agents/V1AgentsDetailsSection.tsx");
    expect(agentsSection).not.toContain("BotIcon");
    expect(agentsSection).not.toContain("RocketIcon");
    expect(agentsSection).toContain("HistoryIcon");
    expect(agentsSection).toContain("LayersIcon");
    expect(agentsSection).not.toContain("text-2xs");
    expect(agentsSection).not.toContain("text-[10px]");
  });
});
