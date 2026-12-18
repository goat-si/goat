// @vitest-environment jsdom
import { act, createRef, type ComponentProps, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";
import { ThreadFeedNativeAdapter, nativeLandingIndex } from "./ThreadFeedNativeAdapter";

const state = vi.hoisted(() => ({
  linked: true,
  accepted: null as null | ((rows: { id: string }[]) => void),
  measure: null as null | ((event: unknown) => void),
  props: {} as Record<string, unknown>,
  prepare: vi.fn(async () => ({ rowId: "old", top: 32 })),
  rows: [{ id: "old", kind: "assistant" }],
  blocker: null as string | null,
}));
vi.mock("expo", () => ({ requireOptionalNativeModule: () => ({ historyRevision: state.linked ? 1 : undefined }) }));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Keyboard: { addListener: () => ({ remove: () => undefined }) },
  View: ({ children, onLayout, style }: { children: ReactNode; onLayout?: (event: unknown) => void; style?: { position: string } }) => {
    if (style?.position === "absolute" && onLayout) state.measure = onLayout;
    return <div>{children}</div>;
  },
}));
vi.mock("@react-navigation/elements", async () => ({ HeaderHeightContext: (await import("react")).createContext(77) }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({}) }));
vi.mock("react-native-safe-area-context", () => ({ useSafeAreaInsets: () => ({ top: 0, bottom: 0 }) }));
vi.mock("uniwind", () => ({ useResolveClassNames: () => ({ color: "" }) }));
vi.mock("@goat2/client", () => ({ decodeRemoteMachineThreadId: () => null }));
vi.mock("../../../modules/goat-thread-feed", async () => {
  const { useImperativeHandle } = await import("react");
  return {
    GoatThreadFeedView: (props: Record<string, unknown>) => {
      state.props = props;
      useImperativeHandle(props.ref as React.Ref<unknown>, () => ({
        prepareForHistory: state.prepare,
        applyRowBatch: async () => ({ accepted: true, revision: 1 }),
      }));
      return <div>Native feed</div>;
    },
    feedTypographyFromMarkdownSizes: () => ({}),
    threadFeedThemeFromVariables: () => ({ ok: true, theme: {} }),
  };
});
vi.mock("../../components/ui/NativePresentation", () => ({ PresentationSource: ({ children }: { children: ReactNode }) => children }));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
vi.mock("../../components/FilePreviewModal", () => ({ FilePreviewModal: () => null }));
vi.mock("../../components/VideoPreviewModal", () => ({ VideoPreviewModal: () => null }));
vi.mock("../../components/ui/statusLabels", () => ({}));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (key: string) => key }));
vi.mock("../../lib/appearancePreferences", () => ({ resolveMarkdownFontSizes: () => ({}) }));
vi.mock("../../lib/copyTextWithHaptic", () => ({}));
vi.mock("../../lib/layout", () => ({ deriveCenteredContentHorizontalPadding: () => 0 }));
vi.mock("../../lib/layoutMetrics", () => ({ IOS_NAV_BAR_HEIGHT: 44 }));
vi.mock("../../lib/mobileTheme", () => ({ themeColorToNativeColor: () => "" }));
vi.mock("../../lib/scopedEntities", () => ({}));
vi.mock("../../lib/threadActivity", () => ({ threadFeedRunIsUnsettled: () => false }));
vi.mock("../../lib/useUniwindTheme", () => ({ useUniwindTheme: () => ({}) }));
vi.mock("../../native/useOpenPullRequest", () => ({ useOpenPullRequest: () => null }));
vi.mock("../../state/entities", () => ({}));
vi.mock("../../state/threadOutboxConflicts", () => ({}));
vi.mock("../../state/threadOutboxUncertain", () => ({}));
vi.mock("../../state/threadOutboxWaitReasons", () => ({}));
vi.mock("../review/reviewModel", () => ({}));
vi.mock("../review/reviewState", () => ({}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({ useAppearancePreferences: () => ({ appearance: {} }) }));
vi.mock("./AssistantForkButton", () => ({}));
vi.mock("./AssistantReader", () => ({ AssistantReader: () => null }));
vi.mock("./pending-thread-feed", () => ({ appendGuestPendingMessages: () => [] }));
vi.mock("./pending-turn-feed", () => ({ createPendingTurnAppender: () => () => [] }));
vi.mock("./thread-feed/useThreadFeedMarkdown", () => ({ useThreadFeedMarkdown: () => ({}) }));
vi.mock("./thread-feed/useThreadFeedPresentation", () => ({ useThreadFeedPresentation: () => [] }));
vi.mock("./thread-feed/useThreadFeedRowLookups", () => ({ useThreadFeedRowLookups: () => ({}) }));
vi.mock("./ThreadGuestShareBar", () => ({ useThreadGuestShare: () => null }));
vi.mock("./thread-workflow-opening", () => ({ useWorkflowOpening: () => null }));
vi.mock("./useMessageTimeFormatter", () => ({ useMessageTimeFormatter: () => null }));
vi.mock("./useOpenLinkedThread", () => ({ useOpenLinkedThread: () => null }));
vi.mock("./ThreadFeedLoadEarlierControl", () => ({
  ThreadFeedLoadEarlierControl: ({ onLoadEarlier }: { onLoadEarlier: () => void }) => <button onClick={onLoadEarlier}>Earlier</button>,
}));
vi.mock("./threadFeedNativeRowMapper", () => ({
  createNativeFeedSender: ({ onAccepted }: { onAccepted: typeof state.accepted }) => {
    state.accepted = onAccepted;
    return { dispose: () => undefined, submit: () => undefined };
  },
  mapThreadFeedRows: () => state.rows,
  overlayLiveTexts: () => state.rows,
  nativeThreadFeedBlocker: () => state.blocker,
}));

it("keeps native paging mounted, unpins manual loads and hands the visible anchor to mixed history", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const element = document.createElement("div");
  const root = createRoot(element);
  const onFallback = vi.fn();
  const onLoadEarlier = vi.fn();
  const onRefresh = vi.fn();
  const listRef = createRef();
  let contentTopInset: number | undefined;
  const render = (history = true, loading = false, error: string | null = null) => act(async () => {
    const props = {
      listRef, onFallback, threadId: "t", contentTopInset, usesAutomaticContentInsets: true,
      contentPresentation: { kind: "ready" }, latestRun: null,
      historyControls: history ? { hasMoreHistory: true, cursor: "p", loading, error, onLoadEarlier } : undefined,
      pullRefresh: { refreshing: false, onRefresh },
    } as unknown as ComponentProps<typeof ThreadFeedNativeAdapter>;
    root.render(<ThreadFeedNativeAdapter {...props} />);
  });
  const emit = (action: string) => act(async () => {
    const callback = state.props.onHistoryEdge as (event: unknown) => void;
    callback({ nativeEvent: { rowId: "old", top: 32, atStart: true, action } });
  });
  try {
    await render();
    expect(onFallback).not.toHaveBeenCalled();
    expect(element.textContent).toContain("Native feed");
    await act(async () => {
      state.measure!({ nativeEvent: { layout: { height: 55 } } });
      state.accepted!(state.rows);
    });
    expect(state.props.contentInsetTop).toBe(132);
    // The automation strip can reserve all or part of the header after layout.
    contentTopInset = 0;
    await render();
    expect(state.props.contentInsetTop).toBe(55);
    contentTopInset = 24;
    await render();
    expect(state.props.contentInsetTop).toBe(79);
    contentTopInset = undefined;
    await render();
    expect(state.props.contentInsetTop).toBe(132);
    await emit("position");
    expect(onLoadEarlier).not.toHaveBeenCalled();
    await act(async () => element.querySelector("button")!.click());
    expect(state.prepare).toHaveBeenCalledOnce();
    expect(onLoadEarlier).toHaveBeenCalledOnce();
    await render(true, true);
    await emit("earlier");
    await render(true, false, "error");
    await emit("earlier");
    expect(onLoadEarlier).toHaveBeenCalledOnce();
    await render();
    await emit("earlier");
    expect(onLoadEarlier).toHaveBeenCalledTimes(2);
    await emit("refresh");
    expect(onRefresh).not.toHaveBeenCalled();
    state.rows = [{ id: "earlier", kind: "assistant" }, ...state.rows];
    await render(false);
    // UIKit clamps the old offset if the header disappears before the async prepend.
    expect(state.props.contentInsetTop).toBe(132);
    contentTopInset = 0;
    await render(false);
    expect(state.props.contentInsetTop).toBe(55);
    await act(async () => state.accepted!(state.rows));
    expect(state.props.contentInsetTop).toBe(0);
    contentTopInset = undefined;
    await render(false);
    expect(state.props.contentInsetTop).toBe(77);
    await emit("refresh");
    expect(onRefresh).toHaveBeenCalledOnce();
    state.blocker = "attachments";
    await render(false);
    expect(onFallback).toHaveBeenCalledWith("attachments", { rowId: "old", top: 32 });
    state.blocker = null;
    state.linked = false;
    await act(async () => root.render(null));
    await render();
    expect(onFallback).toHaveBeenLastCalledWith("history", undefined);
  } finally {
    state.rows = [{ id: "old", kind: "assistant" }];
    state.linked = true;
    await act(async () => root.unmount());
    state.blocker = null;
  }
});

