// @vitest-environment jsdom
// Wave 3D Recessed Precision regression guards covering:
// - ModelCapabilityPills borderless 12px tabular-nums context + hover-reveal modalities
// - ProviderLoginBadge calm inline dot + text (zero border/pill box)
// - The v23 3-column ModelPicker: rail, raised card with dropdown footer, vertical fader, no check marks
// - Runtime mode / ComposerTriggerMenu / CodexArtifactTemplateCard / Thread Details anti-slop & 12px invariants
import fs from "node:fs";
import path from "node:path";
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { ModelCapabilityPills, ProviderLoginBadge } from "./ModelCatalogBadges.tsx";
import { ModelPicker } from "./ModelPickerPanel.tsx";
import { ProvidersProvider } from "./context.tsx";
import { setProvidersOpener } from "./navigation.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// The picker offers + and setup buttons only where Settings can open (Workspace installs the opener).
beforeAll(() => setProvidersOpener(() => {}));
afterAll(() => setProvidersOpener(null));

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

  it("renders the v23 3-column picker: scrolling rail with + anchored, one raised card with a dropdown footer, a vertical fader and no check marks", async () => {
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
          width={420}
          onPick={onPick}
          onClose={vi.fn()}
        />
      </ProvidersProvider>,
    );

    // Fixed silhouette: the tray holds rail, raised card and fader at a fixed size.
    const tray = view.container.querySelector<HTMLElement>("[data-model-tray]")!;
    expect(tray.style.width).toBe("420px");
    expect(tray.style.height).toBe("360px");
    expect([...tray.children].map((c) => [c.hasAttribute("data-model-rail"), c.hasAttribute("data-model-hero"), c.hasAttribute("data-effort-column")]))
      .toEqual([[true, false, false], [false, true, false], [false, false, true]]);

    // Rail: no divider or side accent; providers scroll, + stays outside the scroller at the bottom.
    const rail = view.container.querySelector<HTMLElement>("[data-model-rail]")!;
    expect(rail.style.borderRight).toBe("");
    expect(rail.querySelector("[data-model-rail-scroll] [data-rail-add]")).toBeNull();
    expect(rail.lastElementChild?.hasAttribute("data-rail-add")).toBe(true);
    const statusDot = rail.querySelector<HTMLElement>("[data-status-dot]")!;
    expect(statusDot.style.right).toBe("2px");
    expect(statusDot.style.top).toBe("2px");

    // The selected row has no check mark; unstarred rows keep data-model-fav="false" for the CSS hover reveal.
    const selected = view.container.querySelector<HTMLElement>('[data-model-row-item][data-selected="true"]')!;
    expect(selected.querySelector("svg path[d^='M20 6']")).toBeNull();
    expect(selected.querySelector("[data-check-glyph]")).toBeNull();
    expect(view.container.querySelectorAll('[data-model-fav="false"]').length).toBeGreaterThan(0);

    // Footer: speed and the other options are dropdowns, no switches or segmented pills.
    const footer = view.container.querySelector<HTMLElement>("[data-model-hero] [data-model-footer]")!;
    expect(footer.querySelector('[role="switch"], [role="radiogroup"]')).toBeNull();
    const speed = footer.querySelector<HTMLButtonElement>("[data-speed-dropdown]")!;
    expect(speed.textContent).toContain("Standard");

    // The fader is one vertical slider; no range input anywhere.
    const fader = view.container.querySelector<HTMLElement>('[data-effort-column] [role="slider"]')!;
    expect(fader.getAttribute("aria-orientation")).toBe("vertical");
    expect(fader.getAttribute("aria-valuetext")).toBe("High");
    expect(view.container.querySelector('input[type="range"]')).toBeNull();

    // Arrow keys on the speed dropdown open its menu and never jump to the model list or pick anything.
    speed.focus();
    await act(async () => {
      speed.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true, cancelable: true }));
    });
    const menu = footer.querySelector<HTMLElement>("[data-footer-dropdown-menu]")!;
    expect(menu).not.toBeNull();
    expect(document.activeElement?.getAttribute("data-choice-row")).toBe("default");
    expect(onPick).not.toHaveBeenCalled();
    const fast = menu.querySelector<HTMLButtonElement>('[data-choice-row="fast"]')!;
    await act(async () => fast.click());
    expect(onPick).toHaveBeenCalledWith(expect.objectContaining({ options: expect.arrayContaining([{ id: "serviceTier", value: "fast" }]) }));
    expect(footer.querySelector("[data-footer-dropdown-menu]")).toBeNull();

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
