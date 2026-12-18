// @vitest-environment jsdom
import { RegistryContext } from "@effect/atom-react";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

import { makeThreadShellFixture } from "../../test-fixtures";

const mocks = vi.hoisted(() => {
  const secondListeners = new Set<() => void>();
  const minuteListeners = new Set<() => void>();
  const viewabilityCallbacks = new Set<(token: { readonly isViewable: boolean }) => void>();
  return {
    nowMs: Date.parse("2026-12-18T12:01:10.000Z"),
    minuteIso: "2026-12-18T12:01",
    secondListeners,
    minuteListeners,
    viewabilityCallbacks,
    emitSecond(nextMs: number) {
      this.nowMs = nextMs;
      for (const listener of secondListeners) listener();
    },
    emitMinute(nextMinuteIso: string) {
      this.minuteIso = nextMinuteIso;
      for (const listener of minuteListeners) listener();
    },
    emitViewable(isViewable: boolean) {
      for (const callback of viewabilityCallbacks) callback({ isViewable });
    },
  };
});

vi.mock("@goat2/client/clock", () => ({
  toServerClock: (_envId: unknown, ms: number) => ms,
  secondTick: {
    subscribe: (listener: () => void) => {
      mocks.secondListeners.add(listener);
      return () => {
        mocks.secondListeners.delete(listener);
      };
    },
    getSnapshot: () => mocks.nowMs,
  },
  minuteTick: {
    subscribe: (listener: () => void) => {
      mocks.minuteListeners.add(listener);
      return () => {
        mocks.minuteListeners.delete(listener);
      };
    },
    getSnapshot: () => mocks.minuteIso,
  },
}));

vi.mock("@legendapp/list/react-native", () => ({
  useViewability: (callback: (token: { readonly isViewable: boolean }) => void) => {
    mocks.viewabilityCallbacks.add(callback);
  },
}));

vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
}));

vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
}));

vi.mock("../../state/foreground-resume-coordinator", () => ({
  foregroundResumeCoordinator: {
    isBackgroundRenderPaused: () => false,
    subscribeBackground: () => () => {},
    subscribeResume: () => () => {},
  },
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (obj: Record<string, unknown>) => obj.ios ?? obj.default },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Text: (props: { children?: ReactNode }) => <span>{props.children}</span>,
  Pressable: (props: { children?: ReactNode }) => <button type="button">{props.children}</button>,
  useWindowDimensions: () => ({ width: 390, height: 844, fontScale: 1 }),
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: (props: { animating?: boolean }) => (
    <span data-testid="working-spinner" data-animating={String(props.animating ?? true)} />
  ),
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: () => <span />,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode }) => <span>{props.children}</span>,
}));

vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: { children?: ReactNode }) => <>{props.children}</>,
}));

