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
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts";
import { __setClientSettingsForTests } from "../../hooks/useSettings.ts";
import {
  aggregateThreadTokenUsage,
  asV1DriverKind,
  buildProviderUsageCards,
  driverToUsageProviderKind,
  estimateCostFromOverride,
  mapProviderEntryToUsageCard,
  PRICE_OVERRIDES_STORAGE_KEY,
  readLocalPriceOverrides,
  writeLocalPriceOverrides,
} from "./usageData.ts";
import { V1UsageScreen } from "./V1UsageScreen.tsx";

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
      auth: { status: "authenticated", label: `${driver} Pro`, email: `${driver}@example.com` },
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
  };
}

let unmount: (() => void) | null = null;
let disposeSettings: Disposable | null = null;

beforeEach(() => {
  localStorage.clear();
  disposeSettings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS });
  if (typeof globalThis.ResizeObserver === "undefined") {
    globalThis.ResizeObserver = class {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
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

describe("ProviderUsage -> UsageLimits mapping across all 7+ providers", () => {
  it("maps live windows across Codex, Claude, Antigravity, Cursor, Grok, OpenCode, Pi, and Muse", () => {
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
      makeProvider("claudeAgent", "claudeAgent", {
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "session", kind: "session", label: "Session", usedPercent: 45, resetsAt: "2026-11-30T14:30:00.000Z", windowDurationMins: 300 },
          ],
        },
      }),
      makeProvider("antigravity", "antigravity", {
        usage: {
          providerInstanceId: "antigravity",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "pro", kind: "session", label: "Gemini Pro", usedPercent: 18, resetsAt: "2026-11-30T16:00:00.000Z", windowDurationMins: 300 },
          ],
        },
      }),
      makeProvider("cursor", "cursor", {
        usage: {
          providerInstanceId: "cursor",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "totalPercentUsed", kind: "monthly", label: "Overall", usedPercent: 52, resetsAt: "2026-12-20T00:00:00.000Z" },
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
    ];

    const cards = buildProviderUsageCards(entries, NOW);
    expect(cards.map((c) => c.driver)).toEqual([
      "codex",
      "claudeAgent",
      "grok",
      "cursor",
      "opencode",
      "antigravity",
      "pi",
      "muse",
    ]);

    const byId = new Map(cards.map((c) => [c.instanceId, c]));
    expect(byId.get("codex")?.status).toBe("ready");
    expect(byId.get("codex")?.windows).toHaveLength(2);
    expect(byId.get("claudeAgent")?.driverLabel).toBe("Claude Code");
    expect(byId.get("antigravity")?.driverLabel).toBe("Antigravity");
    expect(byId.get("cursor")?.driverLabel).toBe("Cursor");
    expect(byId.get("grok")?.status).toBe("exhausted");
    expect(byId.get("opencode")?.status).toBe("stale");
    expect(byId.get("pi")?.status).toBe("unavailable");
    expect(byId.get("muse")?.status).toBe("unauthenticated");
  });

  it("clamps percentages, deduplicates window IDs, and honors exhausted=false over 100%", () => {
    const entry = makeProvider("codex", "codex", {
      usage: {
        providerInstanceId: "codex",
        checkedAt: CHECKED_AT,
        windows: [
          { id: "w1", kind: "session", label: "Burst", usedPercent: 140, exhausted: false, resetsAt: "2026-11-30T15:00:00.000Z" },
          { id: "w1", kind: "session", label: "Duplicate", usedPercent: 50 },
          { id: "w2", kind: "weekly", label: "Weekly", usedPercent: -12, resetsAt: "2026-12-05T12:00:00.000Z" },
        ],
      },
    });
    const mapped = mapProviderEntryToUsageCard(entry, NOW);
    expect(mapped.status).toBe("ready");
    expect(mapped.windows).toHaveLength(2);
    expect(mapped.windows[0]?.usedPercent).toBe(100);
    expect(mapped.windows[1]?.usedPercent).toBe(0);
  });
});

