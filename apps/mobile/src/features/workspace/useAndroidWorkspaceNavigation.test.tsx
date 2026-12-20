// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: "android" as "ios" | "android",
  legacyKeyboardVisible: false,
  legacyKeyboardDismiss: vi.fn(),
  controllerVisible: false,
  controllerDismiss: vi.fn(),
  backListener: null as null | (() => boolean),
  returnToList: vi.fn(() => true),
  navigation: {
    canGoBack: () => true,
    goBack: vi.fn(),
    dispatch: vi.fn(),
    getState: () => ({ index: 1, routes: [{ name: "Home" }, { name: "Thread" }] }),
    getParent: () => undefined,
  },
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platform;
    },
  },
  BackHandler: {
    addEventListener: (_event: string, listener: () => boolean) => {
      mocks.backListener = listener;
      return {
        remove: () => {
          if (mocks.backListener === listener) mocks.backListener = null;
        },
      };
    },
  },
  Keyboard: {
    isVisible: () => mocks.legacyKeyboardVisible,
    dismiss: mocks.legacyKeyboardDismiss,
  },
}));

vi.mock("react-native-keyboard-controller", () => ({
  KeyboardController: {
    isVisible: () => mocks.controllerVisible,
    dismiss: mocks.controllerDismiss,
  },
}));

vi.mock("@react-navigation/native", () => ({
  StackActions: { replace: (name: string) => ({ type: "REPLACE", payload: { name } }) },
  useNavigation: () => mocks.navigation,
  useFocusEffect: (effect: () => void | (() => void)) => {
    effect();
  },
}));

vi.mock("../../lib/android-workspace-navigation", () => ({
  returnToAndroidWorkspaceList: mocks.returnToList,
}));

import { useAndroidWorkspaceBack } from "./useAndroidWorkspaceNavigation";

function Probe() {
  useAndroidWorkspaceBack();
  return null;
}

describe("useAndroidWorkspaceBack", () => {
  beforeEach(() => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    mocks.platform = "android";
    mocks.legacyKeyboardVisible = false;
    mocks.controllerVisible = false;
    mocks.backListener = null;
    vi.clearAllMocks();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("ignores stale Keyboard.isVisible()=true when KeyboardController.isVisible() is false so Back never freezes", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(<Probe />));
      mocks.legacyKeyboardVisible = true;
      mocks.controllerVisible = false;
      expect(mocks.backListener?.()).toBe(true);
      expect(mocks.returnToList).toHaveBeenCalledWith(mocks.navigation);
      expect(mocks.legacyKeyboardDismiss).not.toHaveBeenCalled();
    } finally {
      act(() => root.unmount());
    }
  });

  it("dismisses an actually visible keyboard via KeyboardController before navigating back", () => {
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      act(() => root.render(<Probe />));
      mocks.controllerVisible = true;
      expect(mocks.backListener?.()).toBe(true);
      expect(mocks.controllerDismiss).toHaveBeenCalledOnce();
      expect(mocks.returnToList).not.toHaveBeenCalled();
    } finally {
      act(() => root.unmount());
    }
  });
});
