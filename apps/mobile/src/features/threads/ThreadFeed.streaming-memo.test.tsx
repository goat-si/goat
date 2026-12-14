import { EnvironmentId, MessageId, RunId, TurnItemId } from "@goat2/contracts";
import { act, Profiler, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";
import "../../testing/memoryNativeHarness";
import {
  buildThreadFeed,
  failedFeedRunIds,
  threadFeedCompactionLabels,
  type ThreadFeedEntry,
  type ThreadFeedLatestRun,
} from "../../lib/threadActivity";
import { AssistantMarkdownBlocks } from "./AssistantMarkdownBlocks";
import { UserMessageContent } from "./thread-feed/UserMessageContent";
import { assistantMessage, projected, userMessage } from "../../lib/threadActivity.testkit";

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
vi.mock("../../native/useMarkdownImageSource", () => ({
  useMarkdownImageSource: () => () => null,
}));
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
  return {
    useAppearancePreferences: () => ({
      themeAppearance: "dark",
      appearance: { baseFontSize: 15 },
      themeVariables: getMobileThemeVariables("goat-code", "dark"),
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
vi.mock("@legendapp/list/keyboard", () => ({
  KeyboardAwareLegendList: () => null,
}));
vi.mock("@legendapp/list/react-native", () => ({ useViewabilityAmount: () => {} }));

import {
  deriveIsolatedFeedRowProps,
  deriveMobileTurnCopyTextByTerminalId,
  IsolatedFeedEntry,
} from "./ThreadFeed";

function computeTerminalAssistantMessageIds(feed: ReadonlyArray<ThreadFeedEntry>): ReadonlySet<string> {
  const terminalIdsByTurn = new Map<RunId, string>();
  for (const entry of feed) {
    if (entry.type === "message" && entry.message.role === "assistant" && entry.message.runId) {
      terminalIdsByTurn.set(entry.message.runId, entry.message.id);
    }
  }
  return new Set(terminalIdsByTurn.values());
}

describe("ThreadFeed streaming row memoization", () => {
  it("does not re-render historical IsolatedFeedEntry rows when streaming deltas update the active row", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

    const run1 = RunId.make("run-1");
    const run2 = RunId.make("run-2");
    const historicalFeed = buildThreadFeed([
      projected(
        {
          ...userMessage("2026-06-20T00:00:01.000Z"),
          id: TurnItemId.make("u1"),
          messageId: MessageId.make("u1"),
          runId: run1,
          text: "First question",
        },
        0,
      ),
      projected(
        {
          ...assistantMessage("2026-06-20T00:00:02.000Z"),
          id: TurnItemId.make("a1"),
          messageId: MessageId.make("a1"),
          runId: run1,
          text: "First answer",
        },
        1,
      ),
      projected(
        {
          ...userMessage("2026-06-20T00:00:03.000Z"),
          id: TurnItemId.make("u2"),
          messageId: MessageId.make("u2"),
          runId: run2,
          text: "Second question",
        },
        2,
      ),
    ]);
    const makeStreamingRow = (text: string): ThreadFeedEntry => {
      const built = buildThreadFeed([
        projected(
          {
            ...assistantMessage("2026-06-20T00:00:04.000Z"),
            id: TurnItemId.make("a2"),
            messageId: MessageId.make("a2"),
            runId: run2,
            text,
            streaming: true,
          },
          3,
        ),
      ]);
      return built[0]!;
    };

    const renderCounts = new Map<string, number>();
    const stableAppearanceKey = { theme: "dark" };
    const latestRun: ThreadFeedLatestRun = {
      runId: run2,
      status: "running",
      startedAt: "2026-06-20T00:00:03.000Z",
      completedAt: null,
    };

    function Harness(props: { readonly feed: ReadonlyArray<ThreadFeedEntry> }) {
      // Simulate ThreadFeed recomputing fresh lookup Sets/Maps on every streaming delta.
      const failedRunIds = failedFeedRunIds(props.feed, latestRun);
      const terminalAssistantMessageIds = computeTerminalAssistantMessageIds(props.feed);
      const compactionLabelsByEntryId = threadFeedCompactionLabels(props.feed);

      return (
        <div>
          {props.feed.map((entry, index) => {
            const isolation = deriveIsolatedFeedRowProps(entry, {
              failedRunIds,
              terminalAssistantMessageIds,
              compactionLabelsByEntryId,
            });
            return (
              <IsolatedFeedEntry
                key={entry.id}
                entry={entry}
                index={index}
                appearanceKey={stableAppearanceKey}
                isFailedRun={isolation.isFailedRun}
                isTerminalAssistantMessage={isolation.isTerminalAssistantMessage}
                compactionLabelTitle={isolation.compactionLabelTitle}
                compactionLabelCompacting={isolation.compactionLabelCompacting}
                render={() => {
                  renderCounts.set(entry.id, (renderCounts.get(entry.id) ?? 0) + 1);
                  return (
                    <span data-row={entry.id}>
                      {entry.type === "message" ? entry.message.text : entry.id}
                    </span>
                  );
                }}
              />
            );
          })}
        </div>
      );
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      const feedDelta1 = [...historicalFeed, makeStreamingRow("Hello")];
      await act(async () => root.render(<Harness feed={feedDelta1} />));

      expect(renderCounts.get(historicalFeed[0]!.id)).toBe(1);
      expect(renderCounts.get(historicalFeed[1]!.id)).toBe(1);
      expect(renderCounts.get(historicalFeed[2]!.id)).toBe(1);
      expect(renderCounts.get("a2")).toBe(1);

      // Deliver 3 consecutive streaming deltas on the active row; each pass allocates fresh
      // `feed`, `failedRunIds`, `terminalAssistantMessageIds`, and `compactionLabelsByEntryId`.
      for (const chunk of ["Hello world", "Hello world from", "Hello world from GOAT 2"]) {
        const nextFeed = [...historicalFeed, makeStreamingRow(chunk)];
        await act(async () => root.render(<Harness feed={nextFeed} />));
      }

      // Historical rows MUST remain at 1 render; only the actively streaming row re-rendered.
      expect(renderCounts.get(historicalFeed[0]!.id)).toBe(1);
      expect(renderCounts.get(historicalFeed[1]!.id)).toBe(1);
      expect(renderCounts.get(historicalFeed[2]!.id)).toBe(1);
      expect(renderCounts.get("a2")).toBe(4);
      expect(container.querySelector('[data-row="a2"]')?.textContent).toBe(
        "Hello world from GOAT 2",
      );
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("isolates unsettledTurnId, copiedRowId, dispatchingMessageId, and expandedWorkRows per row", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

    const feed = buildThreadFeed([
      projected(
        {
          ...userMessage("2026-06-20T00:00:01.000Z"),
          id: TurnItemId.make("u-iso-1"),
          runId: RunId.make("run-iso-1"),
          messageId: MessageId.make("m-iso-u1"),
          text: "First prompt",
        },
        0,
      ),
      projected(
        {
          ...assistantMessage("2026-06-20T00:00:02.000Z"),
          id: TurnItemId.make("a-iso-1"),
          runId: RunId.make("run-iso-1"),
          messageId: MessageId.make("m-iso-a1"),
          text: "First answer",
        },
        1,
      ),
      projected(
        {
          ...assistantMessage("2026-06-20T00:00:03.000Z"),
          id: TurnItemId.make("a-iso-2"),
          runId: RunId.make("run-iso-2"),
          messageId: MessageId.make("m-iso-a2"),
          text: "Second answer",
        },
        2,
      ),
    ]);
    const renderCounts = new Map<string, number>();
    const appearanceKey = { theme: "dark" };
    const latestRun: ThreadFeedLatestRun = {
      runId: RunId.make("run-iso-2"),
      status: "completed",
      startedAt: "2026-06-20T00:00:03.000Z",
      completedAt: "2026-06-20T00:00:04.000Z",
    };

    function Harness(props: {
      readonly unsettledTurnId: RunId | null;
      readonly copiedRowId: string | null;
      readonly dispatchingMessageId: MessageId | null;
      readonly canEditPending?: boolean;
      readonly expandedWorkRows: Record<string, boolean>;
    }) {
      const failedRunIds = failedFeedRunIds(feed, latestRun);
      const terminalAssistantMessageIds = computeTerminalAssistantMessageIds(feed);
      const compactionLabelsByEntryId = threadFeedCompactionLabels(feed);
      return (
        <div>
          {feed.map((entry, index) => {
            const isolation = deriveIsolatedFeedRowProps(entry, {
              failedRunIds,
              terminalAssistantMessageIds,
              compactionLabelsByEntryId,
              unsettledTurnId: props.unsettledTurnId,
              copiedRowId: props.copiedRowId,
              dispatchingMessageId: props.dispatchingMessageId,
              canEditPending: props.canEditPending,
              expandedWorkRows: props.expandedWorkRows,
            });
            return (
              <IsolatedFeedEntry
                key={entry.id}
                entry={entry}
                index={index}
                appearanceKey={appearanceKey}
                {...isolation}
                render={() => {
                  renderCounts.set(entry.id, (renderCounts.get(entry.id) ?? 0) + 1);
                  return <span>{entry.id}</span>;
                }}
              />
            );
          })}
        </div>
      );
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(
          <Harness
            unsettledTurnId={null}
            copiedRowId={null}
            dispatchingMessageId={null}
            canEditPending={true}
            expandedWorkRows={{}}
          />,
        ),
      );
      expect(renderCounts.get(feed[0]!.id)).toBe(1);
      expect(renderCounts.get(feed[1]!.id)).toBe(1);
      expect(renderCounts.get(feed[2]!.id)).toBe(1);

      // Flipping unsettledTurnId to run-iso-2 and toggling canEditPending re-renders ONLY feed[2] (run-iso-2), not historical non-pending rows.
      await act(async () =>
        root.render(
          <Harness
            unsettledTurnId={RunId.make("run-iso-2")}
            copiedRowId="other-work-row"
            dispatchingMessageId={MessageId.make("other-pending")}
            canEditPending={false}
            expandedWorkRows={{ "message:other": true }}
          />,
        ),
      );
      expect(renderCounts.get(feed[0]!.id)).toBe(1);
      expect(renderCounts.get(feed[1]!.id)).toBe(1);
      expect(renderCounts.get(feed[2]!.id)).toBe(2);

      // Expanding feed[0] re-renders ONLY feed[0].
      await act(async () =>
        root.render(
          <Harness
            unsettledTurnId={RunId.make("run-iso-2")}
            copiedRowId={null}
            dispatchingMessageId={null}
            canEditPending={true}
            expandedWorkRows={{ "message:m-iso-u1": true }}
          />,
        ),
      );
      expect(renderCounts.get(feed[0]!.id)).toBe(2);
      expect(renderCounts.get(feed[1]!.id)).toBe(1);
      expect(renderCounts.get(feed[2]!.id)).toBe(2);
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("includes expandedWorkRows[entry.id] in rowExpandedKey even when an activity-group id differs from its activities", () => {
    const syntheticActivityGroup = {
      type: "activity-group",
      id: "group-anchor-id",
      runId: RunId.make("run-group-1"),
      activities: [
        {
          id: "activity-child-1",
          kind: "command",
          summary: "Ran command",
          createdAt: "2026-06-20T00:00:05.000Z",
          tone: "tool",
        },
      ],
    } as unknown as ThreadFeedEntry;

    const baseLookups = {
      failedRunIds: new Set<RunId>(),
      terminalAssistantMessageIds: new Set<string>(),
      compactionLabelsByEntryId: new Map(),
    };

    const collapsed = deriveIsolatedFeedRowProps(syntheticActivityGroup, {
      ...baseLookups,
      expandedWorkRows: {},
    });
    const groupExpanded = deriveIsolatedFeedRowProps(syntheticActivityGroup, {
      ...baseLookups,
      expandedWorkRows: { "group-anchor-id": true },
    });
    const childExpanded = deriveIsolatedFeedRowProps(syntheticActivityGroup, {
      ...baseLookups,
      expandedWorkRows: { "activity-child-1": true },
    });

    expect(collapsed.rowExpandedKey).toBe("");
    expect(groupExpanded.rowExpandedKey).not.toBe(collapsed.rowExpandedKey);
    expect(childExpanded.rowExpandedKey).not.toBe(collapsed.rowExpandedKey);
    expect(groupExpanded.rowExpandedKey).not.toBe(childExpanded.rowExpandedKey);
  });

  it("joins all visible assistant segments in a multi-segment turn for Mobile Copy button while excluding folded entries", () => {
    const runId = RunId.make("run-mobile-copy");
    const visibleFeed = buildThreadFeed([
      projected(
        {
          ...assistantMessage("2026-06-20T00:00:01.000Z"),
          id: TurnItemId.make("m-seg-1"),
          messageId: MessageId.make("m-seg-1"),
          runId,
          text: "Initial analysis before tools.",
        },
        0,
      ),
      projected(
        {
          ...assistantMessage("2026-06-20T00:00:03.000Z"),
          id: TurnItemId.make("m-seg-2"),
          messageId: MessageId.make("m-seg-2"),
          runId,
          text: "Final summary after tools.",
        },
        1,
      ),
    ]);
    const terminalIds = computeTerminalAssistantMessageIds(visibleFeed);
    const map = deriveMobileTurnCopyTextByTerminalId(visibleFeed, terminalIds);
    expect(map.get("m-seg-2")).toBe("Initial analysis before tools.\n\nFinal summary after tools.");

    // Single visible segment (e.g. earlier segment folded out of presentedFeed) stays undefined so fallback uses renderedText
    const foldedMap = deriveMobileTurnCopyTextByTerminalId([visibleFeed[1]!], terminalIds);
    expect(foldedMap.get("m-seg-2")).toBeUndefined();
  });
});

it("leaves 110 completed user and Markdown pairs alone during live text updates", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const history = buildThreadFeed(Array.from({ length: 110 }, (_, i) => {
    const runId = RunId.make("history-" + i);
    return [userMessage(), assistantMessage()].map((raw, j) => {
      const id = "msg-" + i + "-" + j;
      return projected({ ...raw, id: TurnItemId.make(id), messageId: MessageId.make(id), runId,
        text: "History **" + id + "**" }, 2 * i + j);
    });
  }).flat());
  const root = createRoot(document.createElement("div"));
  const commits = vi.fn();
  const appearanceKey = {};
  const shared = {
    markdownStyles: { nativeTextStyle: {} as never },
    linkHandlers: { onLinkPress: () => {}, fileContextMenu: () => undefined, onFileContextMenuAction: () => {} },
    renderImage: () => null,
  };
  const draw = (text: string) => act(async () => {
    const feed = [...history, ...buildThreadFeed([projected({ ...assistantMessage(), streaming: true, text }, 220)])];
    const lookups = {
      failedRunIds: new Set<RunId>(), terminalAssistantMessageIds: computeTerminalAssistantMessageIds(feed),
      compactionLabelsByEntryId: new Map(),
    };
    root.render(<>{feed.map((entry, index) => (
      <IsolatedFeedEntry key={entry.id} entry={entry} index={index} appearanceKey={appearanceKey}
        {...deriveIsolatedFeedRowProps(entry, lookups)} render={() => entry.type !== "message" ? null : (
          <Profiler id={index === history.length ? "tail" : entry.message.role} onRender={commits}>
            {entry.message.role === "user"
              ? <UserMessageContent {...shared} text={entry.message.text} environmentId={EnvironmentId.make("env")} reviewCommentColors={{} as never} />
              : <AssistantMarkdownBlocks {...shared} markdown={entry.message.text} iconSubtleColor="currentColor" />}
          </Profiler>
        )} />
    ))}</>);
  });
  try {
    await draw("initial");
    for (const role of ["user", "assistant"]) {
      expect(commits.mock.calls.filter(([id]) => id === role)).toHaveLength(110);
    }
    commits.mockClear();
    for (let i = 1; i <= 15; i++) await draw("x".repeat(i));
    expect(commits.mock.calls.map(([id]) => id)).toEqual(Array(15).fill("tail"));
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
