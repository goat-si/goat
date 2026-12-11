// @vitest-environment jsdom
// Part 6 done condition #6 (docs/lanes/goat2_ts_p6_usage_reconcile.md U5-U7): Usage › Remaining shows one section per
// account with the provider's own numbers, a reading older than 5 minutes as no current reading, and checks limits by
// itself when opened, at most every 5 minutes, as GOAT 1 does (usageLimitsBoard.ts:105-141, :222-240,
// UsagePage.tsx:324-331, client-runtime state/usage.ts:79-105 @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderCapabilities, ServerProviderEntry } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests } from "../../hooks/useSettings.ts";
import { V1I18n } from "../i18n.tsx";
import { V1UsageScreen } from "./V1UsageScreen.tsx";
import { resetUsageLimitsRefreshForTests } from "./limitsRefresh.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-12-01T12:00:00.000Z");

function codex(instanceId: string, email: string, checkedAt: string, usedPercent: number, displayName?: string): ServerProviderEntry {
  return {
    instanceId,
    driver: "codex",
    enabled: true,
    ...(displayName ? { displayName } : {}),
    capabilities: {} as ProviderCapabilities,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", email },
      models: [],
      checkedAt,
    },
    usage: {
      providerInstanceId: instanceId,
      checkedAt,
      windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent }],
    },
  };
}

const unmounts: Array<() => void> = [];
let disposeSettings: Disposable | null = null;

async function mount(entries: ServerProviderEntry[], onRefreshProviders: () => Promise<void> = async () => {}) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  unmounts.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  await act(async () => {
    root.render(
      <V1I18n>
        <V1UsageScreen entries={entries} providersRefused={null} cards={{}} onRefreshProviders={onRefreshProviders} onOpenThread={() => {}} now={NOW} />
      </V1I18n>,
    );
  });
  return host;
}

const toggle = (host: HTMLElement, label: string) =>
  [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find((b) => b.textContent?.trim() === label);

beforeEach(() => {
  resetUsageLimitsRefreshForTests();
  window.localStorage.clear();
  disposeSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
  if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
    Element.prototype.getAnimations = () => [];
  }
});

afterEach(() => {
  while (unmounts.length > 0) unmounts.pop()?.();
  disposeSettings?.[Symbol.dispose]();
  disposeSettings = null;
  window.localStorage.clear();
});

describe("Usage › Remaining reconciles limits like GOAT 1", () => {
  it("shows the same account signed in through two instances once, with the fresher reading, naming the other", async () => {
    const host = await mount([
      codex("codex", "dev@example.com", "2026-12-01T11:56:00.000Z", 40),
      codex("codex-work", "DEV@example.com", "2026-12-01T11:59:00.000Z", 55, "Work"),
    ]);
    const sections = host.querySelectorAll("[data-usage-provider-section]");
    expect(sections).toHaveLength(1);
    expect(sections[0]?.textContent).toContain("Codex · Work");
    expect(sections[0]?.textContent).toContain("Also via Codex");
    expect(sections[0]?.textContent).toContain("45%");
    expect(host.textContent).toContain("1 of 1");
  });

  it("marks a reading older than 5 minutes as no current reading", async () => {
    const host = await mount([codex("codex", "dev@example.com", "2026-12-01T11:50:00.000Z", 40)]);
    expect(host.querySelector('[data-usage-provider-section="codex"]')?.textContent).toContain("No current reading");
  });

  it("checks limits when Remaining opens, at most once per 5 minutes", async () => {
    const onRefreshProviders = vi.fn().mockResolvedValue(undefined);
    const entries = [codex("codex", "dev@example.com", "2026-12-01T11:58:00.000Z", 40)];
    const host = await mount(entries, onRefreshProviders);
    expect(onRefreshProviders).toHaveBeenCalledTimes(1);

    // Leaving for Tokens & cost and coming back, or opening Usage again, does not check again within 5 minutes.
    await act(async () => toggle(host, "Tokens & cost")?.click());
    await act(async () => toggle(host, "Remaining")?.click());
    await mount(entries, onRefreshProviders);
    expect(onRefreshProviders).toHaveBeenCalledTimes(1);

    // The Refresh button always checks.
    await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]')?.click());
    expect(onRefreshProviders).toHaveBeenCalledTimes(2);
  });
});

describe("Usage › Remaining judges reading age with a clock that moves (S2 light-check P2)", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  async function mountLive(entries: ServerProviderEntry[], onRefreshProviders: () => Promise<void>) {
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmounts.push(() => {
      act(() => root.unmount());
      host.remove();
    });
    await act(async () => {
      root.render(
        <V1I18n>
          <V1UsageScreen entries={entries} providersRefused={null} cards={{}} onRefreshProviders={onRefreshProviders} onOpenThread={() => {}} />
        </V1I18n>,
      );
    });
    return host;
  }
  const badge = (host: HTMLElement) => host.querySelector('[data-usage-provider-section="codex"]')?.textContent ?? "";

  it("a failed check still advances the clock, so a reading that stayed old shows as no current reading", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-12-01T12:00:00.000Z"));
    const onRefreshProviders = vi.fn().mockRejectedValue(new Error("Host offline"));
    const host = await mountLive([codex("codex", "dev@example.com", "2026-12-01T11:57:00.000Z", 40)], onRefreshProviders);
    expect(badge(host)).not.toContain("No current reading");

    vi.setSystemTime(new Date("2026-12-01T12:04:00.000Z"));
    await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]')?.click());
    expect(host.textContent).toContain("Host offline");
    expect(badge(host)).toContain("No current reading");
  });

  it("coming back to Remaining judges the reading at that moment", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-12-01T12:00:00.000Z"));
    const host = await mountLive([codex("codex", "dev@example.com", "2026-12-01T11:57:00.000Z", 40)], async () => {});
    expect(badge(host)).not.toContain("No current reading");
    await act(async () => toggle(host, "Tokens & cost")?.click());
    vi.setSystemTime(new Date("2026-12-01T12:04:00.000Z"));
    await act(async () => toggle(host, "Remaining")?.click());
    expect(badge(host)).toContain("No current reading");
  });
});
