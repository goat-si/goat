// @vitest-environment jsdom
import { buildLedgerHeatmap } from "@goat2/client-runtime/goat2/usage-ledger";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

import { bucket, shiftDay } from "./ledger/ledgerFixtures.test-support";

vi.mock("react-native", () => ({
  View: ({ children, testID, style }: { children?: ReactNode; testID?: string; style?: Record<string, unknown> }) => (
    <div data-testid={testID} style={style}>
      {children}
    </div>
  ),
  ScrollView: ({ children, horizontal }: { children?: ReactNode; horizontal?: boolean }) => (
    <div data-testid="heatmap-scroll" data-horizontal={horizontal ? "true" : "false"}>
      {children}
    </div>
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
    disabled,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
    disabled?: boolean;
  }) => (
    <button type="button" aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../i18n/safeGT", () => ({
  useFormattingLocale: () => "en-US",
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) => {
    const plural = /^\{count, plural, one \{(.*)\} other \{(.*)\}\}$/.exec(source);
    if (plural && vars) return (vars.count === 1 ? plural[1]! : plural[2]!).replace("#", String(vars.count));
    return vars ? source.replace(/\{(\w+)\}/g, (match, key: string) => (vars[key] === undefined ? match : String(vars[key]))) : source;
  },
}));

import { UsageTokenHeatmap } from "./UsageTokenHeatmap";

const TODAY = "2026-12-11";
const NOW = Date.parse(`${TODAY}T12:00:00Z`);
const days = [
  { day: TODAY, provider: "codex", tokens: 9_000, cost: 0.9 },
  { day: shiftDay(TODAY, -3), provider: "claude", tokens: 1_000, cost: 0.1 },
  { day: shiftDay(TODAY, -200), provider: "codex", tokens: 5_000, cost: 0.5 },
];

function render(range: "30d" | "all") {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const heatmap = buildLedgerHeatmap(bucket(range === "30d" ? "month30d" : "all", days), {
    range,
    metric: "tokens",
    nowMs: NOW,
    timeZone: "UTC",
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<UsageTokenHeatmap heatmap={heatmap} metric="tokens" />));
  return { container, heatmap, unmount: () => act(() => root.unmount()) };
}

describe("UsageTokenHeatmap (mobile)", () => {
  it("fits 30D in place, one cell per day in range, and names the tapped day's tokens, cost and sessions", () => {
    const view = render("30d");
    try {
      expect(view.container.querySelector('[data-testid="heatmap-scroll"]')).toBeNull();
      const cells = Array.from(view.container.querySelectorAll("button")).filter((button) => !button.disabled);
      expect(cells).toHaveLength(30);
      expect(view.container.textContent).toContain("2 active days");
      const today = cells.find((cell) => cell.getAttribute("aria-label")?.includes("Dec 11, 2026"));
      expect(today?.getAttribute("aria-label")).toContain("9K tokens");
      act(() => today?.click());
      expect(view.container.textContent).toContain("9K tokens · $0.90 · 1 session");
      expect(view.container.textContent).toContain("Less");
      expect(view.container.textContent).toContain("More");
    } finally {
      view.unmount();
    }
  });

  it("scrolls All sideways instead of squeezing a year of weeks into a phone's width", () => {
    const view = render("all");
    try {
      expect(view.heatmap.weeks).toBeGreaterThanOrEqual(53);
      expect(view.container.querySelector('[data-testid="heatmap-scroll"]')?.getAttribute("data-horizontal")).toBe("true");
      expect(view.container.textContent).toContain("3 active days");
    } finally {
      view.unmount();
    }
  });
});
