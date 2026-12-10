// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { ComposerExtraOptions, ModelCapabilityPills, ProviderLoginBadge } from "./ModelCatalogBadges.tsx";
import type { ServerProviderEntry, ServerProviderModel } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeEntry(overrides: Partial<ServerProviderEntry["probe"]> = {}): ServerProviderEntry {
  return {
    instanceId: "claudeAgent",
    driver: "claudeAgent",
    enabled: true,
    showInteractionModeToggle: true,
    planMode: { supported: true },
    capabilities: {} as ServerProviderEntry["capabilities"],
    config: [],
    environment: [],
    probe: {
      installed: true,
      version: "2.1.0",
      status: "ready",
      auth: { status: "authenticated", loginState: "signed_in", source: "subscription_oauth" },
      models: [],
      catalogFreshness: "live",
      checkedAt: "2026-12-11T00:00:00Z",
      ...overrides,
    },
  };
}

async function mount(element: ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(element);
  });
  return {
    container,
    rerender: async (next: ReactElement) => {
      await act(async () => {
        root.render(next);
      });
    },
    unmount: async () => {
      await act(async () => {
        root.unmount();
      });
      container.remove();
    },
  };
}

describe("ModelCatalogBadges", () => {
  it("renders 5-state login badges, planRequired override, and cached freshness cue", async () => {
    const view = await mount(<ProviderLoginBadge entry={makeEntry()} />);
    expect(view.container.querySelector('[data-provider-login-badge="signed_in"]')?.textContent).toContain("Signed in");
    expect(view.container.querySelector('[data-catalog-freshness="cached"]')).toBeNull();

    await view.rerender(
      <ProviderLoginBadge
        entry={makeEntry({
          status: "warning",
          catalogFreshness: "cached",
          auth: { status: "unauthenticated", loginState: "logged_out" },
        })}
      />,
    );
    expect(view.container.querySelector('[data-provider-login-badge="logged_out"]')?.textContent).toContain("Sign in");
    expect(view.container.querySelector('[data-catalog-freshness="cached"]')?.textContent).toBe("Cached");

    await view.rerender(
      <ProviderLoginBadge
        entry={makeEntry({
          status: "error",
          auth: { status: "unknown", loginState: "logged_out", planRequired: true },
        })}
      />,
    );
    expect(view.container.textContent).toContain("Plan required");

    await view.rerender(
      <ProviderLoginBadge
        entry={makeEntry({
          installed: false,
          cli: "missing",
          status: "error",
          auth: { status: "unknown", loginState: "not_installed" },
        })}
      />,
    );
    expect(view.container.querySelector('[data-provider-login-badge="not_installed"]')?.textContent).toContain("Not installed");
    await view.unmount();
  });

  it("renders compact monochrome context and modality pills for capable models", async () => {
    const model: ServerProviderModel = {
      slug: "claude-opus-5-5",
      name: "Claude Opus 5.5",
      isCustom: false,
      capabilities: {
        contextWindowTokens: 1_000_000,
        inputModalities: { image: true, pdf: true },
      },
    };
    const view = await mount(<ModelCapabilityPills model={model} />);
    expect(view.container.querySelector('[data-model-cap="ctx"]')?.textContent).toBe("1M");
    expect(view.container.querySelector('[data-model-cap="img"]')?.textContent).toBe("Img");
    expect(view.container.querySelector('[data-model-cap="pdf"]')?.textContent).toBe("PDF");
    await view.unmount();
  });

  it("renders and updates extra non-reasoning option descriptors in ComposerExtraOptions", async () => {
    const onPick = vi.fn();
    const model: ServerProviderModel = {
      slug: "gpt-6.1-terra",
      name: "GPT 6.1 Terra",
      isCustom: false,
      capabilities: {
        optionDescriptors: [
          {
            type: "select",
            id: "cyberAccessProgram",
            label: "Cyber Access",
            currentValue: "standard",
            options: [
              { id: "standard", label: "Standard", isDefault: true },
              { id: "daybreakBlue", label: "Daybreak Blue" },
            ],
          },
          {
            type: "boolean",
            id: "webSearch",
            label: "Web Search",
            currentValue: false,
          },
        ],
      },
    };
    const view = await mount(
      <ComposerExtraOptions
        selection={{ instanceId: "codex", model: "gpt-6.1-terra" }}
        model={model}
        disabled={false}
        onPick={onPick}
      />,
    );
    const blueButton = [...view.container.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent === "Daybreak Blue",
    );
    expect(blueButton).toBeDefined();
    await act(async () => {
      blueButton?.click();
    });
    expect(onPick).toHaveBeenCalledWith({
      instanceId: "codex",
      model: "gpt-6.1-terra",
      options: [{ id: "cyberAccessProgram", value: "daybreakBlue" }],
    });
    const switchBtn = view.container.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Web Search"]');
    expect(switchBtn).not.toBeNull();
    await act(async () => {
      switchBtn?.click();
    });
    expect(onPick).toHaveBeenCalledWith({
      instanceId: "codex",
      model: "gpt-6.1-terra",
      options: [{ id: "webSearch", value: true }],
    });
    await view.unmount();
  });
});
