// @vitest-environment jsdom
import { EnvironmentId, MessageId, RunId, ThreadId, TurnItemId } from "@goat2/contracts";
import { Profiler, act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => {
  const Box = ({ children }: { children?: ReactNode }) => <div>{children}</div>;
  return {
    Alert: { alert: vi.fn() },
    Animated: { View: Box, Text: Box, Value: class {} },
    Platform: { OS: "ios", select: (obj: Record<string, unknown>) => obj.ios ?? obj.default },
    Pressable: Box,
    ScrollView: Box,
    StyleSheet: { create: <T,>(styles: T) => styles, hairlineWidth: 1, flatten: (s: unknown) => s },
    Text: Box,
    View: Box,
    useAnimatedValue: () => ({ interpolate: () => 0, setValue: () => {} }),
    useColorScheme: () => "dark",
    useWindowDimensions: () => ({ width: 393, height: 852, scale: 3, fontScale: 1 }),
  };
});

vi.mock("expo-constants", () => ({
  default: { expoConfig: {}, executionEnvironment: "storeClient" },
}));
vi.mock("expo-crypto", () => ({}));
vi.mock("expo-secure-store", () => ({}));
vi.mock("expo-clipboard", () => ({
  setStringAsync: async () => {},
  getStringAsync: async () => "",
}));
vi.mock("expo-file-system", () => ({
  Directory: class {},
  File: class {},
  Paths: { document: { uri: "file:///doc/" }, cache: { uri: "file:///cache/" } },
}));
vi.mock("../cloud/dpop", async () => ({ layer: (await import("effect/Layer")).empty }));
vi.mock("uniwind", () => ({
  withUniwind: (component: unknown) => component,
  useResolveClassNames: () => ({}),
}));
vi.mock("react-native-screens", () => ({
  Screen: () => null,
  ScreenStackHeaderConfig: () => null,
  ScrollViewMarker: ({ children }: { children: ReactNode }) => <>{children}</>,
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../lib/atomic-file", () => ({ writeFileAtomically: async () => {} }));

const keyboardStateSpy = vi.fn(() => 0);
vi.mock("react-native-keyboard-controller", () => ({
  useKeyboardState: (selector: (state: { height: number; isVisible: boolean }) => unknown) => {
    keyboardStateSpy();
    return selector({ height: 0, isVisible: false });
  },
}));

vi.mock("react-native-safe-area-context", async () => {
  const React = await import("react");
  const insets = { top: 47, bottom: 34, left: 0, right: 0 };
  return {
    SafeAreaInsetsContext: React.createContext(insets),
    useSafeAreaInsets: () => insets,
  };
});

vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ navigate: vi.fn(), setParams: vi.fn() }),
  useIsFocused: () => true,
}));

vi.mock("expo", () => ({
  requireNativeModule: () => ({}),
  requireOptionalNativeModule: () => null,
  requireNativeView: () => () => null,
}));

vi.mock("expo-linking", () => ({
  getInitialURL: async () => null,
  addEventListener: () => ({ remove: () => {} }),
}));

