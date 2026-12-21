// @vitest-environment jsdom
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: "android" as "android" | "ios",
  localTranscriber: null as null | object,
}));

vi.mock("react-native", () => ({
  AppState: { addEventListener: () => ({ remove: () => {} }) },
  Linking: { openSettings: vi.fn() },
  Platform: {
    get OS() {
      return mocks.platform;
    },
  },
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button onClick={onPress}>{children}</button>
  ),
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("react-native-reanimated", () => ({
  default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
  ReduceMotion: { System: "system" },
  useAnimatedStyle: () => ({}),
  withTiming: (v: number) => v,
}));

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));

vi.mock("expo-audio", () => ({
  getRecordingPermissionsAsync: async () => ({ granted: true, canAskAgain: true }),
  requestRecordingPermissionsAsync: async () => ({ granted: true, canAskAgain: true }),
}));

vi.mock("@effect/atom-react", () => ({
  useAtomValue: () => ({ _tag: "Success", waiting: false, value: { microphones: [] } }),
  useAtomSet: () => () => {},
}));

vi.mock("../../native/voiceTranscription", () => ({
  getLocalVoiceTranscriber: () => mocks.localTranscriber,
}));

vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: {},
  updateMobilePreferencesAtom: {},
}));

vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (s: string) => s,
}));

vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("../../components/ui/Button", () => ({
  Button: ({ label }: { label: string }) => <button>{label}</button>,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => null,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("../../components/ui/ListRowLayout", () => ({
  ListRowLayout: ({ label }: { label: string }) => <div>{label}</div>,
}));

vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: ({ label }: { label: string }) => <button>{label}</button>,
}));

vi.mock("./components/SettingsDragHandle", () => ({
  SettingsDragHandle: () => null,
}));

vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title?: string; children?: ReactNode }) => (
    <section data-section={title}>{children}</section>
  ),
}));

vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: ({ title, children }: { title: string; children?: ReactNode }) => (
    <div data-testid="settings-screen" data-title={title}>
      {children}
    </div>
  ),
}));

vi.mock("./LiveVoiceSettingsSection", () => ({
  LiveVoiceSettingsSection: () => <div data-testid="live-voice-settings" />,
}));

vi.mock("./VoiceEnvironmentSettings", () => ({
  VoiceEnvironmentSettings: () => <div data-testid="voice-env-settings" />,
  VoiceModelManagementSettings: () => <div data-testid="voice-model-settings" />,
}));

import { SettingsMicrophoneRouteScreen } from "./SettingsMicrophoneRouteScreen";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("SettingsMicrophoneRouteScreen", () => {
  let host: HTMLDivElement | null = null;
  let root: ReturnType<typeof createRoot> | null = null;

  afterEach(() => {
    if (root) {
      act(() => root?.unmount());
      root = null;
    }
    host?.remove();
    host = null;
  });

  it("wraps unavailable Android voice input in SettingsScreen so Material 3 header and back navigation render", () => {
    mocks.platform = "android";
    mocks.localTranscriber = null;
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    act(() => {
      root?.render(<SettingsMicrophoneRouteScreen />);
    });

    const screen = host.querySelector('[data-testid="settings-screen"]');
    expect(screen).not.toBeNull();
    expect(screen?.getAttribute("data-title")).toBe("Microphone");
  });

  it("wraps available microphone settings in SettingsScreen", async () => {
    mocks.platform = "android";
    mocks.localTranscriber = {};
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);

    await act(async () => {
      root?.render(<SettingsMicrophoneRouteScreen />);
    });

    const screen = host.querySelector('[data-testid="settings-screen"]');
    expect(screen).not.toBeNull();
    expect(screen?.getAttribute("data-title")).toBe("Microphone");
  });
});
