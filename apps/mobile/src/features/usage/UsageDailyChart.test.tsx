import type { UsageProviderKind } from "@goat2/contracts";
import type { DailyTotals } from "@goat2/shared/usageMerge";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({ children, style }: { children?: ReactNode; style?: Record<string, unknown> }) => (
    <div style={style}>{children}</div>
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
});
