// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  ContextUsageRing,
  formatContextCost,
  formatContextRemainingPercentage,
  formatContextTokens,
  summarizeContextUsage,
} from "./ContextUsageRing.tsx";
import {
  COMPOSER_USAGE_THRESHOLD_PERCENT,
  deriveComposerUsageThreshold,
  deriveStatusBanners,
  detectRunRateLimitMessage,
  StatusBanners,
} from "./StatusBanners.tsx";
import type { UsageSelection } from "../agents/usageSelection.ts";
import { subscribeModelPickerToggle } from "../ui-state/v1ShortcutsDispatch.ts";
import { HostClient } from "../host/client.ts";
import type { ConnectionState, Transport } from "../host/transport.ts";
import type { LogLine } from "../host/wire.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

describe("ContextUsageRing", () => {
  it.each([0, -1, Number.NaN, 220_000])("ignores invalid compaction threshold %s", (autoCompactThreshold) => {
    const summary = summarizeContextUsage({ usedTokens: 2, maxTokens: 200_000, autoCompactThreshold });
    expect(summary?.autoCompactRatio).toBeNull();
  });

  it("keeps unavailable diagnostics out of the popover and hides unrecognized raw causes", () => {
    const host = render(createElement(ContextUsageRing, {
      usage: { usedTokens: 100, autoCompactThreshold: 160_000, compactsAutomatically: true, cacheMissCause: "free form" },
    }));
    act(() => host.querySelector<HTMLButtonElement>("[data-context-usage-btn]")!.click());
    expect(document.querySelector("[data-context-ceiling]")).toBeNull();
    const miss = document.querySelector("[data-context-cache-miss]");
    expect(miss?.textContent).toContain("Unknown cause");
    expect(miss?.textContent).not.toContain("free form");
  });

  it("formats tokens, percentages, remaining share, and costs accurately", () => {
    expect(formatContextTokens(850)).toBe("850");
    expect(formatContextTokens(12400)).toBe("12k");
    expect(formatContextTokens(1_500_000)).toBe("1.5m");
    expect(formatContextRemainingPercentage(5.4)).toBe("94.6%");
    expect(formatContextRemainingPercentage(72.6)).toBe("27%");
    expect(formatContextCost({ amount: 0.0042, currency: "USD" })).toBe("USD 0.0042");
    expect(formatContextCost({ amount: 1.25, currency: "USD" })).toBe("USD 1.25");

    const summary = summarizeContextUsage({
      usedTokens: 185_000,
      maxTokens: 200_000,
      totalProcessedTokens: 420_000,
      compactsAutomatically: true,
      autoCompactThreshold: 190_000,
      cost: { amount: 0.42, currency: "USD" },
    });
    expect(summary?.overloaded).toBe(true);
    expect(summary?.formattedUsedPercentage).toBe("93%");
    expect(summary?.formattedRemainingPercentage).toBe("7%");
    expect(summary?.costLabel).toBe("USD 0.42");
  });

  it("renders live store.usage token counts and opens tooltip popover on click", () => {
    const host = render(
      createElement(ContextUsageRing, {
        usage: {
          usedTokens: 50_000,
          maxTokens: 200_000,
          totalProcessedTokens: 120_000,
          compactsAutomatically: true,
        },
        modelName: "gpt-5",
      }),
    );

    const btn = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button");
    expect(btn?.getAttribute("aria-label")).toBe("Context window 25% used");
    expect(btn?.style.minWidth).toBe("24px");
    expect(btn?.style.height).toBe("24px");
    const inlinePct = btn?.querySelector<HTMLSpanElement>("[data-context-usage-pct]");
    expect(inlinePct?.textContent).toBe("25%");
    expect(inlinePct?.style.color).toBe("var(--goat2-muted, #5E5E64)");
    const svg = btn?.querySelector("svg");
    expect(svg?.getAttribute("width")).toBe("14");
    expect(svg?.getAttribute("height")).toBe("14");
    expect(svg?.getAttribute("viewBox")).toBe("0 0 16 16");
    const trackCircle = svg?.querySelector("circle");
    expect(trackCircle?.getAttribute("r")).toBe("5.75");
    expect(trackCircle?.getAttribute("stroke-width")).toBe("1.75");

    act(() => btn!.click());
    const popover = document.querySelector("[data-context-usage-popover]");
    expect(popover).not.toBeNull();
    expect(popover?.textContent).toContain("25% used (75% left)");
    expect(popover?.textContent).toContain("50k / 200k tokens");
    expect(popover?.textContent).toContain("Total processed");
    expect(popover?.textContent).toContain("120k");
    expect(popover?.textContent).toContain("gpt-5");
  });

  it("handles null usage honestly before first report", () => {
    const host = render(createElement(ContextUsageRing, { usage: null }));
    const btn = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button");
    expect(btn?.getAttribute("aria-label")).toBe("Context window: No usage reported yet");
    expect(btn?.style.width).toBe("24px");
    expect(btn?.querySelector("[data-context-usage-pct]")).toBeNull();
  });

  it("prefers reported capacity, falls back only to valid capacity, and keeps unknown usage unknown", () => {
    expect(summarizeContextUsage({ usedTokens: 50, maxTokens: 100 }, 200)?.usedPercentage).toBe(50);
    expect(summarizeContextUsage({ usedTokens: 50 }, 200)?.usedPercentage).toBe(25);
    expect(summarizeContextUsage({ usedTokens: 50 }, 200)?.compactsAutomatically).toBe(true);
    expect(summarizeContextUsage({ usedTokens: 50, compactsAutomatically: false }, 200)?.compactsAutomatically).toBe(false);
    expect(summarizeContextUsage({ usedTokens: 50, maxTokens: 0 }, 0)?.usedPercentage).toBeNull();
    expect(summarizeContextUsage(null, 200)).toBeNull();
  });

  it("keeps compact interactive while moving into the popup and closes on Escape", () => {
    vi.useFakeTimers();
    const compact = vi.fn();
    render(createElement(ContextUsageRing, { usage: { usedTokens: 5, maxTokens: 10 }, onCompact: compact }));
    const trigger = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button")!;
    act(() => trigger.click());
    const popup = document.querySelector<HTMLElement>("[data-context-usage-popover]")!;
    const action = [...popup.querySelectorAll("button")].find((button) => button.textContent === "Compact context")!;
    act(() => { vi.advanceTimersByTime(20); });
    expect(document.activeElement).toBe(action);
    expect(popup.getAttribute("aria-label")).toBe("Context window");
    act(() => { trigger.dispatchEvent(new MouseEvent("mouseout", { bubbles: true })); popup.dispatchEvent(new MouseEvent("mouseover", { bubbles: true })); vi.advanceTimersByTime(200); });
    act(() => action.click());
    expect(compact).toHaveBeenCalledOnce();
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })));
    expect(document.querySelector("[data-context-usage-popover]")).toBeNull();
    vi.useRealTimers();
  });

  it("stops Escape propagation and ignores IME composition when closing the popover", () => {
    render(createElement(ContextUsageRing, { usage: { usedTokens: 5, maxTokens: 10 } }));
    const trigger = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button")!;
    act(() => trigger.click());
    expect(document.querySelector("[data-context-usage-popover]")).not.toBeNull();

    // IME composition Escape must not close the popover.
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true }));
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", keyCode: 229, bubbles: true, cancelable: true }));
    });
    expect(document.querySelector("[data-context-usage-popover]")).not.toBeNull();

    // Plain Escape prevents default and stops propagation before bubble listeners on window.
    const windowBubbleListener = vi.fn();
    window.addEventListener("keydown", windowBubbleListener);
    try {
      const esc = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      act(() => {
        document.dispatchEvent(esc);
      });
      expect(esc.defaultPrevented).toBe(true);
      expect(windowBubbleListener).not.toHaveBeenCalled();
      expect(document.querySelector("[data-context-usage-popover]")).toBeNull();
    } finally {
      window.removeEventListener("keydown", windowBubbleListener);
    }
  });
});

