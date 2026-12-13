// @vitest-environment jsdom

import { EnvironmentId, MessageId, RunId, ThreadId, TurnItemId } from "@goat2/contracts";
import { act, createRef, Profiler, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import { createNativeMemoryHarness } from "../../testing/memoryNativeHarness";
import {
  buildThreadFeed,
  createThreadFeedCache,
  failedFeedRunIds,
  threadFeedCompactionLabels,
  type ThreadFeedEntry,
  type ThreadFeedLatestRun,
} from "../../lib/threadActivity";
import {
  assistantMessage,
  command,
  projected,
  userMessage,
} from "../../lib/threadActivity.testkit";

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
    FadeInUp: transition,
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
vi.mock("./threadComputerUseEntry", () => ({ threadComputerUseEntry: () => null }));
vi.mock("../pull-requests/PullRequestPresentation", () => ({ PullRequestDiffStats: () => null }));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("../../state/assets", () => ({ useAssetUrl: () => null }));
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => true,
}));
vi.mock("./work-shimmer-arbiter", async () => ({
  FeedEntryShimmerContext: (await import("react")).createContext(0),
  useWorkShimmerTurn: () => false,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("@react-navigation/elements", async () => ({
  HeaderHeightContext: (await import("react")).createContext(0),
  useHeaderHeight: () => 0,
}));
vi.mock("./thread-work-log", () => ({
  collapsedWorkLogHeight: () => 40,
  THREAD_DISCLOSURE_TRANSITION_MS: 0,
  WORK_GROUP_TOGGLE_HEIGHT: 40,
  ThreadDisclosureChevron: () => null,
  ThreadWorkGroupToggle: () => null,
  ThreadThinkingRow: () => null,
  ThreadWorkLog: () => null,
  ShimmeringWorkContent: ({ label }: { label: string }) => <span>{label}</span>,
}));
vi.mock("./thread-workflow-opening", () => ({
  useWorkflowOpening: () => null,
  ThreadWorkflowOpening: () => null,
}));
vi.mock("./ThreadGuestShareBar", () => ({
  useThreadGuestShare: () => null,
  ThreadGuestPendingMessage: () => null,
}));
vi.mock("../layout/workspace-content-width", () => ({
  useWorkspaceSettledContentWidth: () => null,
}));
vi.mock("../../native/NativeWorkspaceColumns", () => ({
  useNativeWorkspaceColumnsSupported: () => false,
}));
vi.mock("../../native/native-layout-metrics", () => ({ useDeviceType: () => "phone" }));
vi.mock("../../native/useOpenPullRequest", () => ({ useOpenPullRequest: () => () => {} }));
vi.mock("./useFileChipShare", () => ({ useFileChipShare: () => () => {} }));
vi.mock("../../state/use-thread-selection", () => ({
  useThreadSelection: () => ({ selectedThread: null }),
}));
vi.mock("../../native/useMarkdownImageSource", () => {
  const resolve = () => null;
  return { useMarkdownImageSource: () => resolve };
});
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    environmentPresentations: { presentationAtom: () => Atom.make(null) },
    connectedEnvironmentIdsAtom: Atom.make([]),
    threadListEnvironmentsAtom: Atom.make([]),
    useEnvironmentPresentation: () => ({ isReady: true, presentation: null }),
  };
});
vi.mock("./MessageImageGalleryScope", () => ({
  MessageImageGalleryScope: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));
vi.mock("./ThreadMarkdownVideo", async () => ({
  ThreadMediaVisibleContext: (await import("react")).createContext(false),
  ThreadMarkdownVideo: () => null,
}));
vi.mock("../../native/SelectableMarkdownText", () => ({ SelectableMarkdownText: () => null }));
vi.mock("../../components/VideoPreviewModal", () => ({ VideoPreviewModal: () => null }));
vi.mock("../../components/FilePreviewModal", () => ({ FilePreviewModal: () => null }));
vi.mock("./use-visible-second-clock", () => ({
  useVisibleSecondClock: () => Date.parse("2026-06-20T00:00:10.000Z"),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", async () => {
  const { getMobileThemeVariables } = await import("../../lib/mobileTheme");
  const themeVariables = getMobileThemeVariables("goat-code", "dark");
  return {
    useAppearancePreferences: () => ({
      themeAppearance: "dark",
      appearance: { baseFontSize: 15 },
      themeVariables,
    }),
  };
});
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
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => () => {} }));
vi.mock("../cloud/dpop", async () => ({ layer: (await import("effect/Layer")).empty }));
vi.mock("expo", () => ({
  requireNativeModule: () => ({}),
  requireOptionalNativeModule: () => null,
  requireNativeView: () => () => null,
}));
vi.mock("expo-constants", () => ({
  default: { expoConfig: {}, executionEnvironment: "storeClient" },
}));
vi.mock("expo-haptics", () => ({}));
vi.mock("expo-clipboard", () => ({
  setStringAsync: async () => {},
  getStringAsync: async () => "",
}));
vi.mock("react-native-webview", () => ({ WebView: () => null }));
vi.mock("uniwind", () => ({
  withUniwind: (component: unknown) => component,
  useResolveClassNames: () => ({}),
}));
vi.mock("react-native-screens", () => ({
  Screen: () => null,
  ScreenStackHeaderConfig: () => null,
  ScrollViewMarker: ({ children }: { children: ReactNode }) => <>{children}</>,
}));
vi.mock("@goat/mobile-source-text", () => ({ SourceText: () => null }));
vi.mock(
  "@expo/ui/swift-ui",
  () => new Proxy({}, { get: (_target, key) => (key === "then" ? undefined : () => null) }),
);
vi.mock(
  "@expo/ui/swift-ui/modifiers",
  () => new Proxy({}, { get: (_target, key) => (key === "then" ? undefined : () => null) }),
);
vi.mock("expo-image", () => ({ Image: () => null }));
vi.mock("@expo/ui/community/masked-view", () => ({
  MaskedView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("@legendapp/list/reanimated", () => ({ AnimatedLegendList: () => null }));
vi.mock("react-native-svg", () => ({
  default: () => null,
  Defs: () => null,
  LinearGradient: () => null,
  Rect: () => null,
  Stop: () => null,
}));
vi.mock("./thread-command-output", () => ({
  ThreadCommandOutput: () => null,
  useCommandOutputStreaming: () => false,
}));
vi.mock("../../state/queries", () => ({ useTurnItemDetail: () => ({ data: null, error: null }) }));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => () => {} }));
vi.mock("./QuestionAnswerHistory", () => ({ QuestionAnswerHistory: () => <span>ANSWERED</span> }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./ThreadMarkdownImage", async () => ({
  ThreadMarkdownImage: () => null,
  MarkdownImageAvailableWidthContext: (await import("react")).createContext(0),
}));
vi.mock("./ThreadInlineFilePreview", () => ({ ThreadInlineFilePreview: () => null }));
vi.mock("expo-audio", () => ({
  AudioModule: {},
  setAudioModeAsync: async () => {},
  setIsAudioActiveAsync: async () => {},
}));
vi.mock("../../components/FilePreviewGallery", () => ({ FilePreviewGallery: () => null }));
vi.mock("./worktree-setup-sheet", () => ({
  WorktreeSetupSheet: ({ children }: { children: ReactNode }) => <div>{children}</div>,
}));

