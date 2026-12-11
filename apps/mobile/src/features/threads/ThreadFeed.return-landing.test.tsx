// Screen-level tests for coming back to a thread (owner 2026-12-05): a person reads a thread, leaves
// the app or the thread, comes back, and the thread resyncs. What they must see: the newest message at
// the bottom when something new arrived while they were away (also when the resync lands after they
// are back), and their place kept when they had scrolled up to read and nothing new arrived.
//
// The list below is a small scroll model of LegendList: a 600 pt viewport of 120 pt rows that renders
// only the rows on screen, measures rows within its 500 pt draw distance, follows the end on a data
// change only from within maintainScrollAtEndThreshold of it (a tenth of a viewport by default) and,
// while a sent message is anchored, only once every row below the anchor is measured
// (@legendapp/list 3.3.5 doMaintainScrollAtEnd / checkAtBottom).
import { MessageId, RunId } from "@goat2/contracts";
import { createRef, useState, type ReactNode } from "react";
import { act } from "react";
import type { SharedValue } from "react-native-reanimated";
import type { LegendListRef } from "@legendapp/list/react-native";
import { expect, it, vi } from "vite-plus/test";
import {
  createNativeMemoryHarness,
  renderNative,
  nativeEnv,
} from "../../testing/memoryNativeHarness";
import { buildThreadFeed } from "../../lib/threadActivity";
import { base, projected, threadId } from "../../lib/threadActivity.testkit";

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
  MessageImageGalleryScope: ({ children }: { children: ReactNode }) => <>{children}</>,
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
      appearance: { baseFontSize: 14 },
      themeAppearance: "light",
      themeVariables: getMobileThemeVariables("goat-code", "light"),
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
  WorktreeSetupSheet: ({ children, onClose }: { children: ReactNode; onClose: () => void }) => (
    <div role="dialog">
      {children}
      <button onClick={onClose}>Close setup details</button>
    </div>
  ),
}));

const fakeList = vi.hoisted(() => ({
  current: null as null | { readonly userScrollTo: (offset: number) => void },
}));

