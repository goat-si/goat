// @vitest-environment jsdom
// The route suite compiles Platform.OS to "ios" at build time. Exercise Android
// separately with its in-flow AppBar and a nonzero parent header measurement.
import { HeaderHeightContext } from "@react-navigation/elements";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { FileHeader } from "./ThreadFilesHeaders";

vi.mock("@react-navigation/elements", async () => ({
  HeaderHeightContext: (await import("react")).createContext<number | undefined>(undefined),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 24 }) }));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({ useAdaptiveWorkspaceLayout: () => ({}) }));
vi.mock("../../components/ui/AppBar", () => ({ AppBar: () => <header /> }));
vi.mock("../../components/ui/SegmentedControl", () => ({ SegmentedControl: () => <div role="tablist" /> }));

it("keeps the mode switch immediately after the Android toolbar without an iOS spacer", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(
      <HeaderHeightContext value={118}>
        <FileHeader
          title="README.md"
          subtitle="Docs"
          iconColor="currentColor"
          activeMode="preview"
          showModeSwitch
          fileInspectorSupported={false}
          onBack={vi.fn()}
          onReturnToThread={vi.fn()}
          actions={["preview", "source"].map((id) => ({ id, title: id, icon: "eye", inline: true, onPress: vi.fn() }))}
        />
      </HeaderHeightContext>,
    ));
    expect(container.querySelector('header + [role="tablist"]')).not.toBeNull();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
