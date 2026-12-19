// @vitest-environment jsdom
import { formatMessage } from "generaltranslation";
import { hashSource } from "generaltranslation/id";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { FormattingLocaleContext, SafeGTContext, type SafeGTFn } from "../../i18n/safeGT";
import ko from "../../i18n/translations/ko.json";

const testState = vi.hoisted(() => ({
  clientCacheSummary: {
    _tag: "Success",
    value: {
      recordCount: 2,
      payloadBytes: 1536,
      environments: [{ environmentId: "env-1", recordCount: 2, payloadBytes: 1536 }],
    },
    waiting: false,
  } as unknown,
  clearResult: { _tag: "Initial", waiting: false } as unknown,
  licenseOptionsVersion: null as readonly unknown[] | null,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (obj: Record<string, unknown>) => obj.ios ?? obj.default },
  Linking: { openSettings: vi.fn(async () => {}) },
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly accessibilityLabel?: string;
    readonly accessibilityHint?: string;
    readonly onPress?: () => void;
  }) =>
    createElement(
      "button",
      {
        type: "button",
        "aria-label": props.accessibilityLabel,
        "data-hint": props.accessibilityHint,
        onClick: props.onPress,
      },
      props.children,
    ),
  RefreshControl: () => null,
  ScrollView: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
  View: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ goBack: vi.fn(), navigate: vi.fn() }),
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }),
}));
vi.mock("react-native-gesture-handler", () => ({
  GestureDetector: ({ children }: { readonly children?: ReactNode }) => children,
  useNativeGesture: () => ({}),
}));
vi.mock("react-native-svg", () => ({
  default: () => null,
  Circle: () => null,
  Defs: () => null,
  RadialGradient: () => null,
  Stop: () => null,
}));
vi.mock("uniwind", () => ({
  ScopedTheme: ({ children }: { readonly children?: ReactNode }) => children,
  ScopedVariables: ({ children }: { readonly children?: ReactNode }) => children,
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: (props: {
    readonly ListEmptyComponent?: ReactNode;
    readonly ListHeaderComponent?: ReactNode;
    readonly data?: readonly unknown[];
  }) =>
    createElement(
      "div",
      null,
      props.ListHeaderComponent,
      !props.data?.length ? props.ListEmptyComponent : null,
    ),
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) => {
    if (atom === "clientCacheSummaryAtom") return testState.clientCacheSummary;
    if (atom === "clearClientCacheAtom") return testState.clearResult;
    if (atom === "mobilePreferencesAtom") {
      return { _tag: "Success", value: { goatBotLocalAlerts: true }, waiting: false };
    }
    return { _tag: "Success", value: {}, waiting: false };
  },
  useAtomSet: () => vi.fn(),
}));
vi.mock("../../state/client-cache-state", () => ({
  clientCacheSummaryAtom: "clientCacheSummaryAtom",
  clearClientCacheAtom: "clearClientCacheAtom",
}));
vi.mock("../../state/preferences", () => ({
  mobilePreferencesAtom: "mobilePreferencesAtom",
  updateMobilePreferencesAtom: "updateMobilePreferencesAtom",
  lockScreenPreviewOf: () => "safe_generic",
}));
vi.mock("../../state/hostNotificationSettingsReader", () => ({ callGoat2NotificationsCommand: {} }));
vi.mock("../../state/goatBotHomeEnvironment", () => ({ mobileGoatBotHomeEnvironmentIdAtom: "home" }));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ environments: [], presentationById: new Map() }),
}));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../../state/entities", () => ({ useServerConfigs: () => new Map() }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnections: () => ({
    savedConnectionsById: { "env-1": { environmentLabel: "Mac Studio" } },
  }),
}));
vi.mock("../../lib/runtime", () => ({ runtime: { runPromise: vi.fn() } }));
vi.mock("../../lib/useNotificationPermissionStatus", () => ({
  useNotificationPermissionStatus: () => ["disabled", vi.fn()],
}));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../../lib/openExternalUrl", () => ({ tryOpenExternalUrl: vi.fn() }));
vi.mock("../agent-awareness/notificationPermissions", () => ({
  requestAgentNotificationPermission: {},
}));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({
  ENVIRONMENT_MACHINE_SYMBOLS: new Proxy({}, { get: () => "laptopcomputer" }),
  EnvironmentMachineSymbol: () => null,
}));
vi.mock("../../components/ProjectFavicon", () => ({ ProjectFavicon: () => null }));
vi.mock("../../components/RelativeTime", () => ({ RelativeTime: () => null }));
vi.mock("../home/thread-swipe-actions", () => ({ ThreadSwipeable: () => null }));
vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn(), confirm: vi.fn() }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { readonly children?: ReactNode }) => createElement("span", null, children),
}));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: {
    readonly title: string;
    readonly search?: { readonly placeholder?: string; readonly compactPlaceholder?: string };
    readonly menus?: ReadonlyArray<{ readonly title: string }>;
  }) =>
    createElement(
      "header",
      null,
      createElement("h1", null, props.title),
      createElement("span", null, props.search?.placeholder),
      createElement("span", null, props.search?.compactPlaceholder),
      props.menus?.map((m) => createElement("span", { key: m.title }, m.title)),
    ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { readonly label: string }) => createElement("button", { type: "button" }, props.label),
}));
vi.mock("../../components/ui/EmptyState", () => ({
  EmptyState: (props: { readonly title: string; readonly detail: string }) =>
    createElement("div", null, props.title, " ", props.detail),
}));
vi.mock("../../components/ui/ListRow", () => ({
  ListRow: (props: { readonly label: string; readonly description?: string }) =>
    createElement("div", null, props.label, " ", props.description),
}));
vi.mock("../../components/ui/ScreenScrollView", () => ({
  ScreenScrollView: ({ children }: { readonly children?: ReactNode }) => createElement("main", null, children),
}));
vi.mock("../../components/ui/SearchField", () => ({
  SearchField: (props: { readonly placeholder?: string; readonly accessibilityLabel?: string }) =>
    createElement("input", { placeholder: props.placeholder, "aria-label": props.accessibilityLabel }),
}));
vi.mock("../../components/ui/SliderRow", () => ({
  SliderRow: (props: { readonly label: string; readonly valueLabel: string }) =>
    createElement("div", null, props.label, ": ", props.valueLabel),
}));
vi.mock("../../components/ui/Toolbar", () => ({
  Toolbar: Object.assign(({ children }: { readonly children?: ReactNode }) => children, {
    SearchBarSlot: () => null,
  }),
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollView: () => null }));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: (props: { readonly optionsVersion?: readonly unknown[] }) => {
    testState.licenseOptionsVersion = props.optionsVersion ?? null;
    return null;
  },
}));
vi.mock("../../native/use-native-mail-search-toolbar", () => ({
  useNativeMailSearchToolbar: () => true,
}));
vi.mock("../layout/native-mail-search-toolbar", () => ({
  createNativeMailSearchToolbarItem: (opts: unknown) => opts,
  NATIVE_MAIL_SEARCH_TOOLBAR_CONTENT_INSET: 0,
}));
vi.mock("./components/SettingsActionRow", () => ({
  SettingsActionRow: (props: { readonly label: string; readonly description?: string }) =>
    createElement("div", null, props.label, " ", props.description),
}));
vi.mock("./components/SettingsRow", () => ({
  SettingsRow: (props: { readonly label: string }) => createElement("div", null, props.label),
}));
vi.mock("./components/SettingsScreen", () => ({
  SettingsScreen: (props: { readonly title: string; readonly children?: ReactNode }) =>
    createElement("div", null, createElement("h1", null, props.title), props.children),
  SettingsScreenContent: ({ children }: { readonly children?: ReactNode }) => createElement("div", null, children),
}));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: (props: { readonly title?: string; readonly children?: ReactNode }) =>
    createElement("section", null, props.title ? createElement("h2", null, props.title) : null, props.children),
}));
vi.mock("./components/SettingsSwitchRow", () => ({
  SettingsSwitchRow: (props: { readonly label: string; readonly subtitle?: string }) =>
    createElement("div", null, props.label, " ", props.subtitle),
}));
vi.mock("./mobileThirdPartyLicenses", () => ({
  getMobileThirdPartyLicenses: () => ({
    entries: [
      {
        kind: "npm",
        name: "demo-pkg",
        version: "1.0.0",
        license: "MIT",
        bundles: ["mobile", "device-tools"],
        sourceUrl: "https://example.com/demo",
        noticeText: "MIT License",
      },
    ],
  }),
}));
vi.mock("./appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    isReady: true,
    appearance: {
      baseFontSize: 15,
      codeFontSize: 13,
      isCodeFontSizeCustom: true,
      codeWordBreak: true,
      terminalFontSize: 13.5,
      isTerminalFontSizeCustom: true,
    },
    mathRenderingEnabled: true,
    setBaseFontSize: vi.fn(),
    setCodeFontSize: vi.fn(),
    setCodeWordBreak: vi.fn(),
    setTerminalFontSize: vi.fn(),
    setMathRenderingEnabled: vi.fn(),
    setThemeIdForAppearance: vi.fn(),
    setThemeIdForBothAppearances: vi.fn(),
    setThemeMode: vi.fn(),
    themeIds: { light: "goat", dark: "goat" },
    themeMode: "system",
    themeAppearance: "dark",
    themeId: "goat",
    themeVariablesByAppearance: { light: {}, dark: {} },
    systemColorsAvailable: false,
    systemColorPalettes: null,
  }),
}));
vi.mock("../terminal/terminalTheme", () => ({
  getMobileTerminalTheme: () => ({
    foreground: "#fff",
    mutedForeground: "#888",
    background: "#000",
    cursorForeground: "#fff",
    palette: ["#000", "#111", "#222", "#333", "#444", "#555", "#666"],
  }),
}));