vi.mock("@legendapp/list/keyboard", async () => {
  const React = await import("react");
  const ROW = 120;
  const VIEWPORT = 600;
  const DRAW_DISTANCE = 500;
  type Row = { id: string };
  type Props = {
    data: Row[];
    keyExtractor: (row: Row) => string;
    renderItem: (info: { item: Row; index: number }) => ReactNode;
    anchoredEndSpace?: { anchorIndex: number };
    maintainScrollAtEnd?: false | { on?: { dataChange?: boolean; layout?: boolean } };
    maintainScrollAtEndThreshold?: number;
    onLoad?: () => void;
    onScroll?: (event: { nativeEvent: { contentOffset: { y: number } } }) => void;
    onScrollBeginDrag?: () => void;
    onMomentumScrollBegin?: () => void;
    onMomentumScrollEnd?: () => void;
    ref?: (list: unknown) => void;
  };
  function KeyboardAwareLegendList(props: Props) {
    const [, repaint] = React.useState(0);
    const model = React.useRef({
      scroll: 0,
      measured: new Set<string>(),
      within: true,
      mounted: false,
      signature: "",
      props,
    });
    model.current.props = props;
    const geometry = () => {
      const { data, anchoredEndSpace } = model.current.props;
      const below = anchoredEndSpace ? (data.length - anchoredEndSpace.anchorIndex) * ROW : 0;
      const endSpace = anchoredEndSpace ? Math.max(0, VIEWPORT - below) : 0;
      const content = data.length * ROW + endSpace;
      return { content, maxScroll: Math.max(0, content - VIEWPORT) };
    };
    const threshold = () => (model.current.props.maintainScrollAtEndThreshold ?? 0.1) * VIEWPORT;
    const measure = () => {
      const m = model.current;
      m.props.data.forEach((row, index) => {
        const top = index * ROW;
        if (top < m.scroll + VIEWPORT + DRAW_DISTANCE && top + ROW > m.scroll - DRAW_DISTANCE) {
          m.measured.add(m.props.keyExtractor(row));
        }
      });
    };
    const settleFlags = () => {
      const m = model.current;
      m.within = geometry().content - m.scroll - VIEWPORT <= threshold();
    };
    const scrollTo = (offset: number) => {
      const m = model.current;
      m.scroll = Math.min(Math.max(0, offset), geometry().maxScroll);
      measure();
      settleFlags();
      m.props.onScroll?.({ nativeEvent: { contentOffset: { y: m.scroll } } });
      repaint((n) => n + 1);
    };
    const anchorWaits = () => {
      const m = model.current;
      const anchor = m.props.anchoredEndSpace;
      if (!anchor) return false;
      return m.props.data
        .slice(anchor.anchorIndex)
        .some((row) => !m.measured.has(m.props.keyExtractor(row)));
    };
    React.useLayoutEffect(() => {
      const m = model.current;
      const signature = [
        m.props.data.map((row) => m.props.keyExtractor(row)).join(","),
        m.props.anchoredEndSpace?.anchorIndex ?? "none",
        m.props.maintainScrollAtEndThreshold ?? "default",
      ].join("|");
      if (!m.mounted) {
        m.mounted = true;
        m.signature = signature;
        scrollTo(geometry().maxScroll);
        m.props.onLoad?.();
        return;
      }
      if (signature === m.signature) return;
      m.signature = signature;
      const follows =
        !!m.props.maintainScrollAtEnd &&
        (m.within || threshold() === Number.POSITIVE_INFINITY);
      measure();
      if (follows && !anchorWaits()) scrollTo(geometry().maxScroll);
      else scrollTo(m.scroll);
    });
    const handle = {
      getState: () => {
        const m = model.current;
        const { content } = geometry();
        const keys = m.props.data.map((row) => m.props.keyExtractor(row));
        return {
          contentLength: content,
          scrollLength: VIEWPORT,
          scroll: m.scroll,
          isAtEnd: content - m.scroll - VIEWPORT <= 1,
          isWithinMaintainScrollAtEndThreshold: m.within,
          data: m.props.data,
          indexByKey: (key: string) => {
            const index = keys.indexOf(key);
            return index < 0 ? undefined : index;
          },
          positionAtIndex: (index: number) => index * ROW,
          sizes: new Map(keys.map((key) => [key, ROW])),
          elementAtIndex: () => null,
        };
      },
      scrollToEnd: () => {
        scrollTo(geometry().maxScroll);
        return Promise.resolve();
      },
      scrollToIndex: (target: { index: number }) => {
        scrollTo(target.index * ROW);
        return Promise.resolve();
      },
      reportContentInset: () => {},
    };
    React.useLayoutEffect(() => {
      props.ref?.(handle);
      fakeList.current = {
        userScrollTo: (offset: number) => {
          const m = model.current;
          m.props.onScrollBeginDrag?.();
          scrollTo(offset);
          m.props.onMomentumScrollBegin?.();
          m.props.onMomentumScrollEnd?.();
        },
      };
      return () => props.ref?.(null);
    });
    const m = model.current;
    return (
      <div>
        {props.data.map((item, index) => {
          const top = index * ROW;
          const onScreen = top < m.scroll + VIEWPORT && top + ROW > m.scroll;
          return onScreen ? (
            <div
              key={props.keyExtractor(item)}
              data-rowid={props.keyExtractor(item)}
              data-text={(item as { message?: { text?: string } }).message?.text ?? ""}
            >
              {props.renderItem({ item, index })}
            </div>
          ) : null;
        })}
      </div>
    );
  }
  return { KeyboardAwareLegendList };
});
vi.mock("@legendapp/list/react-native", () => ({ useViewabilityAmount: () => {} }));
import { ThreadFeed, type ThreadFeedProps } from "./ThreadFeed";

const shared = <T,>(value: T) => ({ value, get: () => value }) as SharedValue<T>;
const at = (n: number) => new Date(Date.parse("2026-12-05T00:00:00.000Z") + n * 1000).toISOString();

/** A thread of n plain user messages, one per row ("Message 1" .. "Message n"). */
function thread(n: number) {
  return buildThreadFeed(
    Array.from({ length: n }, (_, index) =>
      projected(
        {
          ...base(`item-${index + 1}`, at(index + 1), index),
          runId: RunId.make(`run-${index + 1}`),
          type: "user_message" as const,
          messageId: MessageId.make(`message-${index + 1}`),
          createdBy: "user" as const,
          creationSource: "mobile" as const,
          inputIntent: "turn_start" as const,
          text: `Message ${index + 1}`,
          attachments: [],
        },
        index,
      ),
    ),
  );
}

function Screen(props: ThreadFeedProps) {
  const [following, setFollowing] = useState(true);
  return (
    <>
      <ThreadFeed {...props} onEndFollowEnabledChange={setFollowing} />
      {/* ThreadDetailScreen's rule: the Scroll to end chip shows while the feed is not following. */}
      {following ? null : <button aria-label="Scroll to end" />}
    </>
  );
}