describe("Active thread token aggregation & local price overrides", () => {
  it("aggregates cards[*].contextUsage by provider, model, token type, and ranks top threads", () => {
    const entries = [
      makeProvider("codex", "codex"),
      makeProvider("claudeAgent", "claudeAgent"),
    ];
    const cards: Record<string, ThreadCard> = {
      "t-1": makeCard("t-1", "codex", "gpt-6.1-sol", {
        usedTokens: 45_000,
        totalProcessedTokens: 120_000,
        maxTokens: 200_000,
        inputTokens: 100_000,
        cachedInputTokens: 60_000,
        outputTokens: 20_000,
        cost: { amount: 0.42, currency: "USD" },
      }, { title: "Refactor auth pipeline" }),
      "t-2": makeCard("t-2", "claudeAgent", "claude-opus-5-5", {
        usedTokens: 80_000,
        totalProcessedTokens: 240_000,
        maxTokens: 200_000,
        inputTokens: 200_000,
        cachedInputTokens: 150_000,
        outputTokens: 40_000,
      }, { title: "Audit database indexes" }),
      "t-3": makeCard("t-3", "codex", "gpt-6.1-sol", undefined, { title: "Empty draft" }),
    };

    const breakdown = aggregateThreadTokenUsage(cards, entries, {
      "claude-opus-5-5": {
        inputCostPerMillionTokens: 15,
        outputCostPerMillionTokens: 75,
        cacheReadCostPerMillionTokens: 1.5,
      },
    });

    expect(breakdown.totalTokens).toBe(360_000);
    expect(breakdown.threadCount).toBe(2);
    expect(breakdown.totalCardCount).toBe(3);
    // Input split: codex uncached 40k + cached 60k; claude uncached 50k + cached 150k -> 210k/300k = 70%
    expect(breakdown.cacheHitRate).toBeCloseTo(0.7, 5);
    expect(breakdown.providerSegments.map((s) => [s.label, s.value])).toEqual([
      ["Claude Code", 240_000],
      ["Codex", 120_000],
    ]);
    expect(breakdown.topThreads.map((t) => t.threadId)).toEqual(["t-2", "t-1"]);
    // claude estimate: (50k*15 + 150k*1.5 + 40k*75)/1e6 = (0.75 + 0.225 + 3.0) = 3.975
    expect(breakdown.topThreads[0]?.costUsd).toBeCloseTo(3.975, 4);
    expect(breakdown.topThreads[0]?.costEstimated).toBe(true);
    expect(breakdown.topThreads[1]?.costUsd).toBeCloseTo(0.42, 4);
    expect(breakdown.topThreads[1]?.costEstimated).toBe(false);
    expect(breakdown.totalCostUsd).toBeCloseTo(4.395, 4);
    expect(breakdown.hasEstimatedCost).toBe(true);
  });

  it("persists local price overrides under goat2:usage-price-overrides.v1", () => {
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

    const est = estimateCostFromOverride(
      { usedTokens: 500_000 },
      saved["gpt-6.1-sol"],
    );
    expect(est).toBeCloseTo(1.25, 5);
  });
});