vi.mock("expo-haptics", () => ({}));
vi.mock("expo-image", () => ({ Image: () => null }));
vi.mock("@expo/ui/community/masked-view", () => ({
  MaskedView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("react-native-svg", () => ({
  default: () => null,
  Circle: () => null,
  Defs: () => null,
  LinearGradient: () => null,
  Path: () => null,
  Rect: () => null,
  Stop: () => null,
}));
vi.mock("react-native-reanimated", () => {
  const transition: { duration: () => typeof transition; reduceMotion: () => typeof transition } = {
    duration: () => transition,
    reduceMotion: () => transition,
  };
  return {
    default: {
      View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
      ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    },
    FadeIn: transition,
    FadeOut: transition,
    LinearTransition: transition,
    ReduceMotion: { System: 0 },
    useAnimatedStyle: () => ({}),
    useSharedValue: (value: number) => ({ value, set: () => {} }),
    withTiming: (value: number) => value,
  };
});

const patchFilesSpy = vi.fn((patch: string, key: string) => [
  {
    files: [
      {
        name: "src/app.ts",
        hunks: [{ patch, key, additionLines: 1, deletionLines: 1, hunkContent: [{ lines: 2 }] }],
      },
    ],
  },
]);
vi.mock("@pierre/diffs/utils/parsePatchFiles", () => ({
  parsePatchFiles: (patch: string, key: string) => patchFilesSpy(patch, key),
}));
vi.mock("../diffs/nativeReviewDiffSurface", () => ({
  resolveNativeReviewDiffView: () => null,
}));
vi.mock("../review/useNativeReviewDiffBridge", () => ({
  useNativeReviewDiffBridge: () => ({}),
}));
vi.mock("../../state/queries", () => ({
  useCheckpointDiff: () => ({ data: null, error: null, isPending: false }),
  useTurnItemDetail: () => ({ data: null, error: null, isPending: false }),
}));
vi.mock("../../state/use-selected-thread-worktree", () => ({
  useSelectedThreadWorktree: () => ({ selectedThreadCwd: "/repo" }),
}));
const { liveReasoningAtom } = vi.hoisted(() => {
  let writable: ReturnType<typeof import("effect/reactivity").Atom.make<string | null>> | null =
    null;
  return {
    liveReasoningAtom: {
      get: async () => {
        if (!writable) {
          const { Atom } = await import("effect/reactivity");
          writable = Atom.make<string | null>(null);
        }
        return writable;
      },
      current: () => writable,
    },
  };
});
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  const reasoningAtom = await liveReasoningAtom.get();
  return {
    environmentThreadDetails: {
      checkpointSummariesAtom: () => Atom.make([]),
      reasoningTextAtom: () => reasoningAtom,
    },
    threadEnvironment: {},
  };
});
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => () => {} }));
vi.mock("../../state/assets", () => ({ useAssetUrl: () => null }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => true,
}));
vi.mock("./work-shimmer-arbiter", () => ({ useWorkShimmerTurn: () => false }));
vi.mock("./widgetWebViewLru", async () => ({
  ThreadWidgetVisibilityContext: (await import("react")).createContext(null),
}));
vi.mock("./thread-subagent-group", () => ({ ThreadSubagentGroup: () => null }));
vi.mock("./ProposedPlanCard", () => ({ ProposedPlanCard: () => null }));
vi.mock("./BrowserAppIcon", () => ({ BrowserAppIcon: () => null }));
vi.mock("./ReplCodeText", () => ({ ReplCodeText: () => null, commandCodeText: () => "" }));
vi.mock("./threadComputerUseEntry", () => ({ threadComputerUseEntry: () => null }));
vi.mock("../pull-requests/PullRequestPresentation", () => ({ PullRequestDiffStats: () => null }));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("../../components/ui/Button", () => ({ Button: () => null }));
vi.mock("./ThreadMarkdownImage", () => ({ ThreadMarkdownImage: () => null }));
vi.mock("../../components/FilePreviewGallery", () => ({
  FilePreviewGallery: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));
vi.mock("./QuestionAnswerHistory", () => ({ QuestionAnswerHistory: () => null }));
vi.mock("./thread-command-output", () => ({
  ThreadCommandOutput: () => null,
  useCommandOutputStreaming: () => false,
}));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => () => {} }));
vi.mock("../../i18n/I18nProvider", () => ({ useFormattingLocale: () => "en-US" }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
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

// Capture extraData handed to LegendList in ThreadWorkGroupList
let lastWorkGroupExtraData: unknown[] = [];
vi.mock("@legendapp/list/reanimated", () => ({
  AnimatedLegendList: (props: {
    data: ReadonlyArray<unknown>;
    extraData?: unknown;
    renderItem: (info: { item: unknown; index: number }) => ReactNode;
    keyExtractor: (item: unknown, index: number) => string;
  }) => {
    lastWorkGroupExtraData.push(props.extraData);
    return (
      <div>
        {props.data.map((item, index) => (
          <div key={props.keyExtractor(item, index)}>{props.renderItem({ item, index })}</div>
        ))}
      </div>
    );
  },
}));

vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "dark",
    appearance: { baseFontSize: 15, codeFontSize: 13 },
    themeVariables: {},
  }),
}));
vi.mock("../settings/appearance/useAppearanceCodeSurface", () => ({
  useAppearanceCodeSurface: () => ({
    background: "#111",
    fontSize: 13,
    codeWordBreak: "break-word",
    nativeReviewDiffStyle: { rowHeight: 20 },
  }),
}));

