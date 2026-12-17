// @vitest-environment jsdom
import { ThreadId, type OrchestrationV2TurnItem } from "@goat2/contracts";
import type { ReactNode } from "react";
import { expect, it, vi } from "vite-plus/test";
import {
  createNativeMemoryHarness,
  nativeEnv,
  renderNative,
} from "../../testing/memoryNativeHarness";
import { base, projected } from "../../lib/threadActivity.testkit";
import { buildThreadFeed } from "../../lib/threadActivity";
import { deriveThreadWorkLogSizing } from "../../lib/layout";

const spy = vi.hoisted(() => ({
  threadComputerUseEntry: vi.fn((..._args: unknown[]) => null),
}));

vi.mock("react-native-reanimated", () => {
  const transition: { duration: () => typeof transition; reduceMotion: () => typeof transition } = {
    duration: () => transition,
    reduceMotion: () => transition,
  };
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    FadeIn: transition,
    FadeOut: transition,
    LinearTransition: transition,
    ReduceMotion: { System: 0 },
    useAnimatedStyle: () => ({}),
    useSharedValue: (value: number) => ({ value, set: () => {} }),
    withTiming: (value: number) => value,
  };
});
vi.mock("./thread-subagent-group", () => ({ ThreadSubagentGroup: () => null }));
vi.mock("./ProposedPlanCard", () => ({ ProposedPlanCard: () => null }));
vi.mock("./FileChangeInlineDiff", () => ({ FileChangeInlineDiff: () => null }));
vi.mock("./BrowserAppIcon", () => ({ BrowserAppIcon: () => null }));
vi.mock("./ReplCodeText", () => ({ ReplCodeText: () => null, commandCodeText: () => "" }));
vi.mock("./threadComputerUseEntry", () => ({
  threadComputerUseEntry: spy.threadComputerUseEntry,
}));
vi.mock("../pull-requests/PullRequestPresentation", () => ({ PullRequestDiffStats: () => null }));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("../../state/assets", () => ({ useAssetUrl: () => null }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => true,
}));
vi.mock("./work-shimmer-arbiter", () => ({ useWorkShimmerTurn: () => false }));
vi.mock("./work-log-layout", () => {
  const Container = ({ children }: { children?: ReactNode }) => <div>{children}</div>;
  return {
    EXPANDABLE_ROW_MIN_HEIGHT: 44,
    WorkLogLabel: Container,
    WorkLogBlock: Container,
    WorkLogRows: Container,
    WorkLogIconSlot: Container,
    WorkLogPressable: Container,
  };
});
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../state/threads", () => ({ environmentThreadDetails: {}, threadEnvironment: {} }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn() }));
vi.mock("../cloud/dpop", async () => ({ layer: (await import("effect/Layer")).empty }));
vi.mock("expo", () => ({
  requireNativeModule: () => ({}),
  requireOptionalNativeModule: () => null,
}));
vi.mock("expo-constants", () => ({
  default: { expoConfig: {}, executionEnvironment: "storeClient" },
}));
vi.mock("expo-haptics", () => ({}));
vi.mock("expo-image", () => ({ Image: () => null }));
vi.mock("@expo/ui/community/masked-view", () => ({
  MaskedView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("@legendapp/list/reanimated", () => ({ AnimatedLegendList: () => null }));
vi.mock("react-native-svg", () => ({
  default: () => null,
  Circle: () => null,
  Defs: () => null,
  LinearGradient: () => null,
  Path: () => null,
  Rect: () => null,
  Stop: () => null,
}));
vi.mock("./thread-command-output", () => ({
  ThreadCommandOutput: () => null,
  useCommandOutputStreaming: () => false,
}));
vi.mock("../../state/queries", () => ({ useTurnItemDetail: () => ({ data: null, error: null }) }));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => () => {} }));
vi.mock("./QuestionAnswerHistory", () => ({ QuestionAnswerHistory: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./ThreadMarkdownImage", () => ({ ThreadMarkdownImage: () => null }));
vi.mock("../../components/FilePreviewGallery", () => ({ FilePreviewGallery: () => null }));

import { ThreadWorkLog } from "./thread-work-log";

it("passes active liveView action to threadComputerUseEntry for running screen_cell entries (C-P1-2)", async () => {
  spy.threadComputerUseEntry.mockClear();
  const onOpenLiveView = vi.fn();
  const item: OrchestrationV2TurnItem = {
    ...base("cell-1", "2026-06-20T00:00:01.000Z", 0),
    type: "dynamic_tool",
    status: "running",
    toolName: "screen_run",
    title: "Checking dashboard",
    input: { action: "observe", engine: "chromium" },
    output: { cellStatus: "running", images: [] },
  } as unknown as OrchestrationV2TurnItem;
  const feed = buildThreadFeed([projected(item, 0)]);
  const group = feed.find((entry) => entry.type === "activity-group");
  if (!group || group.type !== "activity-group") {
    throw new Error("Expected activity-group for screen_cell");
  }

  const harness = createNativeMemoryHarness();
  const view = renderNative(
    harness,
    <ThreadWorkLog
      activities={group.activities}
      anchorKey="g-1"
      environmentId={nativeEnv}
      threadId={ThreadId.make("t")}
      copiedRowId={null}
      expandedRows={{}}
      rowSizing={deriveThreadWorkLogSizing({ baseFontSize: 14, fontScale: 1 })}
      scrollPositions={new Map()}
      iconSubtleColor="#888"
      edgeFadeColor="#fff"
      themeAppearance="light"
      onCopyRow={() => {}}
      onToggleRow={() => {}}
      renderImage={() => null}
      renderReasoning={() => null}
      onPressPreview={() => {}}
      onOpenLiveView={onOpenLiveView}
    />,
  );
  try {
    await view.render();
    expect(spy.threadComputerUseEntry).toHaveBeenCalled();
    const lastCall = spy.threadComputerUseEntry.mock.calls.at(-1);
    const liveView = lastCall?.[6] as
      | { readonly active: boolean; readonly kind: "browser" | "desktop"; readonly onOpenLiveView: () => void }
      | undefined;
    expect(liveView?.active).toBe(true);
    expect(liveView?.kind).toBe("browser");
    liveView?.onOpenLiveView();
    expect(onOpenLiveView).toHaveBeenCalledWith({
      surface: "browser",
      threadId: ThreadId.make("thread-1"),
    });
  } finally {
    await view.unmount();
    harness.dispose();
  }
});
