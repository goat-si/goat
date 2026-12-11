// @vitest-environment jsdom
// The phone's agent theme review banner: the host's countdown, the theme name, and Keep / Undo answered with the
// review generation (devlog 2026-12-11 prompt themes, D8).
import type {
  MobileHostAppearance as ClientAppearanceSettings,
  MobileThemeReview as AppearanceThemeReview,
} from "../../../lib/hostAppearance";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => <div data-testid={testID}>{children}</div>,
  Pressable: ({ children, onPress, testID }: { children?: ReactNode; onPress?: () => void; testID?: string }) => (
    <button data-testid={testID} onClick={onPress}>{children}</button>
  ),
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }) }));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("./AppearancePreferencesProvider", () => ({ useAppearancePreferences: () => ({ setHostAppearance: () => {} }) }));
vi.mock("../../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    source.replace(/\{(\w+)\}/g, (_m: string, k: string) => String(vars?.[k] ?? "")),
}));
vi.mock("./useHostAppearance", () => ({ useHostAppearance: () => ({ settings: null, act: async () => false }) }));

import { HostAppearanceReviewBanner, reviewSecondsLeft, reviewSubject } from "./HostAppearanceBridge";

const REVIEW: AppearanceThemeReview = {
  generation: 4,
  snapshotId: "s1",
  expiresAt: "2026-12-11T00:00:15.000Z",
  applied: { themeId: "warm-paper" },
};
const SETTINGS: ClientAppearanceSettings = {
  themeId: "warm-paper",
  environmentTheme: {
    id: "warm-paper",
    label: "Warm Paper",
    appearance: "light",
    colors: { canvas: "#f7f1e3", text: "#2b2620" },
  },
  themeReview: REVIEW,
};

describe("host appearance review banner", () => {
  it("counts down the host deadline and names the theme or the layout change", () => {
    const start = Date.parse("2026-12-11T00:00:00.000Z");
    expect(reviewSecondsLeft(REVIEW, start)).toBe(15);
    expect(reviewSecondsLeft(REVIEW, start + 6_200)).toBe(9);
    expect(reviewSecondsLeft(REVIEW, start + 60_000)).toBe(0);
    expect(reviewSecondsLeft({ ...REVIEW, expiresAt: "soon" }, start)).toBe(0);
    expect(reviewSubject(SETTINGS, REVIEW)).toBe("Warm Paper");
    expect(reviewSubject(SETTINGS, { ...REVIEW, applied: { themeId: "grove" } })).toBeNull();
  });

  it("answers Keep and Undo", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const onKeep = vi.fn();
    const onUndo = vi.fn();
    const host = document.createElement("div");
    const root = createRoot(host);
    await act(async () =>
      root.render(<HostAppearanceReviewBanner settings={SETTINGS} review={REVIEW} onKeep={onKeep} onUndo={onUndo} />),
    );
    expect(host.textContent).toContain("Keep this look?");
    expect(host.textContent).toContain("Warm Paper");
    await act(async () => host.querySelector<HTMLButtonElement>('[data-testid="host-appearance-keep"]')!.click());
    await act(async () => host.querySelector<HTMLButtonElement>('[data-testid="host-appearance-undo"]')!.click());
    expect(onKeep).toHaveBeenCalledTimes(1);
    expect(onUndo).toHaveBeenCalledTimes(1);
    await act(async () => root.unmount());
  });
});
