// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ProviderCapabilities,
  ServerProviderEntry,
  ThreadCard,
  ThreadTokenUsageSnapshot,
} from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests } from "../hooks/useSettings.ts";
import { V1I18n } from "../i18n.tsx";
import type {
  UsageLedgerAggregate,
  UsageLedgerBucket,
  UsageLedgerSnapshot,
} from "./usageData.ts";
import { V1UsageScreen } from "./V1UsageScreen.tsx";
import { resetUsageLimitsRefreshForTests } from "./limitsRefresh.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const CHECKED_AT = "2026-11-30T11:55:00.000Z";
const EMPTY_CAPS = {} as ProviderCapabilities;

function makeProvider(
  instanceId: string,
  driver: string,
  overrides: Partial<ServerProviderEntry> = {},
): ServerProviderEntry {
  return {
    instanceId,
    driver,
    enabled: true,
    capabilities: EMPTY_CAPS,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", label: `${driver} Pro`, email: `${instanceId}@example.com` },
      models: [],
      checkedAt: CHECKED_AT,
    },
    ...overrides,
  };
}

function makeCard(
  id: string,
  providerInstanceId: string,
  model: string,
  contextUsage?: ThreadTokenUsageSnapshot,
  extra: Partial<ThreadCard> = {},
): ThreadCard {
  return {
    id,
    kind: "thread",
    title: `Thread ${id}`,
    projectId: null,
    botId: null,
    parent: null,
    engine: {
      providerInstanceId,
      modelSelection: { instanceId: providerInstanceId, model },
      runtimeMode: "full-access",
      cwd: "/tmp/repo",
    },
    engineRef: null,
    status: "idle",
    needsYou: null,
    latestAnswerExcerpt: "",
    children: { active: 0, waiting: 0, total: 0 },
    followUpMode: "queue",
    archivedAt: null,
    updatedAt: CHECKED_AT,
    epoch: 1,
    appliedSeq: 1,
    cardSeq: 1,
    ...(contextUsage ? { contextUsage } : {}),
    ...extra,
  } as unknown as ThreadCard;
}

function setInputValue(el: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
}

let unmount: (() => void) | null = null;
let disposeSettings: Disposable | null = null;

function mountScreen(props: Parameters<typeof V1UsageScreen>[0]) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  return {
    host,
    async render(nextProps: Parameters<typeof V1UsageScreen>[0] = props) {
      await act(async () => {
        root.render(
          <V1I18n>
            <V1UsageScreen {...nextProps} />
          </V1I18n>,
        );
      });
    },
  };
}

function makeLedgerAgg(partial: Partial<UsageLedgerAggregate> = {}): UsageLedgerAggregate {
  const inputTokens = partial.inputTokens ?? 0;
  const cacheReadTokens = partial.cacheReadTokens ?? 0;
  const cacheWriteTokens = partial.cacheWriteTokens ?? 0;
  const outputTokens = partial.outputTokens ?? 0;
  const reasoningTokens = partial.reasoningTokens ?? 0;
  const totalTokens =
    partial.totalTokens ??
    inputTokens + cacheReadTokens + cacheWriteTokens + outputTokens + reasoningTokens;
  const denom = inputTokens + cacheReadTokens + cacheWriteTokens;
  const estimatedCostUsd = partial.estimatedCostUsd ?? 0;
  const reportedCostUsd = partial.reportedCostUsd;
  const effectiveCostUsd = partial.effectiveCostUsd ?? reportedCostUsd ?? estimatedCostUsd;
  return {
    eventCount: partial.eventCount ?? (totalTokens > 0 ? 1 : 0),
    inputTokens,
    cacheReadTokens,
    cacheWriteTokens,
    outputTokens,
    reasoningTokens,
    totalTokens,
    cacheHitRate: partial.cacheHitRate ?? (denom > 0 ? cacheReadTokens / denom : 0),
    estimatedCostUsd,
    ...(reportedCostUsd !== undefined ? { reportedCostUsd } : {}),
    effectiveCostUsd,
    pricedEventCount: partial.pricedEventCount ?? (effectiveCostUsd > 0 ? 1 : 0),
    unpricedEventCount: partial.unpricedEventCount ?? 0,
  };
}

