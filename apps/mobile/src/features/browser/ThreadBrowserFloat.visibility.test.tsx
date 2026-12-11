// @vitest-environment jsdom
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Option from "effect/Option";
import type { ReactNode } from "react";
import { expect, it, vi } from "vite-plus/test";
const data = vi.hoisted(() => ({ owner: "person", reason: null as string | null }));
vi.mock("@react-navigation/native", () => ({ useIsFocused: () => true }));
vi.mock("react-native-reanimated", () => ({ default: { View: (p: { children?: ReactNode }) => <div>{p.children}</div> }, FadeIn: { duration: () => ({ reduceMotion: () => undefined }) }, FadeOut: { duration: () => ({ reduceMotion: () => undefined }) }, ReduceMotion: { System: "system" } }));
vi.mock("../../lib/appState", () => ({ useAppForeground: () => true }));
vi.mock("../../state/preview", () => ({ useThreadServerBrowserTabs: () => ({ tabs: [], loaded: true }) }));
vi.mock("../../state/session", () => ({
  usePreparedConnection: () => Option.none(),
  useEnvironmentIsGoat2Pen: () => true,
  useEnvironmentScope: () => true,
}));
vi.mock("../../state/goat2PhoneCapabilities", () => ({ useGoat2BrowserOwners: () => ({ ready: true, machine: "Mac", tabs: { tab: { tabId: "tab", owner: data.owner } }, cursors: {} }) }));
vi.mock("./useGoat2LiveView", () => ({ useGoat2LiveView: () => ({ frame: { mime: "image/jpeg", data: "YWJj", width: 10, height: 10 }, unavailableReason: data.reason }) }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./PreviewStreamWebView", () => ({ PreviewStreamWebView: () => null }));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({ useAppearancePreferences: () => ({ themeVariables: {} }) }));
import { createNativeMemoryHarness, renderNative } from "../../testing/memoryNativeHarness";
vi.doMock("../../state/session", () => ({
  usePreparedConnection: () => Option.none(),
  useEnvironmentIsGoat2Pen: () => true,
  useEnvironmentScope: () => true,
}));
const { ThreadBrowserFloat } = await import("./ThreadBrowserFloat");
it("shows person and unknown frames, and masks private frames", async () => {
  const harness = createNativeMemoryHarness();
  const element = () => <ThreadBrowserFloat environmentId={EnvironmentId.make("env")} threadId={ThreadId.make("t")} enabled top={0} onOpen={() => {}} />;
  const view = renderNative(harness, element());
  try {
    for (const owner of ["person", "unknown"]) {
      data.owner = owner; data.reason = null;
      await view.rerender(element());
      expect(view.container.querySelector('img[src="data:image/jpeg;base64,YWJj"]')).not.toBeNull();
      expect(view.container.textContent).not.toContain("A person is in control");
      expect(view.container.textContent).not.toContain("Hidden: GOAT can't tell");
    }
    data.reason = "private";
    await view.rerender(element());
    expect(view.container.querySelector("img")).toBeNull();
  } finally { await view.unmount(); harness.dispose(); }
});
