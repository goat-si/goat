import type { NavigationState } from "@react-navigation/native";
import { describe, expect, it } from "vite-plus/test";
import {
  androidFallbackBackTab,
  androidWorkspaceSettingsOpen,
  resolveWorkspaceTabBottomClearance,
} from "./android-workspace-tabs";
import {
  androidInlineSearchBackAction,
  museDockBottomClearance,
} from "./workspace-tabs-state";

function navState(routeNames: readonly string[]): NavigationState {
  return {
    key: "root",
    index: routeNames.length - 1,
    routeNames: [...new Set(routeNames)],
    routes: routeNames.map((name, index) => ({ key: `${name}-${index}`, name })),
    stale: false,
    type: "stack",
  };
}

describe("android-workspace-tabs", () => {
  it("uses workspace bottom clearance instead of iOS Muse dock clearance on Android", () => {
    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 0,
        showsComposer: true,
        workspaceBottomClearance: 16,
      }),
    ).toBe(16);

    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 24,
        showsComposer: false,
        workspaceBottomClearance: undefined,
      }),
    ).toBe(24);

    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "android",
        bottomInset: 0,
        showsComposer: false,
        workspaceBottomClearance: undefined,
      }),
    ).toBe(16);

    expect(
      resolveWorkspaceTabBottomClearance({
        platform: "ios",
        bottomInset: 34,
        showsComposer: true,
        workspaceBottomClearance: 16,
      }),
    ).toBe(museDockBottomClearance({ bottomInset: 34, showsComposer: true }));
  });

  it("falls back to Bots or the first enabled tab on Android hardware Back", () => {
    expect(androidFallbackBackTab(["bots", "threads", "inbox", "library"], "inbox")).toBe("bots");
    expect(androidFallbackBackTab(["bots", "threads", "inbox", "library"], "bots")).toBeNull();
    expect(androidFallbackBackTab(["threads", "inbox", "library"], "inbox")).toBe("threads");
    expect(androidFallbackBackTab(["threads", "inbox", "library"], "threads")).toBeNull();
    expect(androidFallbackBackTab([], "threads")).toBeNull();
  });

  it("treats GoatBot as a workspace detail route when deriving Android Settings tab state", () => {
    expect(androidWorkspaceSettingsOpen(navState(["Home", "Settings"]))).toBe(true);
    expect(androidWorkspaceSettingsOpen(navState(["Home", "Settings", "GoatBot"]))).toBe(false);
    expect(androidWorkspaceSettingsOpen(navState(["Home", "GoatBot"]))).toBe(false);
  });

  it("dismisses keyboard then closes inline search on Android hardware Back", () => {
    expect(
      androidInlineSearchBackAction({ platform: "android", searchOpen: true, keyboardVisible: true }),
    ).toBe("dismiss-keyboard");
    expect(
      androidInlineSearchBackAction({
        platform: "android",
        searchOpen: true,
        keyboardVisible: false,
      }),
    ).toBe("close-search");
    expect(
      androidInlineSearchBackAction({
        platform: "android",
        searchOpen: false,
        keyboardVisible: false,
      }),
    ).toBe("ignore");
    expect(
      androidInlineSearchBackAction({ platform: "ios", searchOpen: true, keyboardVisible: false }),
    ).toBe("ignore");
  });
});