function makeLedgerSnapshot(): UsageLedgerSnapshot {
  const todayCodex = makeLedgerAgg({
    eventCount: 4,
    inputTokens: 100_000,
    cacheReadTokens: 200_000,
    outputTokens: 50_000,
    totalTokens: 350_000,
    estimatedCostUsd: 1.5,
    effectiveCostUsd: 1.5,
    pricedEventCount: 4,
  });
  const weekCodex = makeLedgerAgg({
    eventCount: 10,
    inputTokens: 300_000,
    cacheReadTokens: 500_000,
    outputTokens: 200_000,
    totalTokens: 1_000_000,
    estimatedCostUsd: 3.0,
    effectiveCostUsd: 3.0,
    pricedEventCount: 10,
  });
  const weekClaude = makeLedgerAgg({
    eventCount: 8,
    inputTokens: 100_000,
    cacheReadTokens: 200_000,
    cacheWriteTokens: 100_000,
    outputTokens: 100_000,
    totalTokens: 500_000,
    reportedCostUsd: 4.0,
    estimatedCostUsd: 0,
    effectiveCostUsd: 4.0,
    pricedEventCount: 8,
  });
  const monthCodex = makeLedgerAgg({
    eventCount: 30,
    inputTokens: 1_000_000,
    cacheReadTokens: 2_000_000,
    outputTokens: 500_000,
    totalTokens: 3_500_000,
    estimatedCostUsd: 12.0,
    effectiveCostUsd: 12.0,
    pricedEventCount: 30,
  });
  const allCodex = makeLedgerAgg({
    eventCount: 60,
    inputTokens: 2_000_000,
    cacheReadTokens: 4_000_000,
    outputTokens: 1_000_000,
    totalTokens: 7_000_000,
    estimatedCostUsd: 24.0,
    effectiveCostUsd: 24.0,
    pricedEventCount: 60,
  });

  const today: UsageLedgerBucket = {
    window: "today",
    totals: todayCodex,
    byProvider: [{ provider: "codex", aggregate: todayCodex }],
    byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: todayCodex }],
    byDay: [{ day: "2026-11-30", provider: "codex", aggregate: todayCodex }],
    bySession: [
      {
        provider: "codex",
        sessionId: "t-linked",
        models: ["gpt-6.1-sol"],
        lastSeen: "2026-11-30T11:30:00.000Z",
        aggregate: todayCodex,
      },
    ],
  };

  const week7d: UsageLedgerBucket = {
    window: "week7d",
    totals: makeLedgerAgg({
      eventCount: 18,
      inputTokens: 400_000,
      cacheReadTokens: 700_000,
      cacheWriteTokens: 100_000,
      outputTokens: 300_000,
      totalTokens: 1_500_000,
      estimatedCostUsd: 3.0,
      reportedCostUsd: 4.0,
      effectiveCostUsd: 7.0,
      pricedEventCount: 18,
    }),
    byProvider: [
      { provider: "codex", aggregate: weekCodex },
      { provider: "claude", aggregate: weekClaude },
    ],
    byModel: [
      { provider: "codex", model: "gpt-6.1-sol", aggregate: weekCodex },
      { provider: "claude", model: "claude-opus-4-6", aggregate: weekClaude },
    ],
    byDay: [
      {
        day: "2026-11-26",
        provider: "codex",
        aggregate: makeLedgerAgg({ totalTokens: 650_000, effectiveCostUsd: 1.5, estimatedCostUsd: 1.5 }),
      },
      { day: "2026-11-28", provider: "claude", aggregate: weekClaude },
      { day: "2026-11-30", provider: "codex", aggregate: todayCodex },
    ],
    bySession: [
      {
        provider: "codex",
        sessionId: "t-linked",
        models: ["gpt-6.1-sol"],
        lastSeen: "2026-11-30T11:30:00.000Z",
        aggregate: weekCodex,
      },
      {
        provider: "claude",
        sessionId: "cli-ext-42",
        models: ["claude-opus-4-6"],
        lastSeen: "2026-11-28T16:00:00.000Z",
        aggregate: weekClaude,
      },
    ],
  };

  const month30d: UsageLedgerBucket = {
    window: "month30d",
    totals: monthCodex,
    byProvider: [{ provider: "codex", aggregate: monthCodex }],
    byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: monthCodex }],
    byDay: [
      {
        day: "2026-11-10",
        provider: "codex",
        aggregate: makeLedgerAgg({ totalTokens: 2_500_000, effectiveCostUsd: 9.0, estimatedCostUsd: 9.0 }),
      },
      { day: "2026-11-30", provider: "codex", aggregate: weekCodex },
    ],
    bySession: [],
  };

  const all: UsageLedgerBucket = {
    window: "all",
    totals: allCodex,
    byProvider: [{ provider: "codex", aggregate: allCodex }],
    byModel: [{ provider: "codex", model: "gpt-6.1-sol", aggregate: allCodex }],
    byDay: [
      {
        day: "2026-10-15",
        provider: "codex",
        aggregate: makeLedgerAgg({ totalTokens: 3_500_000, effectiveCostUsd: 12.0, estimatedCostUsd: 12.0 }),
      },
      { day: "2026-11-30", provider: "codex", aggregate: monthCodex },
    ],
    bySession: [],
  };

  return {
    generatedAt: CHECKED_AT,
    today,
    week7d,
    month30d,
    all,
  };
}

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
  unmount?.();
  unmount = null;
  disposeSettings?.[Symbol.dispose]();
  disposeSettings = null;
  window.localStorage.clear();
});

