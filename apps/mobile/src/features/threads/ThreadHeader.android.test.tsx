// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import {
  createNativeMemoryHarness,
  nativeEnv,
  renderNative,
  type NativeMemoryHarness,
} from "../../testing/memoryNativeHarness";

const layoutState = vi.hoisted(() => ({ usesSplitView: false }));

vi.mock("./useThreadHeaderOptions", async () => await import("./useThreadHeaderOptions.android"));
vi.mock("./ThreadGitControls", async () => await import("./ThreadGitControls.android"));
vi.mock("../../lib/copyThreadReference", () => ({ copyThreadShell: vi.fn(async () => true) }));
vi.mock("../goat-bot/useMobileThreadFollowMenu", () => ({
  useMobileThreadFollowMenu: () => ({ actions: [], select: () => {}, dialog: null }),
}));
vi.mock("./useThreadHistoryMenu", () => ({
  useThreadHistoryMenu: () => ({ actions: [], select: () => {}, dialog: null }),
}));
vi.mock("../layout/AdaptiveWorkspaceLayout", () => ({
  useAdaptiveWorkspaceLayout: () => ({
    layout: { usesSplitView: layoutState.usesSplitView },
    panes: { auxiliaryPaneVisible: false },
    toggleAuxiliaryPane: () => {},
    composerKeyboardActive: false,
  }),
}));
vi.mock("../workspace/useAndroidWorkspaceNavigation", () => ({
  useWorkspaceBackNavigation: () => () => {},
}));
vi.mock("../../components/ui/ScreenHeaderButton", () => ({ ScreenHeaderButton: () => null }));
vi.mock("../../components/ui/AppBar", () => ({
  AppBar: (props: {
    readonly onBack?: () => void;
    readonly actions?: ReadonlyArray<{
      readonly accessibilityLabel: string;
      readonly selected?: boolean;
      readonly onPress: () => void;
    }>;
  }) => (
    <div data-has-back={props.onBack ? "yes" : "no"}>
      {props.actions?.map((action) => (
        <button
          key={action.accessibilityLabel}
          type="button"
          data-selected={action.selected ? "yes" : "no"}
          onClick={action.onPress}
        >
          {action.accessibilityLabel}
        </button>
      ))}
    </div>
  ),
}));

import { ThreadHeader } from "./ThreadHeader";
import * as AndroidThreadGitControls from "./ThreadGitControls.android";

let harness: NativeMemoryHarness;
let view: ReturnType<typeof renderNative>;

afterEach(async () => {
  await view?.unmount();
  harness?.dispose();
  layoutState.usesSplitView = false;
});

function makeProps(liveCount: number, onPressTerminal: () => void) {
  return {
    title: "Foldable Android Thread",
    subtitle: "Working",
    headerColor: "#000",
    usesNativeHeaderGlass: false,
    gitControls: {
      environmentId: nativeEnv,
      threadId: "android-thread-1",
      canOpenTerminal: true,
      canOperateTerminal: true,
      projectScripts: [],
      terminalSessions: [],
      onOpenTerminal: vi.fn(),
      onRunProjectScript: vi.fn(),
      terminalButton: { liveCount, onPress: onPressTerminal },
    },
    hasThreadCwd: true,
    hasWorkspaceRoot: true,
    fileInspectorSupported: true,
    inspectorMode: null,
    onToggleInspector: () => {},
    onOpenGitInspector: () => {},
    onOpenFilesInspector: () => {},
  } as unknown as Parameters<typeof ThreadHeader>[0];
}

describe("ThreadHeader on Android platform module resolution", () => {
  it("exports terminalButton helpers from ThreadGitControls.android for Metro parity", () => {
    expect(typeof AndroidThreadGitControls.terminalButtonActive).toBe("function");
    expect(typeof AndroidThreadGitControls.terminalButtonLabel).toBe("function");
  });

  it("renders the one-tap terminal action both folded (compact) and unfolded (split view)", async () => {
    harness = createNativeMemoryHarness();
    const onPressTerminal = vi.fn();

    // Folded / compact width (usesSplitView = false)
    layoutState.usesSplitView = false;
    view = renderNative(harness, <ThreadHeader {...makeProps(0, onPressTerminal)} />);
    await view.render();

    const idleBtn = view.container.querySelector<HTMLButtonElement>("button");
    expect(idleBtn).not.toBeNull();
    expect(view.container.textContent).toContain("Open terminal");
    expect(view.container.querySelector('[data-has-back="yes"]')).not.toBeNull();
    await view.click("Open terminal");
    expect(onPressTerminal).toHaveBeenCalledTimes(1);

    // Unfolded / split view (usesSplitView = true) with running terminals
    layoutState.usesSplitView = true;
    await view.rerender(<ThreadHeader {...makeProps(2, onPressTerminal)} />);

    expect(view.container.textContent).toContain("Open terminal (2 running)");
    expect(view.container.querySelector('[data-has-back="no"]')).not.toBeNull();
    const activeBtn = Array.from(view.container.querySelectorAll("button")).find(
      (btn) => btn.textContent === "Open terminal (2 running)",
    );
    expect(activeBtn?.getAttribute("data-selected")).toBe("yes");
    await view.click("Open terminal (2 running)");
    expect(onPressTerminal).toHaveBeenCalledTimes(2);
  });
});