it("lands on the RN parent for expanded native activity and checkpoint rows", () => {
  const rows = [
    { id: "older", type: "message" },
    { id: "group", type: "activity-group", activities: [{ id: "tool" }] },
    { id: "message", type: "message", checkpointSummary: { status: "ready" } },
  ] as unknown as Parameters<typeof nativeLandingIndex>[0];
  expect(nativeLandingIndex(rows, "tool")).toBe(1);
  expect(nativeLandingIndex(rows, "message:diff")).toBe(2);
  expect(nativeLandingIndex(rows, "message")).toBe(2);
  expect(nativeLandingIndex(rows, "gone")).toBe(-1);
});

it("does not trigger an extra render when onAccepted reports idsChanged=false", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const { Profiler } = await import("react");
  const element = document.createElement("div");
  const root = createRoot(element);
  const onFallback = vi.fn();
  const listRef = createRef();
  const commits = vi.fn();
  const props = {
    listRef,
    onFallback,
    threadId: "t-stream",
    contentPresentation: { kind: "ready" },
    latestRun: null,
  } as unknown as ComponentProps<typeof ThreadFeedNativeAdapter>;
  try {
    await act(async () => {
      root.render(
        <Profiler id="adapter" onRender={commits}>
          <ThreadFeedNativeAdapter {...props} />
        </Profiler>,
      );
    });
    // Initial structural accept sets heldIds.
    await act(async () => {
      (state.accepted as unknown as (rows: { id: string }[], idsChanged?: boolean) => void)(
        state.rows,
        true,
      );
    });
    commits.mockClear();
    // 10 streaming text-only accepts (idsChanged=false) must cause zero extra adapter commits.
    for (let i = 0; i < 10; i += 1) {
      await act(async () => {
        (state.accepted as unknown as (rows: { id: string }[], idsChanged?: boolean) => void)(
          state.rows,
          false,
        );
      });
    }
    expect(commits).not.toHaveBeenCalled();
    // An accepted reset/batch with identical row IDs (even if idsChanged is true or omitted) must also skip re-render.
    await act(async () => {
      (state.accepted as unknown as (rows: { id: string }[], idsChanged?: boolean) => void)(
        [...state.rows],
        true,
      );
    });
    expect(commits).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});
