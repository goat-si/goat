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
import { readUsagePagePreferences } from "../components/usage/usagePagePreferences.ts";
import {
  aggregateThreadTokenUsage,
  asV1DriverKind,
  buildQuotaView,
  driverToUsageProviderKind,
  priceSnapshot,
  PRICE_OVERRIDES_STORAGE_KEY,
  readLocalPriceOverrides,
  splitWindowLabel,
  writeLocalPriceOverrides,
  type UsageLedgerAggregate,
  type UsageLedgerBucket,
  type UsageLedgerSnapshot,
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
interface LedgerSessionSpec {
  readonly provider: string;
  readonly sessionId: string;
  readonly model: string;
  readonly input?: number;
  readonly cacheRead?: number;
  readonly output?: number;
  readonly reportedCostUsd?: number;
}

function sumAggregates(aggregates: ReadonlyArray<UsageLedgerAggregate>): UsageLedgerAggregate {
  const sum = (pick: (a: UsageLedgerAggregate) => number) => aggregates.reduce((total, a) => total + pick(a), 0);
  const inputTokens = sum((a) => a.inputTokens);
  const cacheReadTokens = sum((a) => a.cacheReadTokens);
  const reported = aggregates.filter((a) => a.reportedCostUsd !== undefined);
  return {
    eventCount: sum((a) => a.eventCount),
    inputTokens,
    cacheReadTokens,
    cacheWriteTokens: sum((a) => a.cacheWriteTokens),
    outputTokens: sum((a) => a.outputTokens),
    reasoningTokens: sum((a) => a.reasoningTokens),
    totalTokens: sum((a) => a.totalTokens),
    cacheHitRate: inputTokens + cacheReadTokens > 0 ? cacheReadTokens / (inputTokens + cacheReadTokens) : 0,
    estimatedCostUsd: sum((a) => a.estimatedCostUsd),
    ...(reported.length > 0 ? { reportedCostUsd: reported.reduce((t, a) => t + (a.reportedCostUsd ?? 0), 0) } : {}),
    effectiveCostUsd: sum((a) => a.effectiveCostUsd),
    pricedEventCount: sum((a) => a.pricedEventCount),
    unpricedEventCount: sum((a) => a.unpricedEventCount),
  };
}

/** A CLI history snapshot (the only source of Usage totals) with one session per spec, same rows in every window. */
function ledgerFromSessions(specs: ReadonlyArray<LedgerSessionSpec>): UsageLedgerSnapshot {
  const sessions = specs.map((spec) => {
    const inputTokens = spec.input ?? 0;
    const cacheReadTokens = spec.cacheRead ?? 0;
    const outputTokens = spec.output ?? 0;
    const priced = spec.reportedCostUsd !== undefined;
    const aggregate: UsageLedgerAggregate = {
      eventCount: 1,
      inputTokens,
      cacheReadTokens,
      cacheWriteTokens: 0,
      outputTokens,
      reasoningTokens: 0,
      totalTokens: inputTokens + cacheReadTokens + outputTokens,
      cacheHitRate: inputTokens + cacheReadTokens > 0 ? cacheReadTokens / (inputTokens + cacheReadTokens) : 0,
      estimatedCostUsd: 0,
      ...(priced ? { reportedCostUsd: spec.reportedCostUsd } : {}),
      effectiveCostUsd: spec.reportedCostUsd ?? 0,
      pricedEventCount: priced ? 1 : 0,
      unpricedEventCount: priced ? 0 : 1,
    };
    return { spec, aggregate };
  });
  const groupBy = (key: (spec: LedgerSessionSpec) => string) => {
    const groups = new Map<string, { spec: LedgerSessionSpec; aggregates: UsageLedgerAggregate[] }>();
    for (const { spec, aggregate } of sessions) {
      const group = groups.get(key(spec)) ?? { spec, aggregates: [] };
      group.aggregates.push(aggregate);
      groups.set(key(spec), group);
    }
    return [...groups.values()];
  };
  const bucket = (window: UsageLedgerBucket["window"]): UsageLedgerBucket => ({
    window,
    totals: sumAggregates(sessions.map((s) => s.aggregate)),
    byProvider: groupBy((s) => s.provider).map((g) => ({ provider: g.spec.provider, aggregate: sumAggregates(g.aggregates) })),
    byModel: groupBy((s) => `${s.provider}\u0000${s.model}`).map((g) => ({
      provider: g.spec.provider,
      model: g.spec.model,
      aggregate: sumAggregates(g.aggregates),
    })),
    byDay: groupBy((s) => s.provider).map((g) => ({
      day: "2026-11-30",
      provider: g.spec.provider,
      aggregate: sumAggregates(g.aggregates),
    })),
    bySession: sessions.map(({ spec, aggregate }) => ({
      provider: spec.provider,
      sessionId: spec.sessionId,
      models: [spec.model],
      lastSeen: CHECKED_AT,
      aggregate,
    })),
  });
  return { generatedAt: CHECKED_AT, today: bucket("today"), week7d: bucket("week7d"), month30d: bucket("month30d"), all: bucket("all") };
}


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

beforeEach(() => {
  resetUsageLimitsRefreshForTests();
  localStorage.clear();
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
  vi.restoreAllMocks();
  localStorage.clear();
});

describe("Shared @goat2/usage-model integration in web adapter", () => {
  it("builds QuotaView omitting non-reporting drivers (Pi, Muse, OmO) and grouping Antigravity labels", () => {
    const entries: ServerProviderEntry[] = [
      makeProvider("codex", "codex", {
        displayName: "Personal",
        usage: {
          providerInstanceId: "codex",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "session", kind: "session", label: "5-hour", usedPercent: 32, resetsAt: "2026-11-30T15:00:00.000Z", windowDurationMins: 300 },
            { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 64, resetsAt: "2026-12-05T12:00:00.000Z", windowDurationMins: 10080 },
          ],
        },
      }),
      makeProvider("antigravity", "antigravity", {
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "claude-weekly", kind: "weekly", label: "Claude Models · Weekly", usedPercent: 12, resetsAt: "2026-12-06T12:00:00.000Z", windowDurationMins: 10080 },
            { id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 40, resetsAt: "2026-12-06T12:00:00.000Z", windowDurationMins: 10080 },
            { id: "gemini-5h", kind: "session", label: "Gemini Models · 5-hour", usedPercent: 18, resetsAt: "2026-11-30T16:00:00.000Z", windowDurationMins: 300 },
          ],
        },
      }),
      makeProvider("grok", "grok", {
        usage: {
          providerInstanceId: "grok",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "daily", kind: "other", label: "Daily", usedPercent: 100, exhausted: true, resetsAt: "2026-12-01T00:00:00.000Z" },
          ],
        },
      }),
      makeProvider("pi", "pi", {
        usage: {
          providerInstanceId: "pi",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          windows: [],
        },
      }),
      makeProvider("muse", "muse", {
        probe: {
          installed: true,
          version: "0.8.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      makeProvider("omo", "omo"),
    ];

    const view = buildQuotaView(entries, NOW);
    // Exhausted first (grok), then PROVIDER_ORDER (codex, antigravity)
    expect(view.sections.map((s) => s.instanceId)).toEqual(["grok", "codex", "antigravity"]);
    expect(view.quiet).toEqual([]);
    expect(view.sections[0]?.status).toBe("exhausted");
    expect(view.sections[1]?.status).toBe("live");
    expect(view.sections[2]?.groups.map((g) => g.heading)).toEqual([
      "Gemini Models",
      "Claude Models",
    ]);
    expect(view.sections[2]?.groups[0]?.windows.map((w) => w.label)).toEqual(["5-hour", "Weekly"]);
    expect(splitWindowLabel("Gemini Models · Weekly")).toEqual({
      group: "Gemini Models",
      label: "Weekly",
    });
  });

  it("persists local price overrides under goat2:usage-price-overrides.v1 and estimates costs", () => {
    const saved = {
      "gpt-6.1-sol": {
        inputCostPerMillionTokens: 2.5,
        outputCostPerMillionTokens: 10,
        cacheReadCostPerMillionTokens: 0.25,
      },
    };
    expect(writeLocalPriceOverrides(saved)).toBe(true);
    expect(localStorage.getItem(PRICE_OVERRIDES_STORAGE_KEY)).toBeTruthy();
    expect(readLocalPriceOverrides()).toEqual(saved);

    const est = priceSnapshot({ usedTokens: 500_000 }, saved["gpt-6.1-sol"]);
    expect(est.costUsd).toBeCloseTo(1.25, 5);
    expect(est.costSource).toBe("modelPriced");
  });
});