describe("StatusBanners", () => {
  it("distinguishes offline, host crash disconnect, reconnecting, and fenced states", () => {
    const offline = deriveStatusBanners({ connection: "closed", everConnected: false, demo: null });
    expect(offline.map((b) => b.kind)).toEqual(["offline"]);

    const crashed = deriveStatusBanners({ connection: "closed", everConnected: true, disconnectCount: 1 });
    expect(crashed.map((b) => b.kind)).toEqual(["host-crash"]);
    expect(crashed[0]?.urgent).toBe(true);

    const reconnecting = deriveStatusBanners({ connection: "connecting", everConnected: true });
    expect(reconnecting.map((b) => b.kind)).toEqual(["reconnecting"]);

    const fenced = deriveStatusBanners({ connection: "open", fenced: true });
    expect(fenced.map((b) => b.kind)).toEqual(["fenced"]);
  });

  it("detects provider usage exhaustion and run rate-limit errors, clearing once a new run starts", () => {
    const exhausted = deriveStatusBanners({
      connection: "open",
      providerUsage: {
        state: "value",
        kind: "session",
        stale: false,
        exhausted: true,
        low: true,
        remainingPercent: 0,
        label: "5-hour window",
        checkedAt: "2026-11-30T00:00:00Z",
        resetsAt: "2026-11-30T05:00:00Z",
      },
    });
    expect(exhausted.map((b) => b.kind)).toEqual(["rate-limit"]);
    expect(exhausted[0]?.label).toBe("Usage limit reached");

    const rateLimitedLines: LogLine[] = [
      { v: 1, seq: 1, at: "2026-11-30T00:00:00Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null },
      { v: 1, seq: 2, at: "2026-11-30T00:00:01Z", type: "run.finished", runId: "r-1", outcome: "failed", reason: "HTTP 429 Too Many Requests: rate limit exceeded" },
    ];
    expect(detectRunRateLimitMessage(rateLimitedLines, "failed")).toContain("rate limit exceeded");

    const recoveredLines: LogLine[] = [
      ...rateLimitedLines,
      { v: 1, seq: 3, at: "2026-11-30T00:01:00Z", type: "run.started", runId: "r-2", inputIds: [], generation: 1, engineRef: null },
    ];
    expect(detectRunRateLimitMessage(recoveredLines, "running")).toBeNull();

    const host = render(createElement(StatusBanners, { items: exhausted }));
    expect(document.querySelector('[data-status-banner="rate-limit"]')?.textContent).toContain("5-hour window");
  });

  it("does not trigger host-crash banner on clean HostClient.close() and guards invalid resetsAt timestamps", () => {
    const stateListeners = new Set<(s: ConnectionState) => void>();
    let currentState: ConnectionState = "open";
    const emitState = (next: ConnectionState) => {
      currentState = next;
      for (const cb of stateListeners) cb(next);
    };
    const transport: Transport = {
      get state() {
        return currentState;
      },
      send: () => {},
      onFrame: () => () => {},
      onState: (cb) => {
        stateListeners.add(cb);
        return () => stateListeners.delete(cb);
      },
      close() {
        emitState("closed");
      },
    };
    const client = new HostClient(transport, {
      outbox: { load: () => [], save: () => {} },
      cache: null,
      demo: null,
    });

    // Clean shutdown via client.close(): must NOT increment disconnectCount or show host-crash banner.
    client.close();
    const afterCleanClose = client.getSnapshot();
    expect(afterCleanClose.connection).toBe("closed");
    expect(afterCleanClose.intentionallyClosed).toBe(true);
    expect(afterCleanClose.disconnectCount).toBe(0);
    expect(
      deriveStatusBanners({
        connection: afterCleanClose.connection,
        everConnected: afterCleanClose.everConnected,
        disconnectCount: afterCleanClose.disconnectCount,
        intentionallyClosed: afterCleanClose.intentionallyClosed,
      }),
    ).toEqual([]);

    // Reopen then unexpected drop: MUST increment disconnectCount and show host-crash banner.
    emitState("open");
    emitState("closed");
    const afterCrash = client.getSnapshot();
    expect(afterCrash.intentionallyClosed).toBe(false);
    expect(afterCrash.disconnectCount).toBe(1);
    expect(
      deriveStatusBanners({
        connection: afterCrash.connection,
        everConnected: afterCrash.everConnected,
        disconnectCount: afterCrash.disconnectCount,
        intentionallyClosed: afterCrash.intentionallyClosed,
      }).map((b) => b.kind),
    ).toEqual(["host-crash"]);

    // Invalid resetsAt timestamp must never print "Invalid Date".
    const invalidResetBanners = deriveStatusBanners({
      connection: "open",
      providerUsage: {
        state: "value",
        kind: "session",
        stale: false,
        exhausted: true,
        low: true,
        remainingPercent: 0,
        label: "Session quota",
        checkedAt: "2026-11-30T00:00:00Z",
        resetsAt: "not-a-real-timestamp",
      },
    });
    expect(invalidResetBanners).toHaveLength(1);
    expect(invalidResetBanners[0]?.detail).not.toContain("Invalid Date");
    expect(invalidResetBanners[0]?.detail).toContain("Session quota is exhausted.");
  });
});

function stripCommentsAndTokenFallbacks(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .split("\n")
    .map((line) => line.replace(/\/\/.*$/, ""))
    .join("\n")
    .replace(/var\(--goat2-[^)]+\)/g, "");
}

