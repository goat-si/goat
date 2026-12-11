import type { UsageProviderKind } from "@goat2/contracts";
import type { DailyTotals } from "@goat2/shared/usageMerge";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({
    children,
    style,
    onLayout,
  }: {
    children?: ReactNode;
    style?: Record<string, unknown>;
    onLayout?: (event: { nativeEvent: { layout: { width: number; height: number } } }) => void;
  }) => (
    <div
      style={style}
      ref={(node) => {
        if (node && onLayout) onLayout({ nativeEvent: { layout: { width: 240, height: 180 } } });
      }}
    >
      {children}
    </div>
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
  }) => (
    <button type="button" aria-label={accessibilityLabel} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("react-native-svg", () => ({
  default: ({ children }: { children?: ReactNode }) => <svg>{children}</svg>,
  Path: (props: { d: string; fill?: string; stroke?: string }) => (
    <path d={props.d} data-fill={props.fill} data-stroke={props.stroke} />
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("./usageProviders", () => ({
  PROVIDER_ORDER: ["codex", "claude", "antigravity"],
  PROVIDER_LABEL: { codex: "Codex", claude: "Claude Code", antigravity: "Antigravity" },
  useProviderColors: () => ({ codex: "#111111", claude: "#d97757", antigravity: "#8c7bd1" }),
}));

import { UsageDailyChart } from "./UsageDailyChart";

describe("UsageDailyChart (mobile)", () => {
  it("renders Y-axis ticks, single-day bar, and reveals breakdown tooltip on tap", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const daily: DailyTotals[] = [
      {
        day: "2026-12-10",
        totalTokens: 1_200_000,
        costUsd: 6.4,
        byProvider: new Map<UsageProviderKind, { costUsd: number; totalTokens: number }>([
          ["codex", { totalTokens: 800_000, costUsd: 4.0 }],
          ["claude", { totalTokens: 400_000, costUsd: 2.4 }],
        ]),
      },
    ];

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(() =>
        root.render(
          <UsageDailyChart days={["2026-12-10"]} daily={daily} metric="tokens" height={180} />,
        ),
      );
      expect(container.textContent).toContain("0");
      const barBtn = container.querySelector("button");
      expect(barBtn).not.toBeNull();
      await act(() => {
        barBtn?.click();
      });
      expect(container.textContent).toContain("Codex");
      expect(container.textContent).toContain("Claude Code");
      expect(container.textContent).toContain("1.20M");
    } finally {
      await act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });

  it("draws Line as stacked provider bands whose top edge is each day's total", async () => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const day = (date: string, codex: number, claude: number): DailyTotals => ({
      day: date,
      totalTokens: codex + claude,
      costUsd: 0,
      byProvider: new Map<UsageProviderKind, { costUsd: number; totalTokens: number }>([
        ["codex", { totalTokens: codex, costUsd: 0 }],
        ["claude", { totalTokens: claude, costUsd: 0 }],
      ]),
    });
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(() =>
        root.render(
          <UsageDailyChart
            days={["2026-12-09", "2026-12-10"]}
            daily={[day("2026-12-09", 600, 400), day("2026-12-10", 200, 0)]}
            metric="tokens"
            height={100}
            kind="line"
          />,
        ),
      );
      const lines = Array.from(container.querySelectorAll("path")).filter((path) => path.getAttribute("data-stroke"));
      expect(lines.map((path) => path.getAttribute("data-stroke"))).toEqual(["#111111", "#d97757"]);
      // Scale max 1000 over 100 px; columns centred at 60 and 180 of a 240 px plot. Claude's edge sits on the
      // day's total (1000, then 200), not on a running sum of days.
      expect(lines[0]?.getAttribute("d")).toBe("M60,40 L180,80");
      expect(lines[1]?.getAttribute("d")).toBe("M60,0 L180,80");
      expect(container.querySelectorAll("button")).toHaveLength(2);
    } finally {
      await act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  });
});
