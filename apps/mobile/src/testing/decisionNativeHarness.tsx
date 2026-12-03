import type { ReactNode } from "react";
import { vi } from "vite-plus/test";

const { Box } = vi.hoisted(() => ({
  Box: ({ children }: { children?: ReactNode }) => children,
}));
vi.mock("../i18n/I18nProvider", async () => {
  const { GTRuntime } = await import("generaltranslation/runtime");
  const english = new GTRuntime({ sourceLocale: "en" });
  return {
    useGT: () => (source: string, variables?: Record<string, string | number>) =>
      english.formatMessage(source, { locales: "en", variables }),
  };
});

vi.mock("../native/NativeScrollViewMarker", () => ({
  NativeScrollView: Box,
  NativeScrollViewMarker: Box,
}));
vi.mock("../features/threads/useEnvironmentHues", () => ({ useEnvironmentHues: () => new Map() }));
vi.mock("../features/home/ThreadUndoNotice", () => ({ ThreadUndoNotice: () => null }));
// The Bots | Threads switch pulls in GOAT Bot's native roster, which this DOM harness can't load.
vi.mock("../features/goat-bot/MobileBotList", () => ({
  MobileBotList: () => null,
  MobileHomeModeSegments: () => null,
}));
// Launcher family reads go through the live connection runtime.
vi.mock("../features/threads/remoteLauncherReads", () => ({ useRemoteLauncherReads: () => {} }));
// The Decisions screen's side chat opener loads the live thread runtime; screens here get none.
vi.mock("../features/decisions/decisionInboxSideChat", () => ({
  useDecisionInboxSideChat: () => undefined,
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: Box },
  Easing: { out: (value: unknown) => value, cubic: "cubic" },
  FadeInUp: { duration: () => ({ easing: () => undefined }) },
  FadeOutDown: { duration: () => ({ easing: () => undefined }) },
  LinearTransition: { duration: () => undefined },
  useAnimatedStyle: () => ({}),
  useDerivedValue: (value: () => number) => ({ value: value() }),
  useSharedValue: (value: number) => ({ value }),
  withTiming: (value: number) => value,
}));