describe("V1UsageScreen live CLI usage ledger integration", () => {
  it("renders Today / 7d / 30d / All ranges, lifted daily chart, cache write, linked vs CLI sessions, and refreshes both providers and ledger", async () => {
    const onOpenThread = vi.fn();
    const onRefreshProviders = vi.fn().mockResolvedValue(undefined);
    const onRefreshUsage = vi.fn().mockResolvedValue(undefined);
    const ledger = makeLedgerSnapshot();
    const cards: Record<string, ThreadCard> = {
      "t-linked": makeCard("t-linked", "codex", "gpt-6.1-sol", undefined, {
        title: "Linked GOAT thread",
        engineRef: { driver: "codex", id: "t-linked" },
      }),
    };

    const screen = mountScreen({
      entries: [makeProvider("codex", "codex")],
      providersRefused: null,
      cards,
      usageLedger: ledger,
      onRefreshProviders,
      onRefreshUsage,
      onOpenThread,
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    // Header refresh button triggers both provider refresh and usage ledger refresh.
    const refreshBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]');
    await act(async () => {
      refreshBtn?.click();
    });
    expect(onRefreshProviders).toHaveBeenCalledTimes(2); // once automatically on opening Remaining (v1 UsagePage.tsx:324-331), once by the button
    expect(onRefreshUsage).toHaveBeenCalledTimes(1);

    // Switch to Tokens & cost tab.
    const tokensTabBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Tokens & cost",
    );
    await act(async () => {
      tokensTabBtn?.click();
    });

    // Default range is 7d -> 1.50M tokens across Codex (1M) + Claude (500K), daily chart mounted, cache write shown.
    expect(host.querySelector("[data-usage-range-selector]")).not.toBeNull();
    expect(host.querySelector("[data-usage-daily-chart]")).not.toBeNull();
    expect(host.textContent).toContain("1.50M");
    expect(host.textContent).toContain("Cache write");
    expect(host.textContent).toContain("Local CLI usage ledger (Codex & Claude logs)");
    expect(host.textContent).not.toContain("arrive with the Rust UsageService");

    // Linked GOAT thread is clickable; external CLI session renders a non-button row with "CLI session" badge.
    const linkedRow = host.querySelector<HTMLButtonElement>('[data-usage-thread-row="t-linked"]');
    expect(linkedRow).not.toBeNull();
    expect(linkedRow?.textContent).toContain("Linked GOAT thread");
    await act(async () => {
      linkedRow?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-linked");

    const cliRow = host.querySelector<HTMLDivElement>('[data-usage-session-row="cli-ext-42"]');
    expect(cliRow).not.toBeNull();
    expect(cliRow?.tagName).toBe("DIV");
    expect(cliRow?.textContent).toContain("CLI session");
    expect(host.querySelector('[data-usage-thread-row="cli-ext-42"]')).toBeNull();

    // Switch ranges: Today -> 350K, 30d -> 3.50M, All -> 7M.
    const clickRange = async (label: string) => {
      const btn = [...host.querySelectorAll<HTMLButtonElement>('[data-usage-range-selector] [data-slot="toggle"]')].find(
        (b) => b.textContent?.trim() === label,
      );
      expect(btn).toBeTruthy();
      await act(async () => {
        btn?.click();
      });
    };

    await clickRange("Today");
    expect(host.textContent).toContain("350K");
    // Single-day Today range MUST render visible plotted chart geometry (not an empty SVG!).
    const todayChart = host.querySelector("[data-usage-daily-chart]");
    expect(todayChart).not.toBeNull();
    const plottedTodayShapes = todayChart?.querySelectorAll("[data-usage-chart-bar], path[d]:not([d=''])") ?? [];
    expect(plottedTodayShapes.length).toBeGreaterThan(0);

    await clickRange("30d");
    expect(host.textContent).toContain("3.50M");

    await clickRange("All");
    expect(host.textContent).toContain("7M");
  });

  it("filters ledger totals, chart, and models via the provider menu and recalculates ledger cost with custom price overrides", async () => {
    const ledger = makeLedgerSnapshot();
    const screen = mountScreen({
      entries: [], // No active provider entries — ledger alone populates Codex & Claude in provider filter!
      providersRefused: null,
      cards: {},
      usageLedger: ledger,
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    const tokensTabBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Tokens & cost",
    );
    await act(async () => {
      tokensTabBtn?.click();
    });

    const filterTrigger = host.querySelector<HTMLButtonElement>("[data-usage-provider-filter]");
    expect(filterTrigger?.textContent).toContain("All providers");
    expect(host.textContent).toContain("claude-opus-4-6");
    expect(host.textContent).toContain("1.50M");

    await act(async () => {
      filterTrigger?.click();
    });
    const claudeItem = [...document.querySelectorAll<HTMLElement>('[data-slot="menu-checkbox-item"]')].find(
      (item) => item.textContent?.includes("Claude Code"),
    );
    expect(claudeItem).toBeTruthy();
    await act(async () => {
      claudeItem?.click();
    });

    expect(host.textContent).not.toContain("claude-opus-4-6");
    expect(host.textContent).toContain("1M");
    const chartTable = host.querySelector("[data-usage-daily-chart] table");
    expect(chartTable?.textContent).toContain("Codex");
    expect(chartTable?.textContent).not.toContain("Claude Code");

    // MenuCheckboxItem keeps the menu open (closeOnClick=false), so "Show all providers" is already rendered inside it.
    const showAllItem = [...document.querySelectorAll<HTMLElement>('[data-slot="menu-item"]')].find(
      (item) => item.textContent?.includes("Show all providers"),
    );
    expect(showAllItem).toBeTruthy();
    await act(async () => {
      showAllItem?.click();
    });
    expect(filterTrigger?.textContent).toContain("All providers");
    expect(host.textContent).toContain("claude-opus-4-6");

    const pricesTrigger = host.querySelector<HTMLButtonElement>("[data-usage-model-prices-trigger]");
    expect(pricesTrigger).not.toBeNull();
    await act(async () => {
      pricesTrigger?.click();
    });
    const modelInput = document.querySelector<HTMLInputElement>("#usage-price-model");
    const inputRate = document.querySelector<HTMLInputElement>("#usage-price-inputCostPerMillionTokens");
    const outputRate = document.querySelector<HTMLInputElement>("#usage-price-outputCostPerMillionTokens");
    const cacheRate = document.querySelector<HTMLInputElement>("#usage-price-cacheReadCostPerMillionTokens");
    expect(modelInput).not.toBeNull();
    expect(inputRate).not.toBeNull();
    expect(outputRate).not.toBeNull();
    expect(cacheRate).not.toBeNull();
    await act(async () => {
      setInputValue(modelInput!, "gpt-6.1-sol");
      setInputValue(inputRate!, "10");
      setInputValue(outputRate!, "20");
      setInputValue(cacheRate!, "2");
    });
    const form = document.querySelector<HTMLFormElement>("[data-usage-price-overrides]");
    expect(form).not.toBeNull();
    await act(async () => {
      form!.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(host.textContent).toContain("$12.00");
    expect(host.textContent).toContain("Saved $4.00 cached");
  });

  it("never stands in the threads' live snapshots for the CLI history while usageLedger is null", async () => {
    const screen = mountScreen({
      entries: [makeProvider("codex", "codex")],
      providersRefused: null,
      cards: {
        "t-snap": makeCard(
          "t-snap",
          "codex",
          "gpt-6.1-sol",
          {
            usedTokens: 20_000,
            totalProcessedTokens: 250_000,
            inputTokens: 200_000,
            outputTokens: 50_000,
          },
          { title: "Snapshot-only thread" },
        ),
      },
      usageLedger: null,
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    const tokensTabBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Tokens & cost",
    );
    await act(async () => {
      tokensTabBtn?.click();
    });

    expect(host.querySelector("[data-usage-range-selector]")).toBeNull();
    expect(host.querySelector("[data-usage-daily-chart]")).toBeNull();
    // GOAT 1 counts history only and shows loading until it arrives (v1 apps/web/src/state/usage.ts:216 @ 916b5ccc1b2).
    expect(host.textContent).toContain("Reading usage history…");
    expect(host.textContent).not.toContain("250K");
    expect(host.textContent).not.toContain("Snapshot-only thread");
  });
});