vi.mock("../../components/ui/RowPressable", () => ({
  RowPressable: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));

vi.mock("../../components/ui/Dialog", () => ({ alert: vi.fn() }));
vi.mock("../../components/ProjectFavicon", () => ({ ProjectFavicon: () => null }));
vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: () => null,
  ProviderInstanceIcon: () => null,
}));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({
  EnvironmentMachineSymbol: () => null,
}));
vi.mock("./CustomSnoozeSheet", () => ({ CustomSnoozeSheet: () => null }));
vi.mock("../home/thread-swipe-actions", () => ({
  ThreadSwipeable: (props: { children: (close: () => void) => ReactNode }) => (
    <>{props.children(() => {})}</>
  ),
}));
vi.mock("../home/swipe-row-activation", () => ({
  useSwipeRowDormant: () => false,
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({
    "--color-card": "#111111",
    "--color-screen": "#111111",
    "--color-drawer": "#111111",
    "--color-thread-selected": "#222222",
    "--color-border": "#333333",
  }),
}));
vi.mock("../../lib/clock", () => ({
  useNowAfter: () => mocks.nowMs,
  minuteTickToEpochMs: (minute: string) => Date.parse(`${minute}:00.000Z`),
}));
vi.mock("../../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: vi.fn() }));
vi.mock("../../lib/copyThreadReference", () => ({ copyThreadShell: vi.fn() }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string) => source,
}));
vi.mock("../../state/session", () => ({
  useEnvironmentScope: () => true,
  useEnvironmentScopeDenied: () => false,
}));
vi.mock("../../state/use-thread-pr", () => ({ useThreadPr: () => null }));
vi.mock("../../state/threadOutboxWaitReasons", () => ({
  useQueuedMessageWaitReason: () => null,
}));
vi.mock("../../state/threadOutboxRetryRequests", () => ({
  retryQueuedMessage: vi.fn(),
  UPLOAD_RETRY_EXHAUSTED_REASON: "upload_retry_exhausted",
}));
vi.mock("../../state/thread-order", async () => {
  const { Atom } = await import("effect/reactivity");
  return { threadArrangementOpenAtom: Atom.make(false).pipe(Atom.keepAlive) };
});
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: { set: vi.fn(), get: vi.fn() },
}));
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  return {
    threadEnvironment: {
      pendingSyncAtom: () => Atom.make(new Set<string>() as ReadonlySet<string>).pipe(Atom.keepAlive),
      visit: { _tag: "visit" },
      interruptTurn: { _tag: "interruptTurn" },
    },
  };
});
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(async () => ({ _tag: "Success", value: {} })),
}));
vi.mock("./useForkThread", () => ({
  useThreadRowFork: () => ({ menuActions: [], handleMenuEvent: () => false }),
}));
vi.mock("./use-pending-draft-branch", () => ({ usePendingDraftBranch: () => null }));
vi.mock("./turnThreadIntoProject", () => ({
  canTurnThreadIntoProject: () => false,
  turnThreadIntoProject: vi.fn(),
}));
vi.mock("uniwind", () => ({ withUniwind: <T,>(c: T) => c }));
vi.mock("expo", () => ({
  requireNativeModule: () => ({}),
  requireOptionalNativeModule: () => null,
  requireNativeView: () => () => null,
}));