import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  composerDraftsAtom,
  setComposerDraftContext,
  setComposerDraftText,
} from "../../state/use-composer-drafts";
import { buildThreadFeed, type ThreadFeedActivity } from "../../lib/threadActivity";
import { assistantMessage, base, projected } from "../../lib/threadActivity.testkit";
import { splitLiveVisualBlocks } from "./liveVisualBlocks";
import { FileChangeInlineDiff } from "./FileChangeInlineDiff";
import { ThreadWorkGroupToggle, ThreadWorkLog } from "./thread-work-log";
import { deriveThreadFeedPresentation } from "../../lib/threadActivity";
import { deriveMobileTurnCopyTextByTerminalId } from "./thread-feed/IsolatedFeedEntry";

describe("iPhone 120fps performance regressions", () => {
  it("setComposerDraftContext no-ops when context identity is unchanged during plain typing", () => {
    const key = "env-perf:thr-typing";
    setComposerDraftText(key, "hello");
    let notifications = 0;
    const unsub = appAtomRegistry.subscribe(composerDraftsAtom, () => {
      notifications += 1;
    });
    try {
      setComposerDraftContext(key, undefined);
      expect(notifications).toBe(0);
    } finally {
      unsub();
    }
  });

  it("ThreadWorkLog keeps LegendList extraData stable across appended tool rows", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    lastWorkGroupExtraData = [];

    const makeActivity = (id: string, command: string): ThreadFeedActivity =>
      ({
        id,
        groupedToolDetail: true,
        canExpand: true,
        prominent: false,
        getFullDetail: () => command,
        workEntry: {
          id,
          tone: "tool",
          label: command,
          detail: command,
          createdAt: "2026-12-10T00:00:00.000Z",
        } as ThreadFeedActivity["workEntry"],
        projectedItem: projected(
          {
            id: TurnItemId.make(id),
            runId: RunId.make("run-1"),
            ordinal: 1,
            type: "command_execution",
            status: "completed",
            streaming: false,
            input: command,
            output: "",
            createdAt: "2026-12-10T00:00:00.000Z" as never,
            updatedAt: "2026-12-10T00:00:00.000Z" as never,
          } as never,
          0,
        ),
      }) as unknown as ThreadFeedActivity;

    const row1 = makeActivity("act-1", "git status");
    const row2 = makeActivity("act-2", "git diff");
    const expandedRows: Record<string, boolean> = {};
    const scrollPositions = new Map();
    const rowSizing = {
      textSizeKey: "15:1",
      estimatedRowHeight: 28,
      fixedRowHeight: 28,
    };
    const onCopyRow = vi.fn();
    const onToggleRow = vi.fn();
    const renderImage = vi.fn(() => null);
    const renderReasoning = vi.fn(() => null);
    const onPressPreview = vi.fn();

    const container = document.createElement("div");
    const root = createRoot(container);
    let profilerCommits = 0;
    try {
      await act(async () =>
        root.render(
          <Profiler
            id="work-log"
            onRender={() => {
              profilerCommits += 1;
            }}
          >
            <ThreadWorkLog
              activities={[row1]}
              anchorKey="group-1"
              environmentId={EnvironmentId.make("env-1")}
              threadId={ThreadId.make("thr-1")}
              copiedRowId={null}
              expandedRows={expandedRows}
              rowSizing={rowSizing}
              scrollPositions={scrollPositions}
              iconSubtleColor="#888"
              edgeFadeColor="#000"
              themeAppearance="dark"
              onCopyRow={onCopyRow}
              onToggleRow={onToggleRow}
              renderImage={renderImage}
              renderReasoning={renderReasoning}
              onPressPreview={onPressPreview}
            />
          </Profiler>,
        ),
      );
      await act(async () =>
        root.render(
          <Profiler
            id="work-log"
            onRender={() => {
              profilerCommits += 1;
            }}
          >
            <ThreadWorkLog
              activities={[row1, row2]}
              anchorKey="group-1"
              environmentId={EnvironmentId.make("env-1")}
              threadId={ThreadId.make("thr-1")}
              copiedRowId={null}
              expandedRows={expandedRows}
              rowSizing={rowSizing}
              scrollPositions={scrollPositions}
              iconSubtleColor="#888"
              edgeFadeColor="#000"
              themeAppearance="dark"
              onCopyRow={onCopyRow}
              onToggleRow={onToggleRow}
              renderImage={renderImage}
              renderReasoning={renderReasoning}
              onPressPreview={onPressPreview}
            />
          </Profiler>,
        ),
      );

      expect(profilerCommits).toBeGreaterThanOrEqual(2);
      expect(lastWorkGroupExtraData.length).toBeGreaterThanOrEqual(2);
      // extraData must keep identity when only activities grew (no copied/expanded/appearance change)
      expect(lastWorkGroupExtraData[lastWorkGroupExtraData.length - 1]).toBe(
        lastWorkGroupExtraData[0],
      );
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("FileChangeInlineDiff does not re-parse patch when TurnItem object reference changes with identical patch and target paths", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    patchFilesSpy.mockClear();

    const makeRow = (updatedAt: string) =>
      projected(
        {
          id: TurnItemId.make("fc-1"),
          runId: RunId.make("run-1"),
          ordinal: 1,
          type: "file_change",
          status: "completed",
          streaming: false,
          fileName: "src/app.ts",
          patch: "--- a/src/app.ts\n+++ b/src/app.ts\n@@ -1 +1 @@\n-a\n+b\n",
          createdAt: "2026-12-10T00:00:00.000Z" as never,
          updatedAt: updatedAt as never,
        } as never,
        0,
      );

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(
          <FileChangeInlineDiff
            environmentId={EnvironmentId.make("env-1")}
            row={makeRow("2026-12-10T00:00:01.000Z")}
          />,
        ),
      );
      expect(patchFilesSpy).toHaveBeenCalledTimes(1);

      await act(async () =>
        root.render(
          <FileChangeInlineDiff
            environmentId={EnvironmentId.make("env-1")}
            row={makeRow("2026-12-10T00:00:02.000Z")}
          />,
        ),
      );
      expect(patchFilesSpy).toHaveBeenCalledTimes(1);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("splitLiveVisualBlocks handles CommonMark closing fences (0-3 spaces, no leading tab, trailing spaces/tabs)", () => {
    const md = [
      "```ts",
      "const x = 'live-html';",
      "\t```", // leading tab MUST NOT close outer fence
      "   ```   \t", // 3 spaces + trailing spaces/tab closes outer fence
      "```chart-json title=\"Metrics\"",
      '{"type":"bar"}',
      "    ```", // 4 spaces MUST NOT close chart-json fence
      "  ````  ", // 2 spaces + >=3 backticks closes fence
      "after",
    ].join("\n");
    const segments = splitLiveVisualBlocks(md, false);
    const chart = segments.find((s) => s.kind === "chart-json");
    expect(chart).toBeDefined();
    expect(chart?.closed).toBe(true);
    expect(chart?.rawJson).toContain('{"type":"bar"}');
    expect(chart?.rawJson).toContain("    ```");
    const tail = segments[segments.length - 1];
    expect(tail?.kind).toBe("markdown");
    expect(tail?.kind === "markdown" ? tail.markdown.trim() : "").toBe("after");
  });

  it("deriveMobileTurnCopyTextByTerminalId preserves multi-segment assistant turn copy text across rebuilds", () => {
    const run1 = RunId.make("run-copy-1");
    const feed = buildThreadFeed([
      projected(
        {
          ...assistantMessage("2026-12-10T00:00:01.000Z"),
          id: TurnItemId.make("a-1"),
          messageId: MessageId.make("m-1"),
          runId: run1,
          text: "First paragraph",
        },
        0,
      ),
      projected(
        {
          ...assistantMessage("2026-12-10T00:00:02.000Z"),
          id: TurnItemId.make("a-2"),
          messageId: MessageId.make("m-2"),
          runId: run1,
          text: "Second paragraph",
        },
        1,
      ),
    ]);
    const terminalIds = new Set(["m-2"]);
    const map1 = deriveMobileTurnCopyTextByTerminalId(feed, terminalIds);
    const map2 = deriveMobileTurnCopyTextByTerminalId([...feed], terminalIds);
    expect(map1.get("m-2")).toBe("First paragraph\n\nSecond paragraph");
    expect(map2.get("m-2")).toBe("First paragraph\n\nSecond paragraph");
  });

  it("streams reasoning deltas through LiveReasoningMarkdown without re-rendering ThreadWorkLog", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const { RegistryContext } = await import("@effect/atom-react");
    const atom = await liveReasoningAtom.get();
    appAtomRegistry.set(atom, "Step 1");

    const envId = EnvironmentId.make("env-1");
    const threadId = ThreadId.make("thr-1");
    const detailRef = scopeThreadRef(envId, threadId);
    const reasoningRow = {
      id: "reason-1",
      groupedToolDetail: true,
      canExpand: true,
      prominent: false,
      getFullDetail: () => "Step 1",
      workEntry: {
        id: "reason-1",
        tone: "thinking",
        label: "Thinking",
        detail: "Step 1",
        createdAt: "2026-12-10T00:00:00.000Z",
      },
      projectedItem: projected(
        {
          id: TurnItemId.make("reason-1"),
          runId: RunId.make("run-1"),
          ordinal: 1,
          type: "reasoning",
          status: "running",
          streaming: true,
          text: "Step 1",
          createdAt: "2026-12-10T00:00:00.000Z" as never,
          updatedAt: "2026-12-10T00:00:00.000Z" as never,
        } as never,
        0,
      ),
    } as unknown as ThreadFeedActivity;

    const renderedReasoningTexts: string[] = [];
    const renderReasoning = (text: string) => {
      renderedReasoningTexts.push(text);
      return <span>{text}</span>;
    };
    let parentRenders = 0;
    function ParentHost() {
      parentRenders += 1;
      return (
        <ThreadWorkLog
          activities={[reasoningRow]}
          anchorKey="reason-group"
          environmentId={envId}
          threadId={threadId}
          detailRef={detailRef}
          copiedRowId={null}
          expandedRows={{}}
          rowSizing={{ textSizeKey: "15:1", estimatedRowHeight: 28, fixedRowHeight: 28 }}
          scrollPositions={new Map()}
          iconSubtleColor="#888"
          edgeFadeColor="#000"
          themeAppearance="dark"
          onCopyRow={vi.fn()}
          onToggleRow={vi.fn()}
          renderImage={() => null}
          renderReasoning={renderReasoning}
          onPressPreview={vi.fn()}
        />
      );
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={appAtomRegistry}>
            <ParentHost />
          </RegistryContext.Provider>,
        ),
      );
      expect(parentRenders).toBe(1);
      expect(renderedReasoningTexts).toEqual(["Step 1"]);

      await act(async () => {
        appAtomRegistry.set(atom, "Step 1 -> Step 2");
      });
      await act(async () => {
        appAtomRegistry.set(atom, "Step 1 -> Step 2 -> Step 3");
      });
      expect(renderedReasoningTexts).toEqual([
        "Step 1",
        "Step 1 -> Step 2",
        "Step 1 -> Step 2 -> Step 3",
      ]);
      expect(container.textContent).toContain("Step 1 -> Step 2 -> Step 3");
      // ParentHost + ThreadWorkLog must NOT re-render while reasoning streams into LiveReasoningMarkdown
      expect(parentRenders).toBe(1);
    } finally {
      appAtomRegistry.set(atom, null);
      await act(async () => root.unmount());
    }
  });

  it("updates collapsed ThreadWorkGroupToggle 4-line reasoning preview live even from empty initial text without re-rendering parent", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const { RegistryContext } = await import("@effect/atom-react");
    const atom = await liveReasoningAtom.get();
    appAtomRegistry.set(atom, "");

    const envId = EnvironmentId.make("env-1");
    const threadId = ThreadId.make("thr-1");
    const detailRef = scopeThreadRef(envId, threadId);
    const runId = RunId.make("run-live-reason");
    const initialReasoningItem = projected(
      {
        ...base("reason-collapsed-1", "2026-12-10T00:00:00.000Z", 1),
        runId,
        type: "reasoning",
        status: "running",
        completedAt: null,
        streaming: true,
        text: "",
      },
      0,
    );

    const feed = buildThreadFeed([initialReasoningItem]);
    const presented = deriveThreadFeedPresentation(
      feed,
      {
        runId,
        status: "running",
        startedAt: "2026-12-10T00:00:00.000Z",
        completedAt: null,
      },
      new Set(),
      new Set(),
      "2026-12-10T00:00:00.000Z",
    );
    const toggle = presented.find((entry) => entry.type === "work-toggle");
    expect(toggle?.type).toBe("work-toggle");
    if (!toggle || toggle.type !== "work-toggle") return;
    const toggleEntry = toggle;
    expect(toggleEntry.thought).toBeUndefined();
    expect(toggleEntry.liveThoughtItem).toBe(initialReasoningItem);

    let parentRenders = 0;
    function CollapsedToggleHost() {
      parentRenders += 1;
      return (
        <ThreadWorkGroupToggle
          environmentId={envId}
          rowSizing={{ textSizeKey: "15:1", estimatedRowHeight: 28, fixedRowHeight: 28 }}
          expanded={toggleEntry.expanded}
          hiddenCount={toggleEntry.hiddenCount}
          iconSubtleColor="#888"
          summary={toggleEntry.summary}
          summaryKind={toggleEntry.summaryKind}
          themeAppearance="dark"
          hasFailure={toggleEntry.hasFailure}
          shimmer={toggleEntry.shimmer}
          thought={toggleEntry.thought}
          detailRef={detailRef}
          liveThoughtItem={toggleEntry.liveThoughtItem}
          onToggle={vi.fn()}
        />
      );
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(
          <RegistryContext.Provider value={appAtomRegistry}>
            <CollapsedToggleHost />
          </RegistryContext.Provider>,
        ),
      );
      expect(parentRenders).toBe(1);
      expect(container.textContent).not.toContain("Scanning diff");

      await act(async () => {
        appAtomRegistry.set(atom, "Scanning diff for regressions");
      });
      expect(container.textContent).toContain("Scanning diff for regressions");

      await act(async () => {
        appAtomRegistry.set(atom, "Scanning diff for regressions\nChecking collapsed preview");
      });
      expect(container.textContent).toContain("Checking collapsed preview");
      expect(parentRenders).toBe(1);
    } finally {
      appAtomRegistry.set(atom, null);
      await act(async () => root.unmount());
    }
  });
});
