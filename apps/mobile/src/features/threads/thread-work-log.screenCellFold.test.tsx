// @vitest-environment jsdom
import { ThreadId, type OrchestrationV2TurnItem } from "@goat2/contracts";
import type { ReactNode } from "react";
import { beforeEach, expect, it, vi } from "vite-plus/test";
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
    WorkLogPressable: (props: {
      children?: ReactNode;
      accessibilityRole?: string;
      accessibilityLabel?: string;
      accessibilityState?: { expanded?: boolean };
      onPress?: () => void;
    }) => (
      <button
        type="button"
        data-role={props.accessibilityRole}
        aria-label={props.accessibilityLabel}
        aria-expanded={props.accessibilityState?.expanded}
        onClick={props.onPress}
      >
        {props.children}
      </button>
    ),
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
vi.mock("expo-haptics", () => ({ selectionAsync: () => Promise.resolve() }));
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
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <i data-symbol={props.name} />,
}));
vi.mock("./ThreadMarkdownImage", () => ({ ThreadMarkdownImage: () => null }));
vi.mock("../../components/FilePreviewGallery", () => ({ FilePreviewGallery: () => null }));

import { ThreadWorkLog } from "./thread-work-log";

function phoneStep(id: string, ordinal: number): OrchestrationV2TurnItem {
  return {
    ...base(id, `2026-06-20T00:00:0${ordinal}.000Z`, ordinal),
    type: "dynamic_tool",
    status: "completed",
    toolName: "mcp__goat__goat_screen_run",
    title: `Phone step ${ordinal}`,
    input: { action: "input", engine: "phone" },
    output: {
      cellStatus: "completed",
      durationMs: 200,
      images: [{ attachmentId: `${id}.0`, mimeType: "image/png", width: 1170, height: 2532 }],
    },
  } as unknown as OrchestrationV2TurnItem;
}

const activities = (() => {
  const feed = buildThreadFeed([projected(phoneStep("ph-1", 1), 0), projected(phoneStep("ph-2", 2), 1)]);
  return feed.flatMap((entry) => (entry.type === "activity-group" ? entry.activities : []));
})();

function renderLog(expandedRows: Readonly<Record<string, boolean>>, onToggleRow = vi.fn()) {
  const harness = createNativeMemoryHarness();
  const view = renderNative(
    harness,
    <ThreadWorkLog
      activities={activities}
      anchorKey="g-1"
      environmentId={nativeEnv}
      threadId={ThreadId.make("t")}
      copiedRowId={null}
      expandedRows={expandedRows}
      rowSizing={deriveThreadWorkLogSizing({ baseFontSize: 14, fontScale: 1 })}
      scrollPositions={new Map()}
      iconSubtleColor="#888"
      edgeFadeColor="#fff"
      themeAppearance="light"
      onCopyRow={() => {}}
      onToggleRow={onToggleRow}
      renderImage={() => null}
      renderReasoning={() => null}
      onPressPreview={() => {}}
    />,
  );
  return { harness, view, onToggleRow };
}

beforeEach(() => spy.threadComputerUseEntry.mockClear());

it("renders completed phone use steps as collapsed, expandable rows with a quiet screenshot glyph", async () => {
  const { harness, view, onToggleRow } = renderLog({});
  try {
    await view.render();
    const rows = [...view.container.querySelectorAll("button")].filter((node) =>
      node.getAttribute("aria-label")?.startsWith("Phone step"),
    );
    expect(rows).toHaveLength(2);
    for (const row of rows) {
      expect(row.getAttribute("data-role")).toBe("button");
      expect(row.getAttribute("aria-expanded")).toBe("false");
    }
    // Collapsed rows ask for no screenshot card, only a compact photo glyph per row.
    expect(spy.threadComputerUseEntry.mock.calls.every((call) => call[4] === false)).toBe(true);
    expect(view.container.querySelectorAll('i[data-symbol="photo"]')).toHaveLength(2);

    await view.click(rows[0]!.getAttribute("aria-label")!);
    expect(onToggleRow).toHaveBeenCalledWith(activities[0]!.id, "g-1", undefined);
  } finally {
    await view.unmount();
    harness.dispose();
  }
});

it("asks for the full screenshot card only for the expanded phone use step", async () => {
  const { harness, view } = renderLog({ [activities[1]!.id]: true });
  try {
    await view.render();
    const expandedCalls = spy.threadComputerUseEntry.mock.calls.filter((call) => call[4] === true);
    expect(expandedCalls.length).toBeGreaterThan(0);
    for (const call of expandedCalls) {
      expect((call[1] as { item: { id: string } }).item.id).toBe("ph-2");
    }
    const expandedRow = [...view.container.querySelectorAll("button")].find(
      (node) => node.getAttribute("aria-expanded") === "true",
    );
    expect(expandedRow?.getAttribute("aria-label")).toContain("Phone step 2");
    // The glyph stands in for the screenshot only while collapsed.
    expect(view.container.querySelectorAll('i[data-symbol="photo"]')).toHaveLength(1);
  } finally {
    await view.unmount();
    harness.dispose();
  }
});
