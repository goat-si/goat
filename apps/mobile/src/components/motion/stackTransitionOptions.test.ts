import { describe, expect, it } from "vite-plus/test";
import {
  buildRootStackScreenOptions,
  extractRoutePresentations,
} from "./stackTransitionOptions";

describe("stackTransitionOptions", () => {
  it("extracts card, formSheet, modal and fullScreenModal presentations from screen configs", () => {
    const presentations = extractRoutePresentations({
      Home: { options: { headerShown: true } },
      Thread: { options: { headerShown: true } },
      GitOverview: { options: { presentation: "formSheet" } },
      ThreadBrowserPreview: { options: { presentation: "fullScreenModal" } },
      CustomModal: { options: { presentation: "modal" } },
    });
    expect(presentations).toEqual({
      Home: "card",
      Thread: "card",
      GitOverview: "formSheet",
      ThreadBrowserPreview: "fullScreenModal",
      CustomModal: "modal",
    });
  });

  it("preserves Home transparency and never paints opaque backgrounds on formSheets", () => {
    for (const platform of ["ios", "android"] as const) {
      expect(
        buildRootStackScreenOptions({
          routeName: "Home",
          platform,
          presentation: "card",
          usesSplitView: false,
          reducedMotion: false,
          screenBackgroundColor: "#0e1117",
          sheetBackgroundColor: "#171b22",
        }),
      ).toEqual({});

      expect(
        buildRootStackScreenOptions({
          routeName: "GitOverview",
          platform,
          presentation: "formSheet",
          usesSplitView: false,
          reducedMotion: false,
          screenBackgroundColor: "#0e1117",
          sheetBackgroundColor: "#171b22",
        }),
      ).toEqual({});
    }
  });

  it("keeps iOS native UIKit push gestures and only overrides sheet-surface card backgrounds", () => {
    const threadOpts = buildRootStackScreenOptions({
      routeName: "Thread",
      platform: "ios",
      presentation: "card",
      usesSplitView: false,
      reducedMotion: false,
      screenBackgroundColor: "#0e1117",
      sheetBackgroundColor: "#171b22",
    });
    expect(threadOpts).toEqual({});
    expect(threadOpts.animation).toBeUndefined();
    expect(threadOpts.gestureEnabled).toBeUndefined();

    const notesOpts = buildRootStackScreenOptions({
      routeName: "Notes",
      platform: "ios",
      presentation: "card",
      usesSplitView: false,
      reducedMotion: false,
      screenBackgroundColor: "#0e1117",
      sheetBackgroundColor: "#171b22",
    });
    expect(notesOpts).toEqual({ contentStyle: { backgroundColor: "#171b22" } });
    expect(notesOpts.animation).toBeUndefined();
  });

  it("applies directional slide, reduced-motion fade, split-view none, and matched theme surfaces on Android", () => {
    const threadPush = buildRootStackScreenOptions({
      routeName: "Thread",
      platform: "android",
      presentation: "card",
      usesSplitView: false,
      reducedMotion: false,
      screenBackgroundColor: "#0e1117",
      sheetBackgroundColor: "#171b22",
    });
    expect(threadPush).toEqual({
      animation: "slide_from_right",
      contentStyle: { backgroundColor: "#0e1117" },
    });
    expect(threadPush.animationDuration).toBeUndefined();

    const threadSplit = buildRootStackScreenOptions({
      routeName: "Thread",
      platform: "android",
      presentation: "card",
      usesSplitView: true,
      reducedMotion: false,
      screenBackgroundColor: "#0e1117",
      sheetBackgroundColor: "#171b22",
    });
    expect(threadSplit).toEqual({
      animation: "none",
      contentStyle: { backgroundColor: "#0e1117" },
    });

    const botReduced = buildRootStackScreenOptions({
      routeName: "GoatBot",
      platform: "android",
      presentation: "card",
      usesSplitView: false,
      reducedMotion: true,
      screenBackgroundColor: "#f5f5f5",
      sheetBackgroundColor: "#ffffff",
    });
    expect(botReduced).toEqual({
      animation: "fade",
      contentStyle: { backgroundColor: "#f5f5f5" },
    });

    const notesPush = buildRootStackScreenOptions({
      routeName: "Notes",
      platform: "android",
      presentation: "card",
      usesSplitView: false,
      reducedMotion: false,
      screenBackgroundColor: "#f5f5f5",
      sheetBackgroundColor: "#ffffff",
    });
    expect(notesPush).toEqual({
      animation: "slide_from_right",
      contentStyle: { backgroundColor: "#ffffff" },
    });

    const fullModal = buildRootStackScreenOptions({
      routeName: "ThreadBrowserPreview",
      platform: "android",
      presentation: "fullScreenModal",
      usesSplitView: false,
      reducedMotion: false,
      screenBackgroundColor: "#0e1117",
      sheetBackgroundColor: "#171b22",
    });
    expect(fullModal).toEqual({ animation: "fade_from_bottom" });

    const settingsRoot = buildRootStackScreenOptions({
      routeName: "Settings",
      platform: "android",
      presentation: "card",
      usesSplitView: false,
      reducedMotion: false,
      screenBackgroundColor: "#0e1117",
      sheetBackgroundColor: "#171b22",
    });
    expect(settingsRoot).toEqual({ contentStyle: { backgroundColor: "#0e1117" } });
  });
});
