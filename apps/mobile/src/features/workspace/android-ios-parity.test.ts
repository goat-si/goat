import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vite-plus/test";

import {
  museDockBottomClearance,
  resolveWorkspaceTabBottomClearance,
} from "./workspace-tabs-state";
import {
  THREAD_LIST_V2_ROW_CONTENT_CLASS_NAME,
  THREAD_LIST_V2_ROW_DIVIDERS,
  getThreadListV2RowAppearance,
} from "../threads/thread-list-v2-row-appearance.android";
import { getMobileThemeVariables } from "../../lib/mobileTheme";

const MOBILE_SRC = resolve(import.meta.dirname, "../..");

function readSrc(relPath: string): string {
  return readFileSync(resolve(MOBILE_SRC, relPath), "utf8");
}

describe("Android <-> iOS UI & Live Behavior Parity", () => {
  describe("Floating Muse Dock bottom clearance parity", () => {
    it("reserves Muse Dock clearance on Android phones when usesFloatingDock is true", () => {
      expect(
        resolveWorkspaceTabBottomClearance({
          platform: "android",
          bottomInset: 24,
          showsComposer: true,
          usesFloatingDock: true,
        }),
      ).toBe(museDockBottomClearance({ bottomInset: 24, showsComposer: true }));

      expect(
        resolveWorkspaceTabBottomClearance({
          platform: "android",
          bottomInset: 24,
          showsComposer: false,
          usesFloatingDock: true,
        }),
      ).toBe(museDockBottomClearance({ bottomInset: 24, showsComposer: false }));
    });

    it("drops floating dock clearance to 16 when keyboard hides the dock on Android phones", () => {
      expect(
        resolveWorkspaceTabBottomClearance({
          platform: "android",
          bottomInset: 24,
          showsComposer: true,
          usesFloatingDock: true,
          keyboardVisible: true,
        }),
      ).toBe(16);
    });

    it("preserves compact split-view clearance when usesFloatingDock is false or omitted", () => {
      expect(
        resolveWorkspaceTabBottomClearance({
          platform: "android",
          bottomInset: 24,
          showsComposer: true,
        }),
      ).toBe(24);
      expect(
        resolveWorkspaceTabBottomClearance({
          platform: "android",
          bottomInset: 0,
          showsComposer: true,
          usesFloatingDock: false,
        }),
      ).toBe(16);
    });
  });

  describe("Android shell, floating dock, Settings & header wiring", () => {
    it("mounts WorkspaceMuseDock and ThreadsTabHeader on Android phone root without zeroing bottom safe area", () => {
      const root = readSrc("features/workspace/WorkspaceRootScreen.android.tsx");
      expect(root).toContain("WorkspaceMuseDock");
      expect(root).toContain("ThreadsTabHeader");
      expect(root).toContain("WorkspaceTabHeaderAboveContext");
      expect(root).not.toContain("<AndroidWorkspaceNavigation");
      expect(root).not.toMatch(/SafeAreaInsetsContext\s+value=\{\{\s*\.\.\.insets,\s*bottom:\s*0\s*\}\}/);
    });

    it("forwards settingsOpen from AndroidWorkspaceTabsProvider into WorkspaceTabsProvider", () => {
      const provider = readSrc("features/workspace/AndroidWorkspaceTabsProvider.tsx");
      expect(provider).toMatch(/<WorkspaceTabsProvider[\s\S]*?settingsOpen=\{settingsOpen\}/);
    });

    it("uses WorkspaceMuseDock for compactAndroidSettings while keeping tablet rail", () => {
      const layout = readSrc("features/layout/AdaptiveWorkspaceLayout.tsx");
      expect(layout).toMatch(/compactAndroidSettings\s*\?\s*\(\s*<WorkspaceMuseDock/);
      expect(layout).toContain("<AndroidWorkspaceNavigation");
      expect(layout).not.toMatch(
        /SafeAreaInsetsContext[\s\S]*?compactAndroidSettings\s*\?\s*\{\s*\.\.\.safeAreaInsets,\s*bottom:\s*0\s*\}/,
      );
    });

    it("hides native Android header at route level for Home and SettingsLegal in Stack.tsx", () => {
      const stack = readSrc("Stack.tsx");
      const homeBlock = stack.slice(stack.indexOf("Home: createNativeStackScreen"), stack.indexOf("Notes: createNativeStackScreen"));
      expect(homeBlock).toContain('headerShown: Platform.OS !== "android"');
      const legalOptionsIdx = stack.indexOf("const LEGAL_DOCUMENT_HEADER_OPTIONS");
      expect(legalOptionsIdx).toBeGreaterThan(-1);
      const legalBlock = stack.slice(legalOptionsIdx, legalOptionsIdx + 400);
      expect(legalBlock).toContain('headerShown: Platform.OS !== "android"');
    });

    it("prevents duplicate React sibling keys in ThreadDetailScreen", () => {
      const detail = readSrc("features/threads/ThreadDetailScreen.tsx");
      expect(detail).toContain("key={`automation:${props.environmentId}:${props.selectedThread.id}`}");
    });
  });

  describe("Android thread list screen-pane row parity with iOS", () => {
    it("uses shared px-5 dividers and omits invisible screen-pane card radius/overflow", () => {
      expect(THREAD_LIST_V2_ROW_DIVIDERS).toBe(true);
      expect(THREAD_LIST_V2_ROW_CONTENT_CLASS_NAME).toBe("px-5 py-2.5");
      const theme = getMobileThemeVariables("goat-code", "dark");
      const screenRow = getThreadListV2RowAppearance(theme, false, true);
      expect(screenRow.className).toBe("bg-screen");
      expect(screenRow.style).toBeUndefined();
      expect(screenRow.cardStyle).toBeUndefined();
      expect(screenRow.swipeContainerStyle).toBeUndefined();
      expect(screenRow.providerIconSurfaceColor).toBe(theme["--color-screen"]);

      const sidebarRow = getThreadListV2RowAppearance(theme, true, true);
      expect(sidebarRow.style?.backgroundColor).toBe(theme["--color-thread-selected"]);
      expect(sidebarRow.swipeContainerStyle).toBeDefined();
    });
  });

  describe("Edge-to-edge Android Modal translucency parity", () => {
    const modalFiles = [
      "features/home/ThreadListFilters.tsx",
      "features/fleet/FleetSwitcherSheet.tsx",
      "components/FilePreview.tsx",
      "features/goat-bot/MobileBotWork.tsx",
      "features/goat-bot/MobileBotTemplateSheet.tsx",
      "features/goat-bot/MobileBotPackageSheet.tsx",
      "features/goat-bot/MobileBotProfileSheet.tsx",
      "features/goat-bot/MobileBotFileViewer.tsx",
    ];

    it.each(modalFiles)("sets both statusBarTranslucent and navigationBarTranslucent on every <Modal> in %s", (relPath) => {
      const source = readSrc(relPath);
      const modals = [...source.matchAll(/<(?:Modal|AdaptiveSheetContainer)\b[\s\S]*?>/g)];
      expect(modals.length).toBeGreaterThan(0);
      for (const match of modals) {
        expect(match[0]).toContain("statusBarTranslucent");
        expect(match[0]).toContain("navigationBarTranslucent");
      }
    });
  });
});