const { ThreadListPaneVisibleContext, ThreadListV2Duration } = await import(
  "./thread-list-pane-clock"
);
const { ThreadListV2Nested } = await import("./thread-list-v2-group-rows");
const { ThreadListV2WorkingSpinner } = await import("./thread-list-v2-row-meta");
const { ThreadListV2Row } = await import("./thread-list-v2-items");

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("OPT-19: visible-rows-only relative time & running indicator ticks for expanded launch child rows", () => {
  beforeEach(() => {
    mocks.nowMs = Date.parse("2026-12-18T12:01:10.000Z");
    mocks.minuteIso = "2026-12-18T12:01";
    mocks.secondListeners.clear();
    mocks.minuteListeners.clear();
    mocks.viewabilityCallbacks.clear();
  });

  it("performs zero 1Hz duration ticks and pauses the running spinner while an expanded child row is offscreen", () => {
    let durationRenders = 0;
    function TrackedDuration() {
      durationRenders += 1;
      return <ThreadListV2Duration startedAt="2026-12-18T12:01:00.000Z" />;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    const renderPane = (paneVisible: boolean) =>
      act(() => {
        root.render(
          <ThreadListPaneVisibleContext value={paneVisible}>
            <ThreadListV2Nested depth={1}>
              <TrackedDuration />
              <ThreadListV2WorkingSpinner tintClassName="accent-foreground-muted" />
            </ThreadListV2Nested>
          </ThreadListPaneVisibleContext>,
        );
      });

    try {
      renderPane(true);
      // Starts offscreen (isViewable = false): spinner paused and zero subscriptions to secondTick!
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("false");
      expect(mocks.secondListeners.size).toBe(0);
      const offscreenRenders = durationRenders;

      act(() => {
        mocks.emitSecond(Date.parse("2026-12-18T12:01:15.000Z"));
        mocks.emitSecond(Date.parse("2026-12-18T12:01:16.000Z"));
      });
      expect(durationRenders).toBe(offscreenRenders);

      // Scrolling into viewport activates both the spinner and 1Hz duration ticks.
      act(() => mocks.emitViewable(true));
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("true");
      expect(mocks.secondListeners.size).toBe(1);
      expect(host.textContent).toContain("16s");

      act(() => mocks.emitSecond(Date.parse("2026-12-18T12:01:17.000Z")));
      expect(host.textContent).toContain("17s");

      // Scrolling back offscreen unsubscribes and pauses the spinner again.
      act(() => mocks.emitViewable(false));
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("false");
      expect(mocks.secondListeners.size).toBe(0);
      const afterLeaveRenders = durationRenders;
      act(() => mocks.emitSecond(Date.parse("2026-12-18T12:01:25.000Z")));
      expect(durationRenders).toBe(afterLeaveRenders);

      // Even if a row is marked viewable, hiding the pane still pauses ticks & spinner.
      act(() => mocks.emitViewable(true));
      expect(mocks.secondListeners.size).toBe(1);
      renderPane(false);
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("false");
      expect(mocks.secondListeners.size).toBe(0);
    } finally {
      act(() => root.unmount());
    }
  });

  it("ticks relative time on expanded child ThreadListV2Row only while visible in the viewport", () => {
    const childThread = makeThreadShellFixture({
      environmentId: EnvironmentId.make("env-1"),
      id: ThreadId.make("child-idle"),
      title: "Idle child",
      createdAt: "2026-12-18T12:00:00.000Z",
      latestUserMessageAt: "2026-12-18T12:00:00.000Z",
    });
    const noop = () => {};
    const host = document.createElement("div");
    const root = createRoot(host);
    const registry = AtomRegistry.make();

    try {
      act(() => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <ThreadListPaneVisibleContext value>
              <ThreadListV2Nested depth={1}>
                <ThreadListV2Row
                  thread={childThread}
                  variant="card"
                  depth={1}
                  wokeAt={null}
                  timeLabel="1m"
                  snoozePresetMinute=""
                  project={null}
                  providers={undefined}
                  providerInstance={null}
                  environmentLabel={null}
                  onSelectThread={noop}
                  onOpenThreadPullRequests={noop}
                  onDeleteThread={noop}
                  onNewThreadOnBranch={noop}
                  onRenameThread={noop}
                  onRegenerateThreadTitle={noop}
                  onMarkThreadUnread={noop}
                  onSettleThread={async () => true}
                  onSnoozeThread={noop}
                  onUnsnoozeThread={noop}
                  onUnsettleThread={noop}
                  onArchiveThread={noop}
                  onPinThread={noop}
                  onUnpinThread={noop}
                  onSetThreadAutoSettle={noop}
                  settlementSupported
                  snoozeSupported
                  snoozePresets={undefined}
                  pinningSupported
                  autoSettleOptOutSupported={false}
                  titleRegenerationSupported={false}
                  forkWorkspaceSupported={false}
                  onSwipeableWillOpen={noop}
                  onSwipeableClose={noop}
                />
              </ThreadListV2Nested>
            </ThreadListPaneVisibleContext>
          </RegistryContext.Provider>,
        );
      });

      // Offscreen child row does NOT subscribe to minuteTick!
      expect(mocks.minuteListeners.size).toBe(0);
      expect(host.textContent).toContain("1m");

      // Advancing minute while offscreen causes zero updates.
      act(() => mocks.emitMinute("2026-12-18T12:05"));
      expect(host.textContent).toContain("1m");

      // Scrolling into view subscribes and immediately catches up to "5m".
      act(() => mocks.emitViewable(true));
      expect(mocks.minuteListeners.size).toBe(1);
      expect(host.textContent).toContain("5m");

      // Advancing minute while visible updates to "6m".
      act(() => mocks.emitMinute("2026-12-18T12:06"));
      expect(host.textContent).toContain("6m");

      // Scrolling back offscreen unsubscribes immediately.
      act(() => mocks.emitViewable(false));
      expect(mocks.minuteListeners.size).toBe(0);
    } finally {
      act(() => root.unmount());
      registry.dispose();
    }
  });
});
