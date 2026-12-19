// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeAll, afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ModelPicker as DeferredModelPicker } from "../providers/deferredModelPicker.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { ProvidersProvider } from "./context.tsx";
import { __resetFavoritesCacheForTests, favoriteKey } from "./favorites.ts";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelChip } from "./ModelChip.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
const origScrollIntoView = HTMLElement.prototype.scrollIntoView;

function makePort(entries: ServerProviderEntry[]): HostProviderPort {
  return {
    subscribe: (listener: (list: ReadonlyArray<ServerProviderEntry>) => void) => {
      listener(entries);
      return () => {};
    },
    onRefused: () => () => {},
    watchState: () => () => {},
    call: vi.fn().mockResolvedValue(undefined) as unknown as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

const withHandoff = (entries: ServerProviderEntry[], disabledIds: ReadonlySet<string> = new Set()) =>
  entries.map((entry) => {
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

beforeEach(() => {
  document.body.innerHTML = "";
  localStorage.removeItem("goat2.favoriteModels");
  __resetFavoritesCacheForTests();
  HTMLElement.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  localStorage.removeItem("goat2.favoriteModels");
  __resetFavoritesCacheForTests();
  HTMLElement.prototype.scrollIntoView = origScrollIntoView;
  vi.restoreAllMocks();
});

beforeAll(() => DeferredModelPicker.preload()); // The picker panel is its own chunk: loaded first, as the idle preload does.
describe("ModelChip deferred cross-provider switch", () => {
  it("defers cross-provider picks from Favorites and provider tabs during an active coding turn, localizes EN/KO strip, supports Cancel, Switch now, and auto-applies on turn end", () => {
    const entries = withHandoff(demoProviderEntries("2026-11-30T11:55:00.000Z"));
    // Star a cross-provider model so it appears inside the Favorites tab.
    localStorage.setItem(
      "goat2.favoriteModels",
      JSON.stringify([favoriteKey("claudeAgent", "claude-opus-5-5")]),
    );
    __resetFavoritesCacheForTests();

    const onChange = vi.fn();
    const onSwitchNow = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      act(() => root.unmount());
      host.remove();
    };

    const renderChip = (
      turnActive: boolean,
      locked: { driver: string; acpAgentId: null; handoff: true } | null = {
        driver: "codex",
        acpAgentId: null,
        handoff: true,
      },
    ) => {
      act(() => {
        root.render(
          <ProvidersProvider port={makePort(entries)}>
            <ModelChip
              selection={{ instanceId: "codex", model: "gpt-6.1-sol" }}
              onChange={onChange}
              onSwitchNow={onSwitchNow}
              label="Thread"
              locked={locked}
              switchingStopsTurn={turnActive}
              scopeKey="thread-1"
            />
          </ProvidersProvider>,
        );
      });
    };

    setWebLocaleForTest("en");
    renderChip(true);

    const trigger = host.querySelector<HTMLButtonElement>('button[aria-haspopup="dialog"]')!;
    act(() => {
      trigger.click();
    });

    // 1. Clicking a cross-provider model in Favorites MUST defer (never silently interrupt).
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Favorites"]')?.click();
    });
    const favOpus = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) =>
      b.textContent?.includes("Claude Opus 5.5"),
    );
    expect(favOpus).not.toBeNull();
    act(() => {
      favOpus!.click();
    });

    expect(onChange).not.toHaveBeenCalled();
    expect(onSwitchNow).not.toHaveBeenCalled();

    const strip = host.querySelector<HTMLElement>("[data-deferred-switch]");
    expect(strip).not.toBeNull();
    expect(host.querySelector("[data-deferred-switch-notice]")?.textContent).toBe(
      "Switching to Opus 5.5 next turn",
    );
    expect(host.querySelector<HTMLButtonElement>("[data-deferred-switch-now]")?.textContent).toBe(
      "Switch now",
    );
    expect(host.querySelector<HTMLButtonElement>("[data-deferred-cancel]")?.textContent).toBe("Cancel");

    // 2. Verify Korean localization of the inline strip.
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(host.querySelector("[data-deferred-switch-notice]")?.textContent).toBe(
      "다음 턴부터 Opus 5.5(으)로 전환해요",
    );
    expect(host.querySelector<HTMLButtonElement>("[data-deferred-switch-now]")?.textContent).toBe(
      "지금 전환",
    );
    expect(host.querySelector<HTMLButtonElement>("[data-deferred-cancel]")?.textContent).toBe("취소");

    // 3. Cancel clears the deferred switch without interrupting or firing onChange even after the turn ends.
    act(() => {
      host.querySelector<HTMLButtonElement>("[data-deferred-cancel]")?.click();
    });
    expect(host.querySelector("[data-deferred-switch]")).toBeNull();
    renderChip(false);
    expect(onChange).not.toHaveBeenCalled();

    // 4. Start a new active turn, pick from a provider tab, and verify auto-apply when the turn finishes.
    setWebLocaleForTest("en");
    renderChip(true);
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]')?.click();
    });
    const providerOpus = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find(
      (b) => b.textContent?.includes("Claude Opus 5.5"),
    );
    act(() => {
      providerOpus!.click();
    });
    expect(onChange).not.toHaveBeenCalled();
    expect(host.querySelector("[data-deferred-switch]")).not.toBeNull();

    // Turn ends -> automatically applies the deferred selection once.
    renderChip(false);
    expect(onChange).toHaveBeenCalledTimes(1);
    expect(onChange).toHaveBeenCalledWith({ instanceId: "claudeAgent", model: "claude-opus-5-5" });
    expect(host.querySelector("[data-deferred-switch]")).toBeNull();

    // 5. Switch now is the SOLE control that interrupts and switches immediately during an active turn (tested on Bot locked=null too).
    onChange.mockClear();
    onSwitchNow.mockClear();
    renderChip(true, null);
    act(() => {
      document.querySelector<HTMLButtonElement>('button[aria-label="Claude"]')?.click();
    });
    const botOpus = [...document.querySelectorAll<HTMLButtonElement>("button[data-model-row]")].find((b) =>
      b.textContent?.includes("Claude Opus 5.5"),
    );
    act(() => {
      botOpus!.click();
    });
    expect(onChange).not.toHaveBeenCalled();
    expect(onSwitchNow).not.toHaveBeenCalled();

    act(() => {
      host.querySelector<HTMLButtonElement>("[data-deferred-switch-now]")?.click();
    });
    expect(onSwitchNow).toHaveBeenCalledTimes(1);
    expect(onSwitchNow).toHaveBeenCalledWith({ instanceId: "claudeAgent", model: "claude-opus-5-5" });
    expect(host.querySelector("[data-deferred-switch]")).toBeNull();

    // Ending the turn afterwards does NOT double-apply.
    renderChip(false, null);
    expect(onChange).not.toHaveBeenCalled();
  });
});