function setup(rows: number, extra: Partial<ThreadFeedProps> = {}) {
  const h = createNativeMemoryHarness();
  const props: ThreadFeedProps = {
    environmentId: nativeEnv,
    threadId,
    threadTitle: "Thread",
    detailRef: null,
    feed: thread(rows),
    queuedMessages: [],
    dispatchingMessageId: null,
    onEditPendingMessage: null,
    contentPresentation: { kind: "ready" as const },
    agentLabel: "Agent",
    latestRun: null,
    activeWorkStartedAt: null,
    listRef: createRef<LegendListRef>(),
    freeze: shared(false),
    anchorMessageId: null,
    contentInsetEndAdjustment: shared(0),
    keyboardOffset: 0,
    ...extra,
  };
  const view = renderNative(h, <Screen {...props} />);
  const frames = () => act(() => new Promise<void>((resolve) => setTimeout(resolve, 50)));
  return {
    h,
    view,
    props,
    frames,
    show: async (next: Partial<ThreadFeedProps>) => {
      Object.assign(props, next);
      await view.rerender(<Screen {...props} />);
      await frames();
    },
    /** The messages on screen, top to bottom. */
    onScreen: () =>
      [...view.container.querySelectorAll("[data-text]")].map((row) =>
        row.getAttribute("data-text"),
      ),
    chipShown: () => view.container.querySelector('button[aria-label="Scroll to end"]') !== null,
    dispose: async () => {
      await view.unmount();
      h.dispose();
    },
  };
}

const userScrollTo = (offset: number) =>
  act(async () => {
    fakeList.current?.userScrollTo(offset);
  });

it("lands at the newest message when the reply arrived in one resync batch while the app was in the background", async () => {
  // The person started a task from the phone: its first message is anchored at the top while the
  // agent works (ThreadDetailScreen resolveThreadFeedSubmissionAnchor). Then they left the app.
  const t = setup(1);
  try {
    await t.view.render();
    await t.show({ anchorMessageId: MessageId.make(String(t.props.feed[0]!.id)) });
    expect(t.onScreen()).toEqual(["Message 1"]);
    await act(async () => t.h.appState("background"));
    await act(async () => t.h.appState("active"));
    // The socket reconnects after the return; the resync delivers everything at once.
    await t.show({ catchingUp: true });
    await t.show({ feed: thread(30), catchingUp: false });
    expect(t.onScreen()).toContain("Message 30");
    expect(t.onScreen()).not.toContain("Message 1");
    expect(t.chipShown()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("lands at the newest message when new messages arrived while the person read history in another screen", async () => {
  const t = setup(10);
  try {
    await t.view.render();
    await userScrollTo(0);
    expect(t.onScreen()).toContain("Message 1");
    expect(t.chipShown()).toBe(true);
    await act(async () => t.h.blur());
    await t.show({ feed: thread(14) });
    await act(async () => t.h.refocus());
    await t.frames();
    expect(t.onScreen()).toContain("Message 14");
    expect(t.onScreen()).not.toContain("Message 1");
    expect(t.chipShown()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("keeps the reading place when nothing new arrived while the app was in the background", async () => {
  const t = setup(10);
  try {
    await t.view.render();
    await userScrollTo(240);
    const before = t.onScreen();
    expect(before).toContain("Message 3");
    await act(async () => t.h.appState("background"));
    await act(async () => t.h.appState("active"));
    await t.show({ catchingUp: true });
    await t.show({ catchingUp: false });
    expect(t.onScreen()).toEqual(before);
    expect(t.chipShown()).toBe(true);
    // Once the return has settled, a message that streams in later leaves the reader where they are.
    await act(() => new Promise<void>((resolve) => setTimeout(resolve, 1_600)));
    await t.show({ feed: thread(11) });
    expect(t.onScreen()).toEqual(before);
    expect(t.chipShown()).toBe(true);
  } finally {
    await t.dispose();
  }
});

it("shows the newest message when a reopened thread's resync appends to its cached rows", async () => {
  // Leaving the thread for the list unmounts it; opening it again starts from the cached rows.
  const t = setup(10, { catchingUp: true });
  try {
    await t.view.render();
    expect(t.onScreen()).toContain("Message 10");
    await t.show({ feed: thread(30), catchingUp: false });
    expect(t.onScreen()).toContain("Message 30");
    expect(t.chipShown()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("keeps a person's own scroll during the return window", async () => {
  const t = setup(10, { catchingUp: true });
  try {
    await t.view.render();
    await userScrollTo(0);
    await t.show({ feed: thread(20), catchingUp: false });
    expect(t.onScreen()).toContain("Message 1");
    expect(t.onScreen()).not.toContain("Message 20");
    expect(t.chipShown()).toBe(true);
  } finally {
    await t.dispose();
  }
});