import { ArchivedThreadsScreen } from "../archive/ArchivedThreadsScreen";
import { GoatBotLocalNotificationsSettings } from "./GoatBotLocalNotificationsSettings";
import { SettingsAppearanceRouteScreen } from "./SettingsAppearanceRouteScreen";
import { SettingsClientStorageRouteScreen } from "./SettingsClientStorageRouteScreen";
import {
  SettingsOpenSourceLicenseRouteScreen,
  SettingsOpenSourceLicensesRouteScreen,
} from "./SettingsOpenSourceLicensesRouteScreen";

const koGT: SafeGTFn = (source, vars) => {
  const translated = (ko as Record<string, string>)[hashSource({ source, dataFormat: "ICU" })];
  if (!translated) return `[missing: ${source}]`;
  return vars
    ? formatMessage(translated, { locales: "ko", variables: vars as Record<string, string | number> })
    : translated;
};

function renderWithLocale(element: ReactNode, locale = "ko") {
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() =>
    root.render(
      createElement(
        SafeGTContext,
        { value: koGT },
        createElement(FormattingLocaleContext, { value: locale }, element),
      ),
    ),
  );
  const text = container.textContent ?? "";
  act(() => root.unmount());
  return text;
}

describe("Mobile i18n H2 screens render cleanly in Korean", () => {
  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    testState.licenseOptionsVersion = null;
  });

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("localizes ArchivedThreadsScreen header, empty state, and error banner", () => {
    const text = renderWithLocale(
      createElement(ArchivedThreadsScreen, {
        environments: [],
        error: null,
        groups: [],
        isLoading: false,
        searchQuery: "",
        selectedEnvironmentId: null,
        sortOrder: "newest",
        onDeleteThread: vi.fn(),
        onEnvironmentChange: vi.fn(),
        onRefresh: vi.fn(),
        onSearchQueryChange: vi.fn(),
        onSortOrderChange: vi.fn(),
        onUnarchiveThread: vi.fn(),
      }),
    );
    expect(text).not.toContain("[missing:");
    expect(text).toContain("보관된 스레드");
    expect(text).toContain("보관된 스레드 검색");
    expect(text).toContain("보관된 스레드 없음");
    expect(text).not.toMatch(/Archived threads|Search archived|No archived threads/);
  });

  it("localizes SettingsClientStorageRouteScreen and formats decimals with formattingLocale", () => {
    const koText = renderWithLocale(createElement(SettingsClientStorageRouteScreen), "ko");
    expect(koText).not.toContain("[missing:");
    expect(koText).toContain("이 기기의 저장 공간");
    expect(koText).toContain("환경 캐시");
    expect(koText).toContain("1.5 KB 지우기");
    expect(koText).not.toMatch(/Environment caches|Clear caches|Clearing caches never/);

    const deText = renderWithLocale(createElement(SettingsClientStorageRouteScreen), "de");
    expect(deText).toContain("1,5 KB");
  });

  it("localizes SettingsOpenSourceLicensesRouteScreen, optionsVersion, and detail bundle labels", () => {
    const listText = renderWithLocale(createElement(SettingsOpenSourceLicensesRouteScreen));
    expect(listText).not.toContain("[missing:");
    expect(listText).toContain("오픈 소스 라이선스");
    expect(testState.licenseOptionsVersion).toContain("패키지 검색");

    const entryKey = encodeURIComponent(JSON.stringify(["npm", "demo-pkg", "1.0.0"]));
    const detailText = renderWithLocale(
      createElement(SettingsOpenSourceLicenseRouteScreen, { route: { params: { entryKey } } }),
    );
    expect(detailText).not.toContain("[missing:");
    expect(detailText).toContain("라이선스 고지");
    expect(detailText).toContain("모바일, 기기 도구");
    expect(detailText).toContain("프로젝트 소스");
    expect(detailText).not.toMatch(/License notice|Device tools|Project source/);
  });

  it("localizes GoatBotLocalNotificationsSettings", () => {
    const text = renderWithLocale(createElement(GoatBotLocalNotificationsSettings));
    expect(text).not.toContain("[missing:");
    expect(text).toContain("이 기기의 봇 알림");
    expect(text).toContain("잠금 화면에서 메시지 내용 숨기기");
    expect(text).toContain("시스템 알림 설정 열기");
    expect(text).not.toMatch(/Bot alerts on this device|Open system notification settings|Hide message content/);
  });

  it("localizes all Appearance sections, preview prose, and decimal font sizes", () => {
    const koText = renderWithLocale(createElement(SettingsAppearanceRouteScreen), "ko");
    expect(koText).not.toContain("[missing:");
    expect(koText).toContain("색상 테마");
    expect(koText).toContain("다람쥐 헌 쳇바퀴에 타고파.");
    expect(koText).toContain("코드 및 Diff");
    expect(koText).toContain("수식 렌더링");
    expect(koText).toContain("13.5 pt");
    expect(koText).not.toMatch(
      /Color scheme|Custom font size|Word break|Render math|The quick brown fox/,
    );

    const deText = renderWithLocale(createElement(SettingsAppearanceRouteScreen), "de");
    expect(deText).toContain("13,5 pt");
  });
});