describe("V1UsageScreen redesigned Remaining view", () => {
  it("renders calm provider sections without Live badges, groups Antigravity labels untruncated, omits Pi/Muse/OmO, and renders quiet status line", async () => {
    const onRefreshProviders = vi.fn().mockResolvedValue(undefined);
    const onOpenProviderSettings = vi.fn();

    const entries: ServerProviderEntry[] = [
      makeProvider("codex", "codex", {
        displayName: "Personal",
        usage: {
          providerInstanceId: "codex",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "session", kind: "session", label: "5-hour", usedPercent: 35, resetsAt: "2026-11-30T15:00:00.000Z", windowDurationMins: 300 },
          ],
        },
      }),
      makeProvider("antigravity", "antigravity", {
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "gemini-5h", kind: "session", label: "Gemini Models · 5-hour", usedPercent: 20, resetsAt: "2026-11-30T15:00:00.000Z", windowDurationMins: 300 },
            { id: "gemini-weekly", kind: "weekly", label: "Gemini Models · Weekly", usedPercent: 45, resetsAt: "2026-12-06T12:00:00.000Z", windowDurationMins: 10080 },
            { id: "claude-weekly", kind: "weekly", label: "Claude Models · Weekly", usedPercent: 10, resetsAt: "2026-12-06T12:00:00.000Z", windowDurationMins: 10080 },
          ],
        },
      }),
      makeProvider("grok", "grok", {
        usage: {
          providerInstanceId: "grok",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "daily", kind: "other", label: "Daily", usedPercent: 100, exhausted: true, resetsAt: "2026-12-01T00:00:00.000Z" },
          ],
        },
      }),
      makeProvider("opencode", "opencode", {
        usage: {
          providerInstanceId: "opencode",
          checkedAt: CHECKED_AT,
          status: "stale",
          windows: [
            { id: "burst", kind: "session", label: "Burst", usedPercent: 25, resetsAt: "2026-11-30T13:00:00.000Z" },
          ],
        },
      }),
      makeProvider("claudeAgent", "claudeAgent"),
      makeProvider("cursor", "cursor", {
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      makeProvider("pi", "pi"),
      makeProvider("muse", "muse"),
      makeProvider("omo", "omo"),
    ];

    const screen = mountScreen({
      entries,
      providersRefused: null,
      cards: {},
      onRefreshProviders,
      onOpenThread: () => {},
      onOpenProviderSettings,
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    // No noisy pill row
    expect(host.querySelector('div[role="group"][aria-label="Filter providers"]')).toBeNull();
    // Single compact "All providers" menu trigger exists
    const filterTrigger = host.querySelector<HTMLButtonElement>("[data-usage-provider-filter]");
    expect(filterTrigger?.textContent).toContain("All providers");

    // No "Live" badge on healthy providers; badges ONLY for Limit reached / Stale
    const badges = [...host.querySelectorAll('[data-slot="badge"]')].map((el) => el.textContent?.trim());
    expect(badges).not.toContain("Live");
    expect(badges).toContain("Limit reached");
    // A stale card says how old its reading is (CHECKED_AT is 5 minutes before NOW).
    expect(badges).toContain("No current reading · last read 5m ago");

    // Exhausted Grok appears first, followed by Codex, OpenCode, Antigravity
    const sectionIds = [...host.querySelectorAll("[data-usage-provider-section]")].map((el) =>
      el.getAttribute("data-usage-provider-section"),
    );
    expect(sectionIds).toEqual(["grok", "codex", "opencode", "antigravity"]);

    // Antigravity family subheadings + untruncated window labels (no `truncate` class!)
    const agSection = host.querySelector('[data-usage-provider-section="antigravity"]');
    expect(agSection?.textContent).toContain("Gemini Models");
    expect(agSection?.textContent).toContain("Claude Models");
    expect(agSection?.textContent).toContain("5-hour");
    expect(agSection?.textContent).toContain("Weekly");
    expect(agSection?.textContent).toContain("80% left");
    expect(agSection?.textContent).toContain("55% left");
    expect(agSection?.textContent).toContain("90% left");

    const geminiWeeklyRow = agSection?.querySelector('[data-usage-window-row="gemini-weekly"]');
    const labelSpan = geminiWeeklyRow?.querySelector("span");
    expect(labelSpan?.textContent).toBe("Weekly");
    expect(labelSpan?.className).not.toContain("truncate");
    const barImg = geminiWeeklyRow?.querySelector('[role="img"]');
    expect(barImg?.getAttribute("aria-label")).toContain("Gemini Models · Weekly: 55% left");

    // Pi, Muse Code, OmO and old "Other connected providers" heading are completely ABSENT
    expect(host.textContent).not.toContain("Other connected providers");
    expect(host.textContent).not.toContain("Muse Code");
    expect(host.textContent).not.toContain("OmO");
    expect(host.querySelector('[data-usage-provider-section="pi"]')).toBeNull();
    expect(host.querySelector('[data-usage-provider-section="muse"]')).toBeNull();
    expect(host.querySelector('[data-usage-provider-section="omo"]')).toBeNull();

    // Quiet status line renders "No reading yet: Claude Code — Refresh" and "Sign in to see limits: Cursor"
    const quiet = host.querySelector("[data-usage-quiet-providers]");
    expect(quiet?.textContent).toContain("No reading yet:");
    expect(quiet?.textContent).toContain("Claude Code");
    expect(quiet?.textContent).toContain("Sign in to see limits:");
    expect(quiet?.textContent).toContain("Cursor");

    // Inline Refresh link in quiet footer invokes onRefreshProviders
    const quietRefresh = [...(quiet?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.trim() === "Refresh",
    );
    expect(quietRefresh).toBeTruthy();
    await act(async () => {
      quietRefresh?.click();
    });
    expect(onRefreshProviders).toHaveBeenCalledTimes(2); // once automatically on opening Remaining (v1 UsagePage.tsx:324-331), once by the link

    // Inline Sign-in provider button navigates to provider settings
    const cursorSettingsBtn = [...(quiet?.querySelectorAll("button") ?? [])].find(
      (b) => b.textContent?.trim() === "Cursor",
    );
    expect(cursorSettingsBtn).toBeTruthy();
    await act(async () => {
      cursorSettingsBtn?.click();
    });
    expect(onOpenProviderSettings).toHaveBeenCalledWith("cursor");
  });

  it("renders quiet-provider diagnostic reasons inline with full hover tooltips across Unavailable, No reading yet, and Sign in", async () => {
    const onOpenProviderSettings = vi.fn();
    const entries: ServerProviderEntry[] = [
      // Unavailable with explicit statusDetail
      makeProvider("antigravity", "antigravity", {
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: CHECKED_AT,
          status: "unavailable",
          statusDetail: "agy 1.5.11 < 1.5.20 — run agy update",
          windows: [],
        },
      }),
      // No reading yet: custom endpoint, CLI not installed, and generic authenticated
      makeProvider("codex", "codex", {
        probe: {
          installed: true,
          version: "1.0.0",
          status: "ready",
          auth: { status: "authenticated", endpoint: "http://127.0.0.1:10100" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      makeProvider("opencode", "opencode", {
        probe: {
          installed: false,
          version: null,
          status: "error",
          auth: { status: "unknown" },
          models: [],
          checkedAt: CHECKED_AT,
        },
      }),
      makeProvider("grok", "grok"),
      // Sign in: specific failure detail vs generic unauthenticated prompt
      makeProvider("cursor", "cursor", {
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Keychain access denied",
        },
      }),
      makeProvider("claudeAgent", "claudeAgent", {
        probe: {
          installed: true,
          version: "1.0.0",
          status: "warning",
          auth: { status: "unauthenticated" },
          models: [],
          checkedAt: CHECKED_AT,
          message: "Not signed in. Run `claude login`.",
        },
      }),
    ];

    const screen = mountScreen({
      entries,
      providersRefused: null,
      cards: {},
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      onOpenProviderSettings,
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    const quiet = host.querySelector("[data-usage-quiet-providers]");
    expect(quiet).not.toBeNull();

    // Unavailable: Antigravity (agy 1.5.11 < 1.5.20 — run agy update) + tooltip
    const agItem = quiet?.querySelector('[data-usage-quiet-item="antigravity"]');
    expect(agItem?.textContent).toBe("Antigravity (agy 1.5.11 < 1.5.20 — run agy update)");
    expect(agItem?.getAttribute("aria-description")).toBe("agy 1.5.11 < 1.5.20 — run agy update");

    // No reading yet: custom endpoint, CLI not installed, and generic authenticated without parens
    const codexItem = quiet?.querySelector('[data-usage-quiet-item="codex"]');
    expect(codexItem?.textContent).toBe("Codex (custom endpoint http://127.0.0.1:10100)");
    expect(codexItem?.getAttribute("aria-description")).toBe(
      "Native quota skipped for custom endpoint (http://127.0.0.1:10100).",
    );

    const openCodeItem = quiet?.querySelector('[data-usage-quiet-item="opencode"]');
    expect(openCodeItem?.textContent).toBe("OpenCode (CLI not installed)");
    expect(openCodeItem?.getAttribute("aria-description")).toBe("Provider CLI is not installed.");

    const grokItem = quiet?.querySelector('[data-usage-quiet-item="grok"]');
    expect(grokItem?.textContent).toBe("Grok Build");
    expect(grokItem?.textContent).not.toContain("(");
    expect(grokItem?.getAttribute("aria-description")).toBe("No rate-limit reading reported yet.");

    // Sign in: Keychain failure shows inline detail + tooltip while button text stays strictly "Cursor"
    const cursorItem = quiet?.querySelector('[data-usage-quiet-item="cursor"]');
    expect(cursorItem?.textContent).toBe("Cursor (Keychain access denied)");
    expect(cursorItem?.getAttribute("aria-description")).toBe("Keychain access denied");
    const cursorBtn = cursorItem?.querySelector("button");
    expect(cursorBtn?.textContent?.trim()).toBe("Cursor");
    await act(async () => {
      cursorBtn?.click();
    });
    expect(onOpenProviderSettings).toHaveBeenCalledWith("cursor");

    // Sign in: generic unauthenticated prompt renders without parens, preserving full tooltip
    const claudeItem = quiet?.querySelector('[data-usage-quiet-item="claudeAgent"]');
    expect(claudeItem?.textContent).toBe("Claude Code");
    expect(claudeItem?.textContent).not.toContain("(");
    expect(claudeItem?.getAttribute("aria-description")).toBe("Not signed in. Run `claude login`.");
  });

  it("filters providers via the All providers dropdown menu and surfaces refresh errors", async () => {
    const onRefreshProviders = vi.fn().mockRejectedValue(new Error("Host offline"));
    const entries: ServerProviderEntry[] = [
      makeProvider("codex", "codex", {
        usage: {
          providerInstanceId: "codex",
          checkedAt: CHECKED_AT,
          windows: [{ id: "session", kind: "session", label: "5-hour", usedPercent: 25 }],
        },
      }),
      makeProvider("claudeAgent", "claudeAgent", {
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: CHECKED_AT,
          windows: [{ id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 10 }],
        },
      }),
    ];

    const screen = mountScreen({
      entries,
      providersRefused: null,
      cards: {},
      onRefreshProviders,
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    // Open All providers dropdown menu (portaled into document.body)
    const filterTrigger = host.querySelector<HTMLButtonElement>("[data-usage-provider-filter]");
    expect(filterTrigger).not.toBeNull();
    await act(async () => {
      filterTrigger?.click();
    });

    const menuItems = [...document.querySelectorAll<HTMLElement>('[data-slot="menu-checkbox-item"]')];
    const claudeItem = menuItems.find((item) => item.textContent?.includes("Claude Code"));
    expect(claudeItem).toBeTruthy();
    await act(async () => {
      claudeItem?.click();
    });

    expect(host.querySelector('[data-usage-provider-section="claudeAgent"]')).toBeNull();
    expect(host.querySelector('[data-usage-provider-section="codex"]')).not.toBeNull();
    expect(filterTrigger?.textContent).toContain("1 of 2 providers");
    expect(readUsagePagePreferences().hiddenProviders).toEqual(["claude"]);

    // Header icon Refresh button surfaces error cleanly
    const refreshBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]');
    expect(refreshBtn).not.toBeNull();
    await act(async () => {
      refreshBtn?.click();
    });
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Host offline");
  });
});

describe("V1UsageScreen redesigned Tokens & cost view and ModelPricesDialog", () => {
  it("switches to Tokens & cost, toggles Tokens|Cost, opens ModelPricesDialog from Unpriced button, expands Top threads, and jumps to thread", async () => {
    const onOpenThread = vi.fn();
    const entries: ServerProviderEntry[] = [
      makeProvider("codex", "codex"),
      makeProvider("claudeAgent", "claudeAgent"),
    ];
    const cards: Record<string, ThreadCard> = {
      "t-1": makeCard("t-1", "codex", "gpt-6.1-sol", {
        usedTokens: 64_000,
        totalProcessedTokens: 1_000_000,
        maxTokens: 200_000,
        inputTokens: 800_000,
        cachedInputTokens: 400_000,
        outputTokens: 200_000,
      }, { title: "Unpriced Codex thread" }),
      "t-2": makeCard("t-2", "claudeAgent", "claude-opus-5-5", {
        usedTokens: 40_000,
        totalProcessedTokens: 500_000,
        maxTokens: 200_000,
        inputTokens: 400_000,
        cachedInputTokens: 300_000,
        outputTokens: 100_000,
        cost: { amount: 2.5, currency: "USD" },
      }, { title: "Reported Claude thread" }),
      "t-3": makeCard("t-3", "codex", "gpt-6.1-sol", { usedTokens: 10_000, totalProcessedTokens: 90_000 }),
      "t-4": makeCard("t-4", "codex", "gpt-6.1-sol", { usedTokens: 10_000, totalProcessedTokens: 80_000 }),
      "t-5": makeCard("t-5", "codex", "gpt-6.1-sol", { usedTokens: 10_000, totalProcessedTokens: 70_000 }),
      "t-6": makeCard("t-6", "codex", "gpt-6.1-sol", { usedTokens: 10_000, totalProcessedTokens: 60_000 }, { title: "Sixth thread" }),
    };
    // Each GOAT thread ran the CLI session of the same id (card engineRef), so its history rows show under it.
    for (const card of Object.values(cards)) {
      cards[card.id] = { ...card, engineRef: { driver: card.engine.providerInstanceId === "claudeAgent" ? "claudeAgent" : "codex", id: card.id } };
    }

    const screen = mountScreen({
      entries,
      providersRefused: null,
      cards,
      usageLedger: ledgerFromSessions([
        { provider: "codex", sessionId: "t-1", model: "gpt-6.1-sol", input: 400_000, cacheRead: 400_000, output: 200_000 },
        { provider: "claude", sessionId: "t-2", model: "claude-opus-5-5", input: 100_000, cacheRead: 300_000, output: 100_000, reportedCostUsd: 2.5 },
        { provider: "codex", sessionId: "t-3", model: "gpt-6.1-sol", input: 90_000 },
        { provider: "codex", sessionId: "t-4", model: "gpt-6.1-sol", input: 80_000 },
        { provider: "codex", sessionId: "t-5", model: "gpt-6.1-sol", input: 70_000 },
        { provider: "codex", sessionId: "t-6", model: "gpt-6.1-sol", input: 60_000 },
      ]),
      onRefreshProviders: async () => {},
      onOpenThread,
      now: NOW,
    });
    await screen.render();
    const { host } = screen;

    // Default tab is Remaining -> switch to Tokens & cost
    const tokensTabBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Tokens & cost",
    );
    expect(tokensTabBtn).toBeTruthy();
    await act(async () => {
      tokensTabBtn?.click();
    });
    expect(readUsagePagePreferences().metric).toBe("tokens");

    // Hero, By type, 5-metric Totals row, By model, and subtle footnote
    expect(host.textContent).toContain("By type");
    expect(host.textContent).toContain("Processed");
    expect(host.textContent).toContain("Cached input");
    expect(host.textContent).toContain("Uncached input");
    expect(host.textContent).toContain("Output");
    expect(host.textContent).toContain("By model");

    // Top threads shows 5 rows by default + "Show all 6" toggle
    expect(host.querySelectorAll("[data-usage-thread-row]")).toHaveLength(5);
    expect(host.textContent).not.toContain("Sixth thread");
    const showAllBtn = [...host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Show all 6",
    );
    expect(showAllBtn).toBeTruthy();
    await act(async () => {
      showAllBtn?.click();
    });
    expect(host.querySelectorAll("[data-usage-thread-row]")).toHaveLength(6);
    expect(host.textContent).toContain("Sixth thread");

    // Clicking top thread calls onOpenThread
    const firstThreadRow = host.querySelector<HTMLButtonElement>('[data-usage-thread-row="t-1"]');
    await act(async () => {
      firstThreadRow?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("t-1");

    // Toggle Tokens | Cost metric
    const costToggle = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Cost",
    );
    expect(costToggle).toBeTruthy();
    await act(async () => {
      costToggle?.click();
    });
    expect(readUsagePagePreferences().metric).toBe("cost");
    expect(host.textContent).toContain("$2.50");

    // No inline price editor mounted until ModelPricesDialog opens
    expect(document.querySelector("[data-usage-price-overrides]")).toBeNull();

    // Clicking "Unpriced" button for gpt-6.1-sol opens ModelPricesDialog prefilled with "gpt-6.1-sol"
    const unpricedBtn = host.querySelector<HTMLButtonElement>('[data-usage-unpriced-model="gpt-6.1-sol"]');
    expect(unpricedBtn).not.toBeNull();
    await act(async () => {
      unpricedBtn?.click();
    });

    const modelInput = document.querySelector<HTMLInputElement>("#usage-price-model");
    expect(modelInput?.value).toBe("gpt-6.1-sol");

    const inputRate = document.querySelector<HTMLInputElement>("#usage-price-inputCostPerMillionTokens");
    const outputRate = document.querySelector<HTMLInputElement>("#usage-price-outputCostPerMillionTokens");
    const cacheRate = document.querySelector<HTMLInputElement>("#usage-price-cacheReadCostPerMillionTokens");
    expect(inputRate).not.toBeNull();
    expect(outputRate).not.toBeNull();
    expect(cacheRate).not.toBeNull();

    await act(async () => {
      if (inputRate) setInputValue(inputRate, "5");
      if (outputRate) setInputValue(outputRate, "15");
      if (cacheRate) setInputValue(cacheRate, "1");
    });

    const form = document.querySelector<HTMLFormElement>("[data-usage-price-overrides]");
    await act(async () => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(readLocalPriceOverrides()["gpt-6.1-sol"]).toEqual({
      inputCostPerMillionTokens: 5,
      outputCostPerMillionTokens: 15,
      cacheReadCostPerMillionTokens: 1,
    });
    // Unpriced button is replaced by estimated USD cost + cache savings shown
    expect(host.querySelector('[data-usage-unpriced-model="gpt-6.1-sol"]')).toBeNull();
    expect(host.textContent).toContain("Saved $1.60 cached");

    // Remove override inside dialog
    const removeBtn = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Remove price override for gpt-6.1-sol"]',
    );
    expect(removeBtn).not.toBeNull();
    await act(async () => {
      removeBtn?.click();
    });
    expect(readLocalPriceOverrides()["gpt-6.1-sol"]).toBeUndefined();
  });
});

describe("R1 safety regressions (prototype keys, non-slug drivers, numeric overflow, invalid timestamps)", () => {
  it("guards prototype-property driver and model names without crashes or $NaN", async () => {
    expect(driverToUsageProviderKind("toString")).toBeNull();
    expect(driverToUsageProviderKind("constructor")).toBeNull();
    expect(driverToUsageProviderKind("__proto__")).toBeNull();

    const entries = [
      makeProvider("inst-proto", "toString", {
        usage: {
          providerInstanceId: "inst-proto",
          checkedAt: CHECKED_AT,
          windows: [{ id: "w1", kind: "session", label: "Window", usedPercent: 20 }],
        },
      }),
      makeProvider("inst-ctor", "constructor"),
    ];

    const cards: Record<string, ThreadCard> = {
      "t-tostring": makeCard("t-tostring", "inst-proto", "toString", {
        usedTokens: 10_000,
        totalProcessedTokens: 100_000,
        inputTokens: 80_000,
        outputTokens: 20_000,
      }, { title: "Prototype model toString" }),
      "t-ctor": makeCard("t-ctor", "inst-ctor", "constructor", {
        usedTokens: 5_000,
        totalProcessedTokens: 50_000,
        inputTokens: 40_000,
        outputTokens: 10_000,
      }, { title: "Prototype model constructor" }),
    };

    const view = buildQuotaView(entries, NOW);
    // inst-proto has windows -> 1 section; inst-ctor is unknown with no windows -> omitted from Remaining
    expect(view.sections).toHaveLength(1);
    expect(view.sections[0]?.providerKind).toBeNull();
    expect(view.quiet).toHaveLength(0);

    const breakdown = aggregateThreadTokenUsage(cards, entries, {});
    expect(breakdown.totalTokens).toBe(150_000);
    expect(breakdown.totalCostUsd).toBeNull();
    expect(breakdown.topThreads.every((t) => t.costUsd === null)).toBe(true);

    const screen = mountScreen({
      entries,
      providersRefused: null,
      cards,
      usageLedger: ledgerFromSessions([
        { provider: "toString", sessionId: "t-tostring", model: "toString", input: 80_000, output: 20_000 },
        { provider: "constructor", sessionId: "t-ctor", model: "constructor", input: 40_000, output: 10_000 },
      ]),
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const { host } = screen;
    expect(host.textContent).not.toContain("NaN");

    // Switch to Tokens & cost and click Unpriced for "toString" -> must not crash or inject Function
    const tokensTabBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Tokens & cost",
    );
    await act(async () => {
      tokensTabBtn?.click();
    });

    const unpricedToString = host.querySelector<HTMLButtonElement>('[data-usage-unpriced-model="toString"]');
    expect(unpricedToString).not.toBeNull();
    await act(async () => {
      unpricedToString?.click();
    });
    const inputRate = document.querySelector<HTMLInputElement>("#usage-price-inputCostPerMillionTokens");
    expect(inputRate?.value).toBe("");
  });

  it("rejects corrupted localStorage with __proto__, bad JSON, and negative rates without polluting Object.prototype", () => {
    localStorage.setItem(PRICE_OVERRIDES_STORAGE_KEY, "{not-valid-json");
    expect(readLocalPriceOverrides()).toEqual({});

    localStorage.setItem(
      PRICE_OVERRIDES_STORAGE_KEY,
      '{"__proto__":{"polluted":true,"inputCostPerMillionTokens":1,"outputCostPerMillionTokens":2},"constructor":{"inputCostPerMillionTokens":1,"outputCostPerMillionTokens":2},"prototype":{"inputCostPerMillionTokens":1,"outputCostPerMillionTokens":2},"neg":{"inputCostPerMillionTokens":-1,"outputCostPerMillionTokens":2},"ok-model":{"inputCostPerMillionTokens":3,"outputCostPerMillionTokens":9}}',
    );
    const read = readLocalPriceOverrides();
    expect(Object.prototype).not.toHaveProperty("polluted");
    expect(Object.hasOwn(read, "__proto__")).toBe(false);
    expect(Object.hasOwn(read, "constructor")).toBe(false);
    expect(Object.hasOwn(read, "prototype")).toBe(false);
    expect(Object.hasOwn(read, "neg")).toBe(false);
    expect(read["ok-model"]).toEqual({
      inputCostPerMillionTokens: 3,
      outputCostPerMillionTokens: 9,
    });
  });

  it("falls back cleanly for non-slug entry.driver values instead of throwing ParseError", async () => {
    const badDrivers = ["", "123/bad.driver", "a".repeat(80), "has spaces!"];
    for (const bad of badDrivers) {
      expect(() => asV1DriverKind(bad)).not.toThrow();
    }

    const entries = badDrivers.map((driver, idx) =>
      makeProvider(`bad-${idx}`, driver, {
        usage: {
          providerInstanceId: `bad-${idx}`,
          checkedAt: CHECKED_AT,
          windows: [{ id: "w", kind: "session", label: "Window", usedPercent: 10 }],
        },
      }),
    );
    const view = buildQuotaView(entries, NOW);
    expect(view.sections).toHaveLength(badDrivers.length);

    const screen = mountScreen({
      entries,
      providersRefused: null,
      cards: {},
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    expect(screen.host.querySelectorAll("[data-usage-provider-section]")).toHaveLength(badDrivers.length);
  });

  it("prevents Infinity and NaN overflow in 1e305 price overrides and huge token sums", async () => {
    const hugeRate = {
      inputCostPerMillionTokens: 1e305,
      outputCostPerMillionTokens: 1e305,
    };
    expect(
      priceSnapshot(
        {
          usedTokens: 1e12,
          totalProcessedTokens: 1e12,
          inputTokens: 1e12,
          outputTokens: 1e12,
        },
        hugeRate,
      ).costUsd,
    ).toBeNull();

    expect(priceSnapshot({ usedTokens: 1_000_000 }, hugeRate).costUsd).toBe(1e305);

    const cards: Record<string, ThreadCard> = {
      "t-huge-1": makeCard("t-huge-1", "codex", "gpt-6.1-sol", {
        usedTokens: 1_000_000,
        totalProcessedTokens: 1_000_000,
        cost: { amount: 1e308, currency: "USD" },
      }),
      "t-huge-2": makeCard("t-huge-2", "codex", "gpt-6.1-sol", {
        usedTokens: 1_000_000,
        totalProcessedTokens: 1_000_000,
        cost: { amount: 1e308, currency: "USD" },
      }),
    };
    const breakdown = aggregateThreadTokenUsage(cards, [makeProvider("codex", "codex")], {});
    expect(breakdown.totalCostUsd).toBeNull();
    expect(breakdown.models[0]?.costUsd).toBeNull();

    const screen = mountScreen({
      entries: [makeProvider("codex", "codex")],
      providersRefused: null,
      cards,
      onRefreshProviders: async () => {},
      onOpenThread: () => {},
      now: NOW,
    });
    await screen.render();
    const tokensTabBtn = [...screen.host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
      (b) => b.textContent?.trim() === "Tokens & cost",
    );
    await act(async () => {
      tokensTabBtn?.click();
    });
    expect(screen.host.textContent).not.toContain("∞");
    expect(screen.host.textContent).not.toContain("Infinity");
    expect(screen.host.textContent).not.toContain("NaN");
  });

  it("sorts equal-token threads deterministically when updatedAt timestamps are invalid", () => {
    const entries = [makeProvider("codex", "codex")];
    const cards: Record<string, ThreadCard> = {
      "t-b": makeCard("t-b", "codex", "gpt-6.1-sol", { usedTokens: 10_000 }, { updatedAt: "not-a-date" }),
      "t-a": makeCard("t-a", "codex", "gpt-6.1-sol", { usedTokens: 10_000 }, { updatedAt: "" }),
      "t-c": makeCard("t-c", "codex", "gpt-6.1-sol", { usedTokens: 10_000 }, { updatedAt: "2026-11-30T11:00:00.000Z" }),
    };
    const breakdown = aggregateThreadTokenUsage(cards, entries, {});
    expect(breakdown.topThreads.map((t) => t.threadId)).toEqual(["t-c", "t-a", "t-b"]);
  });
});