describe("threads danger CSS token discipline", () => {
  it("uses var(--goat2-danger, #D83A3A) for overloaded ContextUsageRing stroke and popover text", () => {
    const host = render(
      createElement(ContextUsageRing, {
        usage: {
          usedTokens: 192_000,
          maxTokens: 200_000,
        },
      }),
    );

    const ringRoot = document.querySelector("[data-context-usage-ring]");
    expect(ringRoot?.getAttribute("data-context-overloaded")).toBe("true");

    const circles = document.querySelectorAll("svg circle");
    expect(circles).toHaveLength(2);
    expect(circles[1]?.getAttribute("stroke")).toBe("var(--goat2-danger, #D83A3A)");

    const btn = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button");
    expect(btn).not.toBeNull();
    const inlinePct = btn?.querySelector<HTMLSpanElement>("[data-context-usage-pct]");
    expect(inlinePct?.textContent).toBe("96%");
    expect(inlinePct?.style.color).toBe("var(--goat2-danger, #D83A3A)");
    act(() => btn?.click());

    const popover = document.querySelector("[data-context-usage-popover]");
    expect(popover).not.toBeNull();
    const pctDiv = Array.from(popover?.querySelectorAll("div") ?? []).find((el) =>
      el.textContent?.includes("96% used") && el.style.color === "var(--goat2-danger, #D83A3A)",
    );
    expect(pctDiv).toBeDefined();
    expect(pctDiv?.style.color).toBe("var(--goat2-danger, #D83A3A)");
  });

  it("uses var(--goat2-danger, #D83A3A) for urgent StatusBanners dot and muted token for non-urgent", () => {
    const host = render(
      createElement(StatusBanners, {
        items: [
          { id: "crash", kind: "host-crash", label: "Host disconnected", detail: "Lost host", urgent: true },
          { id: "offline", kind: "offline", label: "Offline", detail: "Not connected" },
        ],
      }),
    );

    const urgentDot = document.querySelector<HTMLSpanElement>('[data-status-banner="host-crash"] > span[aria-hidden="true"]');
    expect(urgentDot?.style.backgroundColor).toBe("var(--goat2-danger, #D83A3A)");

    const normalDot = document.querySelector<HTMLSpanElement>('[data-status-banner="offline"] > span[aria-hidden="true"]');
    expect(normalDot?.style.backgroundColor).toBe("var(--goat2-muted, #5E5E64)");
  });

  it("defines --goat2-danger tokens in app.css for :root, html.dark, and dark high-contrast", () => {
    const appCss = fs.readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const darkBlock = appCss.match(/html\.dark\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    const darkHighContrastBlock =
      appCss.match(/html\.dark\[data-high-contrast="true"\]\s*\{([\s\S]*?)\}/)?.[1] ?? "";

    expect(rootBlock).toContain("--goat2-danger: #D83A3A;");
    expect(darkBlock).toContain("--goat2-danger: #F87171;");
    expect(darkHighContrastBlock).toContain("--goat2-danger: #FCA5A5;");
  });

  it("leaves zero raw non-fallback hex literals in ContextUsageRing.tsx and StatusBanners.tsx", () => {
    const rawHexRe = /#[0-9a-fA-F]{3,8}\b/g;
    for (const filename of ["ContextUsageRing.tsx", "StatusBanners.tsx"]) {
      const source = fs.readFileSync(path.resolve(import.meta.dirname, filename), "utf8");
      const cleaned = stripCommentsAndTokenFallbacks(source);
      const matches = cleaned.match(rawHexRe);
      expect(matches, `${filename} contains raw non-fallback hexes: ${matches?.join(", ")}`).toBeNull();
    }
  });
});

function makeUsage(overrides: Partial<UsageSelection> = {}): UsageSelection {
  return {
    state: "value",
    stale: false,
    checkedAt: "2026-11-30T00:00:00Z",
    label: "5-hour window",
    kind: "session",
    remainingPercent: 50,
    low: false,
    exhausted: false,
    resetsAt: null,
    ...overrides,
  };
}

function clearRendered() {
  cleanup?.();
  cleanup = null;
}

describe("U-17 composer usage threshold & 1-click recovery", () => {
  it("deriveComposerUsageThreshold stays silent below 80%, warns at 80%/92%, exhausts at 100%/exhausted, and guards invalid resetsAt", () => {
    expect(COMPOSER_USAGE_THRESHOLD_PERCENT).toBe(80);

    // Silent cases: null/undefined, non-value states, stale (even when high/exhausted), non-finite remaining, < 80% used
    expect(deriveComposerUsageThreshold(null)).toBeNull();
    expect(deriveComposerUsageThreshold(undefined)).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ state: "unknown", remainingPercent: 5 }))).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ state: "unavailable", remainingPercent: 5 }))).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ stale: true, remainingPercent: 5 }))).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ stale: true, exhausted: true, remainingPercent: 0 }))).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ remainingPercent: null, exhausted: false }))).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ remainingPercent: Number.NaN, exhausted: null }))).toBeNull();
    expect(deriveComposerUsageThreshold(makeUsage({ remainingPercent: 100 }))).toBeNull(); // 0% used
    expect(deriveComposerUsageThreshold(makeUsage({ remainingPercent: 50 }))).toBeNull(); // 50% used
    expect(deriveComposerUsageThreshold(makeUsage({ remainingPercent: 21 }))).toBeNull(); // 79% used

    // Exact 80% threshold -> warning
    const at80 = deriveComposerUsageThreshold(makeUsage({ remainingPercent: 20 }));
    expect(at80).toEqual({
      level: "warning",
      usedPercent: 80,
      remainingPercent: 20,
      label: "80% quota",
      detail: "5-hour window: 80% used (20% left). Click to switch models.",
      resetsAt: null,
    });

    // 92% used with valid reset timestamp -> warning
    const at92 = deriveComposerUsageThreshold(
      makeUsage({ remainingPercent: 8, resetsAt: "2026-11-30T05:00:00Z" }),
    );
    expect(at92?.level).toBe("warning");
    expect(at92?.usedPercent).toBe(92);
    expect(at92?.remainingPercent).toBe(8);
    expect(at92?.label).toBe("92% quota");
    expect(at92?.resetsAt).toBe("2026-11-30T05:00:00Z");
    expect(at92?.detail).toContain("5-hour window: 92% used (8% left). Resets ");
    expect(at92?.detail).toContain("Click to switch models.");
    expect(at92?.detail).not.toContain("Invalid Date");

    // 100% used (remainingPercent === 0) -> exhausted
    const at100 = deriveComposerUsageThreshold(makeUsage({ remainingPercent: 0, exhausted: false }));
    expect(at100).toEqual({
      level: "exhausted",
      usedPercent: 100,
      remainingPercent: 0,
      label: "Quota reached",
      detail: "5-hour window is exhausted. Switch models to continue.",
      resetsAt: null,
    });

    // exhausted: true (even with null or positive remainingPercent) -> exhausted
    const flaggedExhausted = deriveComposerUsageThreshold(
      makeUsage({ exhausted: true, remainingPercent: null, label: null }),
    );
    expect(flaggedExhausted).toEqual({
      level: "exhausted",
      usedPercent: 100,
      remainingPercent: 0,
      label: "Quota reached",
      detail: "Provider usage is exhausted. Switch models to continue.",
      resetsAt: null,
    });

    // Invalid resetsAt must never produce "Invalid Date"
    const invalidResetWarn = deriveComposerUsageThreshold(
      makeUsage({ remainingPercent: 10, resetsAt: "not-a-timestamp" }),
    );
    expect(invalidResetWarn?.resetsAt).toBeNull();
    expect(invalidResetWarn?.detail).not.toContain("Invalid Date");
    expect(invalidResetWarn?.detail).toBe("5-hour window: 90% used (10% left). Click to switch models.");

    const invalidResetExhausted = deriveComposerUsageThreshold(
      makeUsage({ exhausted: true, remainingPercent: 0, resetsAt: "bogus-date" }),
    );
    expect(invalidResetExhausted?.resetsAt).toBeNull();
    expect(invalidResetExhausted?.detail).not.toContain("Invalid Date");
    expect(invalidResetExhausted?.detail).toBe("5-hour window is exhausted. Switch models to continue.");
  });

  it("StatusBanners provides 1-click switch-model and retry recovery on rate-limit banners and none on non-rate-limit banners", () => {
    const usageBanners = deriveStatusBanners({
      connection: "open",
      providerUsage: makeUsage({ exhausted: true, remainingPercent: 0 }),
    });
    expect(usageBanners).toHaveLength(1);
    expect(usageBanners[0]?.recovery).toBe("switch-model");

    const runRateLimitLines: LogLine[] = [
      { v: 1, seq: 1, at: "2026-11-30T00:00:00Z", type: "run.started", runId: "r-1", inputIds: [], generation: 1, engineRef: null },
      { v: 1, seq: 2, at: "2026-11-30T00:00:01Z", type: "run.finished", runId: "r-1", outcome: "failed", reason: "HTTP 429 Too Many Requests" },
    ];
    const runBanners = deriveStatusBanners({
      connection: "open",
      lines: runRateLimitLines,
      cardStatus: "failed",
    });
    expect(runBanners).toHaveLength(1);
    expect(runBanners[0]?.recovery).toBe("retry-or-switch");

    // Rate-limit-usage banner with explicit onSwitchModel and no onRetry
    const onSwitchModel = vi.fn();
    render(createElement(StatusBanners, { items: usageBanners, onSwitchModel }));
    const switchBtn = document.querySelector<HTMLButtonElement>('[data-status-banner-action="switch-model"]');
    expect(switchBtn).not.toBeNull();
    expect(switchBtn?.textContent).toBe("Switch model");
    expect(document.querySelector('[data-status-banner-action="retry"]')).toBeNull();
    act(() => switchBtn!.click());
    expect(onSwitchModel).toHaveBeenCalledTimes(1);
    clearRendered();

    // Rate-limit-run banner with onRetry and fallback requestToggleModelPicker()
    const onRetry = vi.fn();
    const pickerListener = vi.fn(() => true);
    const unsub = subscribeModelPickerToggle(pickerListener);
    try {
      render(createElement(StatusBanners, { items: runBanners, onRetry }));
      const retryBtn = document.querySelector<HTMLButtonElement>('[data-status-banner-action="retry"]');
      const fallbackSwitchBtn = document.querySelector<HTMLButtonElement>(
        '[data-status-banner-action="switch-model"]',
      );
      expect(retryBtn?.textContent).toBe("Retry");
      expect(fallbackSwitchBtn?.textContent).toBe("Switch model");

      act(() => retryBtn!.click());
      expect(onRetry).toHaveBeenCalledTimes(1);

      act(() => fallbackSwitchBtn!.click());
      expect(pickerListener).toHaveBeenCalledTimes(1);
      expect(pickerListener).toHaveBeenCalledWith({ inSideChat: false });
    } finally {
      unsub();
    }
    clearRendered();

    // Side-chat banner routes Switch model to inSideChat: true
    const sidePickerListener = vi.fn(() => true);
    const unsubSide = subscribeModelPickerToggle(sidePickerListener);
    try {
      render(
        createElement(
          "div",
          { "data-side-chat-surface": "side-1" },
          createElement(StatusBanners, { items: runBanners }),
        ),
      );
      const sideSwitchBtn = document.querySelector<HTMLButtonElement>(
        '[data-status-banner-action="switch-model"]',
      );
      act(() => sideSwitchBtn!.click());
      expect(sidePickerListener).toHaveBeenCalledWith({ inSideChat: true });
    } finally {
      unsubSide();
    }
    clearRendered();

    // Non-rate-limit banners (offline, host-crash, fenced) must NOT render recovery actions
    const nonRateLimitItems = [
      ...deriveStatusBanners({ connection: "closed", everConnected: false, demo: null }),
      ...deriveStatusBanners({ connection: "closed", everConnected: true, disconnectCount: 1 }),
      ...deriveStatusBanners({ connection: "open", fenced: true }),
    ];
    expect(nonRateLimitItems.map((b) => b.kind)).toEqual(["offline", "host-crash", "fenced"]);
    render(
      createElement(StatusBanners, {
        items: nonRateLimitItems,
        onRetry: vi.fn(),
        onSwitchModel: vi.fn(),
      }),
    );
    expect(document.querySelectorAll("[data-status-banner-action]")).toHaveLength(0);
    clearRendered();

    // H-41 Reconnect Banner & ENOSPC disk-full banner: render explicit action buttons only when handlers are provided
    const onReconnect = vi.fn();
    const onOpenStorage = vi.fn();
    const h41Items = [
      ...deriveStatusBanners({ connection: "closed", everConnected: true, disconnectCount: 3 }),
      ...deriveStatusBanners({ connection: "open", diskFull: true }),
    ];
    expect(h41Items.map((b) => b.kind)).toEqual(["host-crash", "disk-full"]);
    expect(h41Items[0]?.detail).toContain("3");
    render(
      createElement(StatusBanners, {
        items: h41Items,
        onReconnect,
        onOpenStorage,
      }),
    );
    const reconnectBtn = document.querySelector<HTMLButtonElement>('[data-status-banner-action="reconnect"]');
    const storageBtn = document.querySelector<HTMLButtonElement>('[data-status-banner-action="open-storage"]');
    expect(reconnectBtn).not.toBeNull();
    expect(storageBtn).not.toBeNull();
    act(() => reconnectBtn!.click());
    act(() => storageBtn!.click());
    expect(onReconnect).toHaveBeenCalledTimes(1);
    expect(onOpenStorage).toHaveBeenCalledTimes(1);
  });
});

