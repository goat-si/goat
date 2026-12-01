// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import {
  ContextUsageRing,
  formatContextCost,
  formatContextRemainingPercentage,
  formatContextTokens,
  summarizeContextUsage,
} from "./ContextUsageRing.tsx";
import { deriveStatusBanners, detectRunRateLimitMessage, StatusBanners } from "./StatusBanners.tsx";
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
  it("formats tokens, percentages, remaining share, and costs accurately", () => {
    expect(formatContextTokens(850)).toBe("850");
    expect(formatContextTokens(12400)).toBe("12.4k");
    expect(formatContextTokens(1_500_000)).toBe("1.5M");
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
    expect(btn?.getAttribute("aria-label")).toBe("Context window: No context usage reported yet");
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
    act(() => btn?.click());

    const popover = document.querySelector("[data-context-usage-popover]");
    expect(popover).not.toBeNull();
    const pctDiv = Array.from(popover?.querySelectorAll("div") ?? []).find((el) =>
      el.textContent?.includes("96% used"),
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

  it("defines --goat2-danger: #D83A3A in app.css :root without any html.dark override", () => {
    const appCss = fs.readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    const rootBlock = appCss.match(/:root\s*\{([\s\S]*?)\}/)?.[1] ?? "";
    expect(rootBlock).toContain("--goat2-danger: #D83A3A;");

    const darkBlocks = Array.from(appCss.matchAll(/html\.dark[^{]*\{([\s\S]*?)\}/g), (m) => m[1] ?? "");
    expect(darkBlocks.length).toBeGreaterThan(0);
    for (const block of darkBlocks) {
      expect(block).not.toMatch(/--goat2-danger\s*:/);
    }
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
