// Opening a thread whose rows are already on the phone (NAV-04): the feed stays hidden only until
// its list stops moving, not behind the 500/650 ms reveal fallbacks. A list that fills in while
// shown (an uncached load) keeps those fallbacks, and so does a cached list still settling.
import { MessageId, RunId } from "@goat2/contracts";
import { createRef, type ReactNode } from "react";
import { act } from "react";
import type { SharedValue } from "react-native-reanimated";
import type { LegendListRef } from "@legendapp/list/react-native";
import { afterEach, beforeEach, it, vi } from "vite-plus/test";
import { expect } from "vite-plus/test";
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
  HeaderHeightContext: (await import("react")).createContext(88),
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

const list = vi.hoisted(() => ({
  geometry: { contentLength: 2_400, scrollLength: 600, scroll: 1_760 },
  /** Grows the content by this much on every animation frame, like rows still being measured. */
  driftPerFrame: 0,
  /** The offset the native scroll view reports after load; null when it has not moved yet. */
  nativeScroll: null as number | null,
  load: null as null | (() => void),
}));

vi.mock("@legendapp/list/keyboard", async () => {
  const React = await import("react");
  type Props = {
    contentInsetStartAdjustment?: number;
    data: Array<{ id: string }>;
    style?: { opacity?: number };
    onLoad?: () => void;
    onScroll?: (event: { nativeEvent: { contentOffset: { y: number } } }) => void;
    ref?: (list: unknown) => void;
  };
  function KeyboardAwareLegendList(props: Props) {
    const handle = {
      getState: () => ({ ...list.geometry, isAtEnd: false, data: props.data }),
      reportContentInset: () => {},
      scrollToEnd: () => Promise.resolve(),
      scrollToIndex: () => Promise.resolve(),
    };
    React.useLayoutEffect(() => {
      props.ref?.(handle);
      list.load = () => {
        props.onLoad?.();
        if (list.nativeScroll !== null) {
          props.onScroll?.({ nativeEvent: { contentOffset: { y: list.nativeScroll } } });
        }
      };
      return () => props.ref?.(null);
    });
    return (
      <div
        data-feed-list
        data-inset={props.contentInsetStartAdjustment}
        data-hidden={props.style?.opacity === 0 ? "true" : "false"}
      />
    );
  }
  return { KeyboardAwareLegendList };
});
vi.mock("@legendapp/list/react-native", () => ({ useViewabilityAmount: () => {} }));
import { ThreadFeed, type ThreadFeedProps } from "./ThreadFeed";

const shared = <T,>(value: T) => ({ value, get: () => value }) as SharedValue<T>;
const at = (n: number) => new Date(Date.parse("2026-12-05T00:00:00.000Z") + n * 1000).toISOString();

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

function setup(initial: Partial<ThreadFeedProps>) {
  const h = createNativeMemoryHarness();
  const props: ThreadFeedProps = {
    environmentId: nativeEnv,
    threadId,
    threadTitle: "Thread",
    detailRef: null,
    feed: thread(20),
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
    ...initial,
  };
  const view = renderNative(h, <ThreadFeed {...props} />);
  return {
    view,
    show: (next: Partial<ThreadFeedProps>) => {
      Object.assign(props, next);
      return view.rerender(<ThreadFeed {...props} />);
    },
    load: () => act(async () => list.load?.()),
    /** Advances fake time one 16 ms frame at a time, growing the content by driftPerFrame each frame. */
    advance: (ms: number) =>
      act(async () => {
        for (let elapsed = 0; elapsed < ms; elapsed += 16) {
          list.geometry = {
            ...list.geometry,
            contentLength: list.geometry.contentLength + list.driftPerFrame,
          };
          await vi.advanceTimersByTimeAsync(16);
        }
      }),
    hidden: () =>
      view.container.querySelector("[data-feed-list]")?.getAttribute("data-hidden") === "true",
    dispose: async () => {
      await view.unmount();
      h.dispose();
    },
  };
}

beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "cancelAnimationFrame"],
  });
  // 40 pt short of the end: the landing check alone would not reveal it.
  list.geometry = { contentLength: 2_400, scrollLength: 600, scroll: 1_760 };
  list.nativeScroll = 1_760;
  list.driftPerFrame = 0;
  list.load = null;
});
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

it("uses the remaining glass overlap for short RN threads, including zero below a strip", async () => {
  const t = setup({ feed: thread(1), usesAutomaticContentInsets: true });
  const inset = () => t.view.container.querySelector("[data-feed-list]")?.getAttribute("data-inset");
  try {
    await t.view.render();
    expect(inset()).toBe("88");
    await t.show({ contentTopInset: 0 });
    expect(inset()).toBe("0");
    await t.show({ contentTopInset: 118, feed: thread(2) });
    expect(inset()).toBe("118");
  } finally {
    await t.dispose();
  }
});

it("shows a thread opened from cached rows once its list holds still, without the 500 ms veil", async () => {
  const t = setup({});
  try {
    await t.view.render();
    await t.load();
    expect(t.hidden()).toBe(true);
    await t.advance(100);
    expect(t.hidden()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("keeps cached rows hidden while the list is still moving, until the 500 ms fallback", async () => {
  const t = setup({});
  try {
    await t.view.render();
    list.driftPerFrame = 24;
    await t.load();
    await t.advance(400);
    expect(t.hidden()).toBe(true);
    await t.advance(120);
    expect(t.hidden()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("keeps an uncached load on the timed fallback even when its list holds still", async () => {
  const t = setup({ feed: [], contentPresentation: { kind: "loading" as const } });
  try {
    await t.view.render();
    await t.show({ feed: thread(20), contentPresentation: { kind: "ready" as const } });
    await t.load();
    await t.advance(400);
    expect(t.hidden()).toBe(true);
    await t.advance(120);
    expect(t.hidden()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("keeps cached rows hidden until the native list confirms LegendList's offset", async () => {
  const t = setup({});
  try {
    await t.view.render();
    // LegendList's offset is written before the native list moves; no scroll event arrives.
    list.nativeScroll = null;
    await t.load();
    await t.advance(400);
    expect(t.hidden()).toBe(true);
    await t.advance(120);
    expect(t.hidden()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("keeps a cached list that emptied and filled again on the timed fallback", async () => {
  const t = setup({});
  try {
    await t.view.render();
    await t.show({ feed: [], contentPresentation: { kind: "loading" as const } });
    await t.show({ feed: thread(20), contentPresentation: { kind: "ready" as const } });
    await t.load();
    await t.advance(400);
    expect(t.hidden()).toBe(true);
    await t.advance(120);
    expect(t.hidden()).toBe(false);
  } finally {
    await t.dispose();
  }
});

it("still shows a cached thread at once when it lands at its end on load", async () => {
  const t = setup({});
  try {
    list.geometry = { contentLength: 2_400, scrollLength: 600, scroll: 1_800 };
    await t.view.render();
    await t.load();
    expect(t.hidden()).toBe(false);
  } finally {
    await t.dispose();
  }
});