const counts = vi.hoisted(() => ({ rows: new Map<string, number>(), list: 0, lookups: 0 }));
vi.mock("@legendapp/list/keyboard", () => ({
  KeyboardAwareLegendList: ({
    data,
    renderItem,
  }: {
    data: Array<{ id: string }>;
    renderItem: (info: { item: { id: string }; index: number }) => ReactNode;
  }) => (
    <div>
      {data.map((item, index) => (
        <div key={item.id}>{renderItem({ item, index })}</div>
      ))}
    </div>
  ),
}));
vi.mock("./thread-feed/useThreadFeedListData", async (load) => {
  const actual = await load<typeof import("./thread-feed/useThreadFeedListData")>();
  return {
    useThreadFeedListData: (...args: Parameters<typeof actual.useThreadFeedListData>) => {
      counts.list++;
      return actual.useThreadFeedListData(...args);
    },
  };
});
vi.mock("./thread-feed/useThreadFeedRowLookups", async (load) => {
  const actual = await load<typeof import("./thread-feed/useThreadFeedRowLookups")>();
  return {
    useThreadFeedRowLookups: (...args: Parameters<typeof actual.useThreadFeedRowLookups>) => {
      counts.lookups++;
      return actual.useThreadFeedRowLookups(...args);
    },
  };
});
const readerTest = vi.hoisted(() => ({
  mode: "",
  preview: vi.fn(),
  stale: null as (() => void) | null,
}));
vi.mock("./threadFeedNativeGate", () => ({ nativeThreadFeedEnabled: () => readerTest.mode === "native" }));
vi.mock("./AssistantForkButton", () => ({
  AssistantForkButton: () => null,
  useAssistantFork: () => ({ available: false, fork: null }),
}));
vi.mock("./LiveAssistantMarkdownContent", () => ({ LiveAssistantMarkdownContent: () => null }));
vi.mock("../files/FileMarkdownPreview", () => ({
  FileMarkdownPreview: ({ markdown }: { markdown: string }) => {
    readerTest.preview(markdown);
    return <article>{markdown}</article>;
  },
}));
vi.mock("../../../modules/goat-thread-feed", async () => {
  const { useImperativeHandle, useRef, useState } = await import("react");
  const { emptyFeedState, applyRowBatch } = await import("../../../modules/goat-thread-feed/src/reducer");
  return {
    feedTypographyFromMarkdownSizes: () => ({}),
    threadFeedThemeFromVariables: () => ({ ok: true, theme: {} }),
    GoatThreadFeedView: ({ ref, onRowAction }: {
      ref: import("react").Ref<unknown>;
      onRowAction: (event: { nativeEvent: { rowId: string; actionId: string } }) => void;
    }) => {
      const state = useRef(emptyFeedState());
      const [rows, setRows] = useState(state.current.rows);
      useImperativeHandle(ref, () => ({
        applyRowBatch: async (batch: Parameters<typeof applyRowBatch>[1]) => {
          const outcome = applyRowBatch(state.current, batch);
          state.current = outcome.state;
          setRows(outcome.state.rows);
          return outcome.result;
        },
      }));
      readerTest.stale = () => onRowAction({ nativeEvent: { rowId: "message-assistant", actionId: "read" } });
      return <>{rows.map((row) => row.kind === "assistant" && row.actions?.map((action) => (
        <button key={row.id + action.id} aria-label={action.label}
          onClick={() => onRowAction({ nativeEvent: { rowId: row.id, actionId: action.id } })} />
      )))}</>;
    },
  };
});
vi.mock("./thread-feed/renderFeedEntry", async (load) => {
  const actual = await load<typeof import("./thread-feed/renderFeedEntry")>();
  return {
    renderFeedEntry: (...args: Parameters<typeof actual.renderFeedEntry>) => {
      if (readerTest.mode) return actual.renderFeedEntry(...args);
      const { item } = args[0];
      counts.rows.set(item.id, (counts.rows.get(item.id) ?? 0) + 1);
      return <span>{item.id}</span>;
    },
  };
});