describe("PRD Part 2: 65% context fork pre-compaction action", () => {
  it("hides pre-compact fork below 65% and shows interactive dialog button at >= 65%", () => {
    const onPreCompactFork = vi.fn();
    render(
      createElement(ContextUsageRing, {
        usage: { usedTokens: 64_000, maxTokens: 100_000 },
        onPreCompactFork,
      }),
    );
    const triggerBelow = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button");
    act(() => triggerBelow!.click());
    expect(document.querySelector("[data-context-precompact-fork-button]")).toBeNull();
    expect(document.querySelector("[data-context-usage-popover]")?.getAttribute("role")).toBe("tooltip");
    clearRendered();

    render(
      createElement(ContextUsageRing, {
        usage: { usedTokens: 65_000, maxTokens: 100_000 },
        onPreCompactFork,
      }),
    );
    const triggerAt = document.querySelector<HTMLButtonElement>("[data-context-usage-ring] button");
    act(() => triggerAt!.click());
    const popover = document.querySelector("[data-context-usage-popover]");
    expect(popover?.getAttribute("role")).toBe("dialog");
    const forkBtn = document.querySelector<HTMLButtonElement>("[data-context-precompact-fork-button]");
    expect(forkBtn).not.toBeNull();
    expect(forkBtn?.textContent).toContain("Fork with checkpoint summary");
    act(() => forkBtn!.click());
    expect(onPreCompactFork).toHaveBeenCalledTimes(1);
  });
});
