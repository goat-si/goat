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
  const containerId = 7;
  // Mirrors LegendList 3.3.5 pub/sub keying:
  // - subscriber: containerId + (configId != null ? configId : "")
  // - publisher:  containerId + viewabilityConfig.id
  const mapViewabilityCallbacks = new Map<
    string | number,
    (token: { readonly key?: string; readonly isViewable: boolean }) => void
  >();
  return {
    nowMs: Date.parse("2026-12-18T12:01:10.000Z"),
    minuteIso: "2026-12-18T12:01",
    containerId,
    secondListeners,
    minuteListeners,
    mapViewabilityCallbacks,
    emitSecond(nextMs: number) {
      this.nowMs = nextMs;
      for (const listener of secondListeners) listener();
    },
    emitMinute(nextMinuteIso: string) {
      this.minuteIso = nextMinuteIso;
      for (const listener of minuteListeners) listener();
    },
    emitViewableWithConfig(
      config: { readonly id?: string },
      token: { readonly key?: string; readonly isViewable: boolean },
    ) {
      // Exact LegendList 3.3.5 formula (`react-native.mjs:3990`): `containerId + configId`.
      // If `config.id` is undefined, `7 + undefined === NaN` and NEVER matches `"7"`.
      const pubKey = (containerId as unknown as number) + (config.id as unknown as number);
      mapViewabilityCallbacks.get(pubKey)?.(token);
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
  useViewability: (
    callback: (token: { readonly key?: string; readonly isViewable: boolean }) => void,
    configId?: string,
  ) => {
    // Exact LegendList 3.3.5 formula (`react-native.mjs:5439,5450`).
    const subKey = mocks.containerId + (configId != null ? configId : "");
    mocks.mapViewabilityCallbacks.set(subKey, callback);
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

const {
  ThreadListPaneVisibleContext,
  ThreadListV2Duration,
} = await import("./thread-list-pane-clock");
const {
  THREAD_LIST_ROW_VIEWABILITY_CONFIG,
  THREAD_LIST_ROW_VIEWABILITY_ID,
} = await import("./thread-list-row-visibility");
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
    mocks.mapViewabilityCallbacks.clear();
  });

  it("uses matching non-empty LegendList viewability id and positive overlap threshold, and guards recycled row keys", () => {
    expect(THREAD_LIST_ROW_VIEWABILITY_CONFIG.id).toBe(THREAD_LIST_ROW_VIEWABILITY_ID);
    expect(THREAD_LIST_ROW_VIEWABILITY_CONFIG.id.length).toBeGreaterThan(0);
    expect(THREAD_LIST_ROW_VIEWABILITY_CONFIG.itemVisiblePercentThreshold).toBeGreaterThan(0);

    let durationRenders = 0;
    function TrackedDuration() {
      durationRenders += 1;
      return <ThreadListV2Duration startedAt="2026-12-18T12:01:00.000Z" />;
    }

    const host = document.createElement("div");
    const root = createRoot(host);
    const renderPane = (paneVisible: boolean, rowKey = "v2-thread:env-1:child-1") =>
      act(() => {
        root.render(
          <ThreadListPaneVisibleContext value={paneVisible}>
            <ThreadListV2Nested depth={1} rowKey={rowKey}>
              <TrackedDuration />
              <ThreadListV2WorkingSpinner tintClassName="accent-foreground-muted" />
            </ThreadListV2Nested>
          </ThreadListPaneVisibleContext>,
        );
      });

    try {
      renderPane(true, "v2-thread:env-1:child-1");
      // Starts offscreen (isViewable = false): spinner paused and zero subscriptions to secondTick!
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("false");
      expect(mocks.secondListeners.size).toBe(0);
      const offscreenRenders = durationRenders;

      act(() => {
        mocks.emitSecond(Date.parse("2026-12-18T12:01:15.000Z"));
        mocks.emitSecond(Date.parse("2026-12-18T12:01:16.000Z"));
      });
      expect(durationRenders).toBe(offscreenRenders);

      // Dispatching through LegendList 3.3.5's exact `containerId + config.id` channel activates row.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-1",
          isViewable: true,
        }),
      );
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("true");
      expect(mocks.secondListeners.size).toBe(1);
      expect(host.textContent).toContain("16s");

      act(() => mocks.emitSecond(Date.parse("2026-12-18T12:01:17.000Z")));
      expect(host.textContent).toContain("17s");

      // Container recycling to a different rowKey drops stale visibility until the new key is reported viewable.
      renderPane(true, "v2-thread:env-1:child-2");
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("false");
      expect(mocks.secondListeners.size).toBe(0);

      // Late token for the old key must not wake the recycled row.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-1",
          isViewable: true,
        }),
      );
      expect(mocks.secondListeners.size).toBe(0);

      // Matching token for the recycled key wakes it again.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-2",
          isViewable: true,
        }),
      );
      expect(mocks.secondListeners.size).toBe(1);

      // Scrolling back offscreen unsubscribes and pauses the spinner again.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-2",
          isViewable: false,
        }),
      );
      expect(host.querySelector('[data-testid="working-spinner"]')?.getAttribute("data-animating")).toBe("false");
      expect(mocks.secondListeners.size).toBe(0);
      const afterLeaveRenders = durationRenders;
      act(() => mocks.emitSecond(Date.parse("2026-12-18T12:01:25.000Z")));
      expect(durationRenders).toBe(afterLeaveRenders);

      // Even if a row is marked viewable, hiding the pane still pauses ticks & spinner.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-2",
          isViewable: true,
        }),
      );
      expect(mocks.secondListeners.size).toBe(1);
      renderPane(false, "v2-thread:env-1:child-2");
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
              <ThreadListV2Nested depth={1} rowKey="v2-thread:env-1:child-idle">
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
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-idle",
          isViewable: true,
        }),
      );
      expect(mocks.minuteListeners.size).toBe(1);
      expect(host.textContent).toContain("5m");

      // Advancing minute while visible updates to "6m".
      act(() => mocks.emitMinute("2026-12-18T12:06"));
      expect(host.textContent).toContain("6m");

      // Scrolling back offscreen unsubscribes immediately.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-idle",
          isViewable: false,
        }),
      );
      expect(mocks.minuteListeners.size).toBe(0);
    } finally {
      act(() => root.unmount());
      registry.dispose();
    }
  });

  it("derives snooze wake label under the visibility-gated row clock for snoozed expanded children", () => {
    const snoozedChild = {
      ...makeThreadShellFixture({
        environmentId: EnvironmentId.make("env-1"),
        id: ThreadId.make("child-snoozed"),
        title: "Snoozed child",
      }),
      snoozedUntil: "2026-12-18T12:30:00.000Z",
    };
    const noop = () => {};
    const host = document.createElement("div");
    const root = createRoot(host);
    const registry = AtomRegistry.make();

    try {
      act(() => {
        root.render(
          <RegistryContext.Provider value={registry}>
            <ThreadListPaneVisibleContext value>
              <ThreadListV2Nested depth={1} rowKey="v2-thread:env-1:child-snoozed">
                <ThreadListV2Row
                  thread={snoozedChild}
                  variant="slim"
                  depth={1}
                  snoozed
                  wokeAt={null}
                  snoozeWakeLabelText="stale"
                  timeLabel=""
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

      // Offscreen snoozed child performs zero minute subscriptions.
      expect(mocks.minuteListeners.size).toBe(0);
      expect(host.textContent).toContain("29m");

      act(() => mocks.emitMinute("2026-12-18T12:20"));
      expect(host.textContent).toContain("29m");

      // Scrolling into view subscribes and updates wake label to 10m.
      act(() =>
        mocks.emitViewableWithConfig(THREAD_LIST_ROW_VIEWABILITY_CONFIG, {
          key: "v2-thread:env-1:child-snoozed",
          isViewable: true,
        }),
      );
      expect(mocks.minuteListeners.size).toBe(1);
      expect(host.textContent).toContain("10m");

      act(() => mocks.emitMinute("2026-12-18T12:25"));
      expect(host.textContent).toContain("5m");
    } finally {
      act(() => root.unmount());
      registry.dispose();
    }
  });
});