import { STREAM_SETTLING_GUARD_MS } from "./threadStreamingPerf";
import { ThreadFeed, type ThreadFeedProps } from "./ThreadFeed";

it.each(["text", "tool"] as const)("isolates 30 history rows during %s updates", async (kind) => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const harness = createNativeMemoryHarness();
  counts.rows.clear();
  counts.list = 0;
  counts.lookups = 0;
  const history = Array.from({ length: 30 }, (_, i) =>
    projected(
      {
        ...userMessage(),
        id: TurnItemId.make(`item-${i}`),
        messageId: MessageId.make(`message-${i}`),
        runId: RunId.make(`run-${i}`),
        text: `History ${i}`,
      },
      i,
    ),
  );
  const cache = createThreadFeedCache();
  const makeFeed = (n: number, edited = false) =>
    buildThreadFeed(
      [
        ...history.map((row, index) => ({
          ...row,
          item: { ...row.item, ...(edited && index === 0 ? { text: "Edited history" } : {}) },
        })),
        projected(
          kind === "text"
            ? {
                ...assistantMessage(),
                runId: RunId.make("active"),
                text: `Answer ${n}`,
                streaming: true,
                status: "running",
              }
            : {
                ...command(),
                runId: RunId.make("active"),
                output: `Output ${n}`,
                status: n === 2 ? "failed" : "running",
              },
          30,
        ),
      ],
      { cache },
    );
  const props: ThreadFeedProps = {
    environmentId: EnvironmentId.make("env"),
    threadId: ThreadId.make("thread"),
    threadTitle: "Thread",
    detailRef: null,
    feed: makeFeed(0),
    queuedMessages: [],
    dispatchingMessageId: null,
    onEditPendingMessage: null,
    contentPresentation: { kind: "ready" },
    agentLabel: "Agent",
    latestRun: null,
    activeWorkStartedAt: null,
    listRef: createRef(),
    freeze: { value: false } as ThreadFeedProps["freeze"],
    anchorMessageId: null,
    contentInsetEndAdjustment: { value: 0 } as ThreadFeedProps["contentInsetEndAdjustment"],
    keyboardOffset: 0,
  };
  let feedCommits = 0;
  const root = createRoot(document.createElement("div"));
  const show = (feed: ThreadFeedProps["feed"]) =>
    act(() =>
      root.render(
        <Profiler
          id="feed"
          onRender={() => {
            feedCommits++;
          }}
        >
          <ThreadFeed {...props} feed={feed} />
        </Profiler>,
      ),
    );
  try {
    await show(props.feed);
    const before = new Map(counts.rows);
    const oldList = counts.list,
      oldLookups = counts.lookups,
      oldFeed = feedCommits;
    await show(makeFeed(1));
    expect([...counts.rows].filter(([key, value]) => value !== (before.get(key) ?? 0))).toEqual([
      [kind === "text" ? "message-assistant" : "run-fold:active", 2],
    ]);
    expect(history.every((_, i) => before.get(`message-${i}`) === 1)).toBe(true);
    const deltas = history.map(
      (_, i) => (counts.rows.get(`message-${i}`) ?? 0) - (before.get(`message-${i}`) ?? 0),
    );
    expect({
      history: deltas,
      list: counts.list - oldList,
      lookups: counts.lookups - oldLookups,
      feed: feedCommits - oldFeed,
    }).toEqual({
      history: Array(30).fill(0),
      list: 1,
      lookups: 1,
      feed: 1,
    });
    const secondBefore = new Map(counts.rows);
    await show(makeFeed(2));
    expect(
      [...counts.rows].filter(([key, value]) => value !== (secondBefore.get(key) ?? 0)),
    ).toEqual([[kind === "text" ? "message-assistant" : "run-fold:active", 3]]);
    expect({
      list: counts.list - oldList,
      lookups: counts.lookups - oldLookups,
      feed: feedCommits - oldFeed,
    }).toEqual({ list: 2, lookups: 2, feed: 2 });
    if (kind === "text") {
      const editBefore = new Map(counts.rows);
      await show(makeFeed(2, true));
      expect(
        [...counts.rows].filter(([key, value]) => value !== (editBefore.get(key) ?? 0)),
      ).toEqual([["message-0", 2]]);
    }
  } finally {
    await act(() => root.unmount());
    harness.dispose();
    vi.unstubAllGlobals();
  }
});

