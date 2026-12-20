// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: "android" as "ios" | "android",
  keyboardVisible: false,
  keyboardDismiss: vi.fn(),
  controllerKeyboardVisible: false,
  controllerKeyboardDismiss: vi.fn(),
  backListener: null as null | (() => boolean),
  backRemove: vi.fn(),
  returnToList: vi.fn(() => true),
  member: null as null | { botId: string; environmentId: string; sessionThreadId: string; state: string; name: string },
  refusedBy: null as string | null,
  missing: false,
  navigation: { canGoBack: () => false, goBack: vi.fn(), dispatch: vi.fn(), getState: () => ({ routes: [{ name: "GoatBot" }], index: 0 }) },
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: {
    isVisible: () => mocks.controllerKeyboardVisible,
    dismiss: mocks.controllerKeyboardDismiss,
  },
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platform;
    },
  },
  BackHandler: {
    addEventListener: (_event: string, handler: () => boolean) => {
      mocks.backListener = handler;
      return { remove: mocks.backRemove };
    },
  },
  Keyboard: {
    isVisible: () => mocks.keyboardVisible,
    dismiss: mocks.keyboardDismiss,
  },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button type="button" onClick={onPress}>{children}</button>
  ),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => mocks.navigation,
  useRoute: () => ({ key: "goat-bot" }),
  useNavigationState: <T,>(select: (state: { index: number; routes: ReadonlyArray<{ key: string; name: string }> }) => T) =>
    select({ index: 0, routes: [{ key: "goat-bot", name: "GoatBot" }] }),
  useFocusEffect: (effect: () => void | (() => void)) => {
    effect();
  },
}));
vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotPresentedSettingsOwner: () => null }));
vi.mock("../../lib/android-workspace-navigation", () => ({
  returnToAndroidWorkspaceList: mocks.returnToList,
}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (s: string) => s }));
vi.mock("../../components/motion/PerceivedLatencySkeleton", () => ({ PerceivedLatencySkeleton: () => null }));
vi.mock("../../lib/appState", () => ({ useAppActive: () => true, useAppForeground: () => true }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../state/threads", () => ({ threadEnvironment: { visit: "visit", interruptTurn: "stop" } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ botRef: null, environments: [], poolRoute: undefined }),
}));
vi.mock("./useMobileBotPreview", () => ({ useMobileBotPreview: () => null }));
vi.mock("./useMobileBotRoster", () => ({
  useMobileGoatBotMember: () => ({
    member: mocks.member,
    main: null,
    listedBots: [],
    missing: mocks.missing,
    refusedBy: mocks.refusedBy,
    retryMember: undefined,
  }),
}));
vi.mock("./useMobileBotManage", () => ({
  useMobileBotManage: () => ({ canCreate: false, canUseTemplates: false, mayManage: false, connected: false, createTemplate: vi.fn(), restore: vi.fn() }),
}));
vi.mock("./mobileGoatBotAlertRoute", () => ({ MobileGoatBotAlertTask: () => <div data-testid="alert-task" /> }));
vi.mock("./useBotDraftRecovery", () => ({
  BotDraftContext: ({ children }: { children?: ReactNode }) => <>{children}</>,
  useBotDraftRoute: () => ({}),
}));
vi.mock("./GoatBotScreen", () => ({ GoatBotScreen: () => <div data-testid="goat-bot-screen" /> }));
vi.mock("./useGoatBotVisitSnapshot", () => ({
  recordGoatBotLocalRead: vi.fn(),
  useGoatBotLocalRead: () => null,
  useGoatBotVisitSnapshot: () => null,
}));
vi.mock("./MobileBotTemplateRetry", () => ({ MobileBotTemplateRetry: () => null }));
vi.mock("./mobilePoolOwner", () => ({ mainBotChat: () => null }));

import { GoatBotRouteScreen } from "./GoatBotRouteScreen";

describe("GoatBotRouteScreen Android hardware Back", () => {
  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    mocks.platform = "android";
    mocks.keyboardVisible = false;
    mocks.controllerKeyboardVisible = false;
    mocks.backListener = null;
    mocks.member = null;
    mocks.refusedBy = null;
    mocks.missing = false;
    vi.clearAllMocks();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("dismisses the keyboard first, then returns to the Android workspace list on cold links and member fallback views", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => {
        root.render(<GoatBotRouteScreen route={{ params: { botId: "missing-bot" } } as never} />);
      });
      expect(mocks.backListener).toBeTypeOf("function");

      mocks.controllerKeyboardVisible = true;
      mocks.keyboardVisible = true;
      expect(mocks.backListener?.()).toBe(true);
      expect(mocks.controllerKeyboardDismiss).toHaveBeenCalledOnce();
      expect(mocks.returnToList).not.toHaveBeenCalled();

      mocks.controllerKeyboardVisible = false;
      mocks.keyboardVisible = false;
      expect(mocks.backListener?.()).toBe(true);
      expect(mocks.returnToList).toHaveBeenCalledWith(mocks.navigation);
    } finally {
      act(() => root.unmount());
    }
  });

  it("does not freeze Back when legacy Keyboard.isVisible() is stale true while KeyboardController.isVisible() is false", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      act(() => {
        root.render(<GoatBotRouteScreen route={{ params: {} } as never} />);
      });
      mocks.keyboardVisible = true;
      mocks.controllerKeyboardVisible = false;
      expect(mocks.backListener?.()).toBe(true);
      expect(mocks.returnToList).toHaveBeenCalledWith(mocks.navigation);
      expect(mocks.keyboardDismiss).not.toHaveBeenCalled();
    } finally {
      act(() => root.unmount());
    }
  });
});