describe("V1UsageScreen rendering & interactions", () => {
  it("renders live rate limits, thread token share bars, top threads jump, refresh, and P6-U notice", async () => {
    const onRefreshProviders = vi.fn().mockResolvedValue(undefined);
    const onOpenThread = vi.fn();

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
      makeProvider("claudeAgent", "claudeAgent", {
        usage: {
          providerInstanceId: "claudeAgent",
          checkedAt: CHECKED_AT,
          windows: [
            { id: "weekly", kind: "weekly", label: "Weekly", usedPercent: 20, resetsAt: "2026-12-06T12:00:00.000Z", windowDurationMins: 10080 },
          ],
        },
      }),
    ];

    const cards: Record<string, ThreadCard> = {
      "thread-alpha": makeCard("thread-alpha", "codex", "gpt-6.1-sol", {
        usedTokens: 64_000,
        totalProcessedTokens: 180_000,
        maxTokens: 200_000,
        inputTokens: 140_000,
        cachedInputTokens: 90_000,
        outputTokens: 40_000,
        cost: { amount: 0.85, currency: "USD" },
      }, { title: "Implement usage dashboard" }),
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };

    await act(async () => {
      root.render(
        <V1UsageScreen
          entries={entries}
          providersRefused={null}
          cards={cards}
          onRefreshProviders={onRefreshProviders}
          onOpenThread={onOpenThread}
          now={NOW}
        />,
      );
    });

    // Section 1: lifted LimitWindows bars rendered for Codex & Claude Code
    expect(host.textContent).toContain("Codex · Personal");
    expect(host.textContent).toContain("65% left");
    expect(host.textContent).toContain("Claude Code");
    expect(host.textContent).toContain("80% left");

    // Section 2: lifted UsageShareBar + Top Threads clickable jump
    expect(host.textContent).toContain("Tokens by provider");
    expect(host.textContent).toContain("Token types");
    expect(host.textContent).toContain("Implement usage dashboard");
    const threadBtn = host.querySelector<HTMLButtonElement>('[data-usage-thread-row="thread-alpha"]');
    expect(threadBtn).not.toBeNull();
    await act(async () => {
      threadBtn!.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("thread-alpha");

    // Refresh button invokes onRefreshProviders
    const refreshBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]');
    expect(refreshBtn).not.toBeNull();
    await act(async () => {
      refreshBtn!.click();
    });
    expect(onRefreshProviders).toHaveBeenCalledTimes(1);

    // Honest P6-U backend disclosure
    const notice = host.querySelector('[data-usage-history-notice]');
    expect(notice?.textContent).toContain("UsageService");
    expect(notice?.textContent).toContain("24h / 7d / 30d / 90d");
  });

  it("handles provider filter toggle, refresh errors, and local price override save/delete", async () => {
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
    const cards: Record<string, ThreadCard> = {
      "t-est": makeCard("t-est", "codex", "gpt-6.1-sol", {
        usedTokens: 50_000,
        totalProcessedTokens: 1_000_000,
        inputTokens: 800_000,
        cachedInputTokens: 400_000,
        outputTokens: 200_000,
      }, { title: "Price override test thread" }),
    };

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };

    await act(async () => {
      root.render(
        <V1UsageScreen
          entries={entries}
          providersRefused={null}
          cards={cards}
          onRefreshProviders={onRefreshProviders}
          onOpenThread={() => {}}
          now={NOW}
        />,
      );
    });

    // Toggle Claude Code filter off -> hides Claude Code card
    const claudeChip = [...host.querySelectorAll<HTMLButtonElement>('div[aria-label="Filter providers"] button')].find(
      (b) => b.textContent?.includes("Claude Code"),
    );
    expect(claudeChip).toBeTruthy();
    await act(async () => {
      claudeChip!.click();
    });
    expect(host.querySelector('[data-usage-provider-card="claudeAgent"]')).toBeNull();
    expect(host.querySelector('[data-usage-provider-card="codex"]')).not.toBeNull();

    // Refresh failure renders calm alert banner
    const refreshBtn = host.querySelector<HTMLButtonElement>('button[aria-label="Refresh provider limits"]')!;
    await act(async () => {
      refreshBtn.click();
    });
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Host offline");

    // Open price overrides editor, submit override for gpt-6.1-sol, verify localStorage persistence + delete
    const addBtn = [...host.querySelectorAll<HTMLButtonElement>('[data-usage-price-overrides] button')].find(
      (b) => b.textContent?.includes("Add override"),
    )!;
    await act(async () => {
      addBtn.click();
    });

    const setInputValue = (el: HTMLInputElement, value: string) => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(el, value);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    };

    const modelInput = host.querySelector<HTMLInputElement>("#usage-price-model")!;
    const inputRate = host.querySelector<HTMLInputElement>("#usage-price-inputCostPerMillionTokens")!;
    const outputRate = host.querySelector<HTMLInputElement>("#usage-price-outputCostPerMillionTokens")!;
    await act(async () => {
      setInputValue(modelInput, "gpt-6.1-sol");
      setInputValue(inputRate, "5");
      setInputValue(outputRate, "15");
    });

    const form = host.querySelector<HTMLFormElement>("[data-usage-price-overrides] form")!;
    await act(async () => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(readLocalPriceOverrides()["gpt-6.1-sol"]).toEqual({
      inputCostPerMillionTokens: 5,
      outputCostPerMillionTokens: 15,
    });
    expect(host.textContent).toContain("~$7.00");

    const removeBtn = host.querySelector<HTMLButtonElement>(
      'button[aria-label="Remove price override for gpt-6.1-sol"]',
    )!;
    await act(async () => {
      removeBtn.click();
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

    const providerCards = buildProviderUsageCards(entries, NOW);
    expect(providerCards).toHaveLength(2);
    expect(providerCards[0]?.providerKind).toBeNull();

    const breakdown = aggregateThreadTokenUsage(cards, entries, {});
    expect(breakdown.totalTokens).toBe(150_000);
    expect(breakdown.totalCostUsd).toBeNull();
    expect(breakdown.topThreads.every((t) => t.costUsd === null)).toBe(true);

    // Mount V1UsageScreen and click the quick-fill chip for "toString" -> must not crash or inject Function
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };
    await act(async () => {
      root.render(
        <V1UsageScreen
          entries={entries}
          providersRefused={null}
          cards={cards}
          onRefreshProviders={async () => {}}
          onOpenThread={() => {}}
          now={NOW}
        />,
      );
    });
    expect(host.textContent).not.toContain("NaN");

    const addBtn = [...host.querySelectorAll<HTMLButtonElement>("[data-usage-price-overrides] button")].find(
      (b) => b.textContent?.includes("Add override"),
    )!;
    await act(async () => {
      addBtn.click();
    });
    const toStringChip = [...host.querySelectorAll<HTMLButtonElement>("[data-usage-price-overrides] form button")].find(
      (b) => b.textContent === "toString",
    )!;
    await act(async () => {
      toStringChip.click();
    });
    const inputRate = host.querySelector<HTMLInputElement>("#usage-price-inputCostPerMillionTokens")!;
    expect(inputRate.value).toBe("");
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
    const mapped = buildProviderUsageCards(entries, NOW);
    expect(mapped).toHaveLength(badDrivers.length);

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };
    await act(async () => {
      root.render(
        <V1UsageScreen
          entries={entries}
          providersRefused={null}
          cards={{}}
          onRefreshProviders={async () => {}}
          onOpenThread={() => {}}
          now={NOW}
        />,
      );
    });
    expect(host.querySelectorAll("[data-usage-provider-card]")).toHaveLength(badDrivers.length);
  });

  it("prevents Infinity and NaN overflow in 1e305 price overrides and huge token sums", async () => {
    const hugeRate = {
      inputCostPerMillionTokens: 1e305,
      outputCostPerMillionTokens: 1e305,
    };
    // 1e12 tokens / 1e6 * 1e305 = 1e311 -> Infinity -> must return null
    expect(
      estimateCostFromOverride(
        {
          usedTokens: 1e12,
          totalProcessedTokens: 1e12,
          inputTokens: 1e12,
          outputTokens: 1e12,
        },
        hugeRate,
      ),
    ).toBeNull();

    // 1_000_000 tokens / 1_000_000 * 1e305 = 1e305 (stays finite because divide happens before multiply!)
    expect(
      estimateCostFromOverride(
        { usedTokens: 1_000_000 },
        hugeRate,
      ),
    ).toBe(1e305);

    // Two cards each with 1e308 cost -> sum overflows -> totalCostUsd returns null, never Infinity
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

    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    unmount = () => {
      act(() => root.unmount());
      host.remove();
    };
    await act(async () => {
      root.render(
        <V1UsageScreen
          entries={[makeProvider("codex", "codex")]}
          providersRefused={null}
          cards={cards}
          onRefreshProviders={async () => {}}
          onOpenThread={() => {}}
          now={NOW}
        />,
      );
    });
    expect(host.textContent).not.toContain("∞");
    expect(host.textContent).not.toContain("Infinity");
    expect(host.textContent).not.toContain("NaN");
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