it.each(["rn", "native"])("opens the %s reader only on a long completed response tap", async (mode) => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const harness = createNativeMemoryHarness();
  const container = document.createElement("div");
  const root = createRoot(container);
  const text = "# Report\n\n" + "A detailed result. ".repeat(50) + "\n\n~~~ts\nconst value = 42;\n~~~";
  const reply = assistantMessage();
  const props: ThreadFeedProps = {
    environmentId: EnvironmentId.make("env"), threadId: ThreadId.make("thread"),
    threadTitle: "Thread", detailRef: null, feed: [], queuedMessages: [], dispatchingMessageId: null,
    onEditPendingMessage: null, contentPresentation: { kind: "ready" }, agentLabel: "Agent",
    latestRun: null, activeWorkStartedAt: null, listRef: createRef(),
    freeze: { value: false } as ThreadFeedProps["freeze"], anchorMessageId: null,
    contentInsetEndAdjustment: { value: 0 } as ThreadFeedProps["contentInsetEndAdjustment"], keyboardOffset: 0,
  };
  const show = (body: string, streaming = false, status: "running" | "failed" | "completed" = "completed") =>
    act(async () => {
      root.render(<ThreadFeed {...props}
        feed={buildThreadFeed([projected({ ...reply, text: body, streaming }, 0)])}
        latestRun={{ runId: reply.runId, status, startedAt: "2026-06-20T00:00:01.000Z",
          completedAt: status === "running" ? null : "2026-06-20T00:00:04.000Z" }}
      />);
    });
  const read = () => container.querySelector<HTMLButtonElement>('[aria-label="Read"]');
  const reader = () => container.querySelector('[role="dialog"] article');
  try {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    readerTest.mode = mode;
    readerTest.preview.mockClear();
    await show(text, true);
    expect(read()).toBeNull();
    await show(text);
    // Each platform uses its existing footer timing. Only RN delays Copy after streaming.
    const copy = () => container.querySelector('[aria-label="Copy message"]');
    expect(read() !== null).toBe(copy() !== null);
    expect(readerTest.preview).not.toHaveBeenCalled();
    act(() => { vi.advanceTimersByTime(STREAM_SETTLING_GUARD_MS); });
    expect(read()).not.toBeNull();
    await show(text, false, "running");
    expect(read()).toBeNull();
    if (mode === "native") {
      act(() => readerTest.stale!());
      expect(container.querySelector('[role="dialog"]')).toBeNull();
    }
    vi.useRealTimers();
    expect(read()).toBeNull();
    await show(text, false, "failed");
    expect(read()).toBeNull();
    await show("x".repeat(799));
    expect(read()).toBeNull();
    await show(text);
    expect(readerTest.preview).not.toHaveBeenCalled();
    expect(copy()).not.toBeNull();
    expect(read()).not.toBeNull();
    await act(async () => {
      read()!.click();
      await vi.dynamicImportSettled();
    });
    expect(reader()?.textContent).toBe(text);
    act(() => container.querySelector<HTMLButtonElement>('[aria-label="Close"]')!.click());
    expect(reader()).toBeNull();
    expect(read()).not.toBeNull();

    // A short terminal segment can finish a long response. Use Copy's visible segments.
    const part = "x".repeat(795);
    const split = buildThreadFeed([
      projected({ ...reply, id: TurnItemId.make("first"), messageId: MessageId.make("first"), text: part }, 0),
      projected({ ...reply, text: "End" }, 1),
    ]);
    await act(async () => root.render(<ThreadFeed {...props} feed={split} />));
    expect(container.querySelectorAll('[aria-label="Read"]')).toHaveLength(1);
    await act(async () => read()!.click());
    expect(reader()?.textContent).toBe(part + "\n\nEnd");
    await act(async () => root.render(<ThreadFeed {...props} threadId={ThreadId.make("other")} feed={split} />));
    expect(reader()).toBeNull();
  } finally {
    await act(() => root.unmount());
    vi.useRealTimers();
    readerTest.stale = null;
    readerTest.mode = "";
    harness.dispose();
    vi.unstubAllGlobals();
  }
});
