// @vitest-environment jsdom
// Part 6 done condition #6 (docs/lanes/goat2_ts_p6_usage_reconcile.md U1, U2): the same turns arrive from two sources
// (GOAT-run turns on the thread cards, the provider CLI history the host ledger reads) and the Usage page counts them
// once, from the history, as GOAT 1 does (apps/server/src/usage/UsageService.ts:96-102 @ 916b5ccc1b2).
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderCapabilities, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import { __setClientSettingsForTests } from "../../hooks/useSettings.ts";
import { V1I18n } from "../i18n.tsx";
import { aggregateLedgerBucket, type UsageLedgerBucket, type UsageLedgerSnapshot } from "./usageData.ts";
import { V1UsageScreen } from "./V1UsageScreen.tsx";
import { resetUsageLimitsRefreshForTests } from "./limitsRefresh.ts";
import fixture from "./usageReconcile.fixture.json";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const cards = fixture.cards as unknown as Record<string, ThreadCard>;
const week = fixture.week7d as unknown as UsageLedgerBucket;
const ledger: UsageLedgerSnapshot = {
  generatedAt: "2026-11-30T11:59:00.000Z",
  today: { ...week, window: "today" },
  week7d: week,
  month30d: { ...week, window: "month30d" },
  all: { ...week, window: "all" },
};

function codexEntry(): ServerProviderEntry {
  return {
    instanceId: "codex",
    driver: "codex",
    enabled: true,
    capabilities: {} as ProviderCapabilities,
    probe: {
      installed: true,
      version: "1.0.0",
      status: "ready",
      auth: { status: "authenticated", label: "ChatGPT Pro", email: "dev@example.com" },
      models: [],
      checkedAt: "2026-11-30T11:58:00.000Z",
    },
  };
}

let unmount: (() => void) | null = null;
let disposeSettings: Disposable | null = null;

async function mount(props: Partial<Parameters<typeof V1UsageScreen>[0]>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  unmount = () => {
    act(() => root.unmount());
    host.remove();
  };
  await act(async () => {
    root.render(
      <V1I18n>
        <V1UsageScreen
          entries={[codexEntry()]}
          providersRefused={null}
          cards={cards}
          onRefreshProviders={async () => {}}
          onOpenThread={() => {}}
          now={NOW}
          {...props}
        />
      </V1I18n>,
    );
  });
  const tokensTab = [...host.querySelectorAll<HTMLButtonElement>('[data-slot="toggle"]')].find(
    (button) => button.textContent?.trim() === "Tokens & cost",
  );
  await act(async () => {
    tokensTab?.click();
  });
  return host;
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

describe("Usage reconciles GOAT-run turns with the CLI history (fixture usageReconcile.fixture.json)", () => {
  it("counts each turn once: totals equal the history, never history plus the cards", () => {
    const breakdown = aggregateLedgerBucket({ bucket: week, cards });
    expect(breakdown.totalTokens).toBe(fixture.expected.totalTokens);
    expect(breakdown.sessionCount).toBe(fixture.expected.sessions);
    const cardsTotal = Object.values(cards).reduce((sum, card) => sum + (card.contextUsage?.totalProcessedTokens ?? 0), 0);
    expect(cardsTotal).toBe(fixture.expected.cardsContextTotal);
    expect(breakdown.totalTokens).not.toBe(fixture.expected.totalTokens + cardsTotal);
  });

  it("shows the history totals and each GOAT-run session under its thread, the terminal-only one as a CLI session", async () => {
    const onOpenThread = vi.fn();
    const host = await mount({ usageLedger: ledger, onOpenThread });

    expect(host.textContent).toContain("605K tokens · 3 sessions");
    expect(host.textContent).not.toContain("1.14M"); // history + cards
    expect(host.textContent).not.toContain("539K"); // cards alone

    for (const [threadId, title] of Object.entries(fixture.expected.threadRows)) {
      const row = host.querySelector<HTMLButtonElement>(`[data-usage-thread-row="${threadId}"]`);
      expect(row?.textContent).toContain(title);
      expect(row?.textContent).not.toContain("CLI session");
    }
    expect(host.querySelector('[data-usage-session-row="019ae5c2-7d10-codex-login"]')).toBeNull();
    expect(host.querySelector('[data-usage-session-row="8f3c2b1e-claude-notes"]')).toBeNull();
    const cliRow = host.querySelector('[data-usage-session-row="019ae5c2-9a44-terminal-only"]');
    expect(cliRow?.textContent).toContain("CLI session");

    await act(async () => {
      host.querySelector<HTMLButtonElement>('[data-usage-thread-row="thr_login"]')?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith("thr_login");
  });

  it("an engine session two threads claim stays a CLI session", async () => {
    const twin = { ...cards["thr_login"]!, id: "thr_twin", title: "Twin thread" };
    const host = await mount({ usageLedger: ledger, cards: { ...cards, thr_twin: twin } });
    expect(host.querySelector('[data-usage-thread-row="thr_login"]')).toBeNull();
    expect(host.querySelector('[data-usage-session-row="019ae5c2-7d10-codex-login"]')?.textContent).toContain("CLI session");
  });

  it("while the history is still being read it says so and never shows the cards' numbers", async () => {
    const host = await mount({ usageLedger: null });
    expect(host.textContent).toContain("Reading usage history…");
    expect(host.textContent).not.toContain("539K");
    expect(host.textContent).not.toContain("Fix login redirect");
  });

  it("when this machine cannot report usage it says so instead of showing the cards' numbers", async () => {
    const host = await mount({ usageLedger: null, usageLedgerUnavailable: true });
    expect(host.textContent).toContain("This machine could not report usage.");
    expect(host.textContent).not.toContain("539K");
  });

  it("when the feed fails after an answer, the last history totals stay and say they are no longer current", async () => {
    const host = await mount({ usageLedger: ledger, usageLedgerUnavailable: true });
    expect(host.textContent).toContain("605K tokens · 3 sessions");
    expect(host.querySelector('[data-usage-ledger-status="unavailable"]')?.textContent).toBe(
      "This machine could not report usage.",
    );
  });
});
