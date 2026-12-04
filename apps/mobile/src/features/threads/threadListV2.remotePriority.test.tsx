import { RegistryContext } from "@effect/atom-react";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/shell";
import { EnvironmentId, ProviderInstanceId, RunId, ThreadId } from "@goat/contracts";
import * as Exit from "effect/Exit";
import { AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

import { makeThreadShellFixture } from "../../test-fixtures";

const mocks = vi.hoisted(() => ({
  visitCalls: [] as Array<{ environmentId: string; threadId: string; visitedAt: string }>,
  visitShouldFailRemote: false,
  interruptCalls: [] as Array<{ environmentId: string; threadId: string }>,
  swipeableProps: [] as Array<{
    threadKey: string;
    primaryAction: { label: string; onPress: () => void; destructive?: boolean };
    secondaryAction: { label: string } | null | undefined;
  }>,
  menuActionsByLabel: new Map<string, Array<{ id?: string; title?: string }>>(),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (obj: Record<string, unknown>) => obj.ios ?? obj.default },
  View: (props: { children?: ReactNode }) => <div>{props.children}</div>,
  Text: (props: { children?: ReactNode; className?: string }) => (
    <span className={props.className}>{props.children}</span>
  ),
  Pressable: (props: {
    children?: ReactNode | ((state: { pressed: boolean }) => ReactNode);
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) => (
    <button
      type="button"
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {typeof props.children === "function" ? props.children({ pressed: false }) : props.children}
    </button>
  ),
  useWindowDimensions: () => ({ width: 390, height: 844 }),
}));

vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  const pendingSyncAtom = () => Atom.make(new Set<string>() as ReadonlySet<string>).pipe(Atom.keepAlive);
  return {
    threadEnvironment: {
      pendingSyncAtom,
      visit: { _tag: "visit" },
      interruptTurn: { _tag: "interruptTurn" },
    },
  };
});

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: { readonly _tag?: string }) => {
    if (cmd?._tag === "visit") {
      return async (args: {
        environmentId: string;
        input: { threadId: string; visitedAt: string };
      }) => {
        mocks.visitCalls.push({
          environmentId: args.environmentId,
          threadId: args.input.threadId,
          visitedAt: args.input.visitedAt,
        });
        if (mocks.visitShouldFailRemote && args.input.threadId.startsWith("goat2-remote:")) {
          return Exit.fail("unsupported");
        }
        return Exit.succeed({ sequence: 1 });
      };
    }
    if (cmd?._tag === "interruptTurn") {
      return async (args: { environmentId: string; input: { threadId: string } }) => {
        mocks.interruptCalls.push({
          environmentId: args.environmentId,
          threadId: args.input.threadId,
        });
        return { _tag: "Success", value: { sequence: 1 } };
      };
    }
    return async () => ({ _tag: "Success", value: {} });
  },
}));

vi.mock("../../state/session", () => ({
  useEnvironmentScope: () => true,
  useEnvironmentScopeDenied: () => false,
  readEnvironmentScope: () => true,
  useEnvironmentsWithScope: (threads: ReadonlyArray<{ environmentId: EnvironmentId }>) =>
    new Set(threads.map((t) => t.environmentId)),
}));

vi.mock("../../state/use-thread-pr", () => ({ useThreadPr: () => null }));
vi.mock("./useForkThread", () => ({
  useThreadRowFork: () => ({ menuActions: [], handleMenuEvent: () => false }),
}));
vi.mock("./use-visible-second-clock", () => ({
  useVisibleSecondClock: () => Date.parse("2026-12-03T12:05:00.000Z"),
}));
vi.mock("../../lib/clock", () => ({
  useNowAfter: () => Date.parse("2026-12-03T12:05:00.000Z"),
}));
vi.mock("../../lib/useUniwindTheme", () => ({
  useUniwindTheme: () => ({
    "--color-card": "#ffffff",
    "--color-screen": "#ffffff",
    "--color-drawer": "#f7f7f7",
    "--color-thread-selected": "#e8e8e8",
    "--color-border": "#ececec",
  }),
}));
vi.mock("../home/swipe-row-activation", () => ({ useSwipeRowDormant: () => false }));
vi.mock("../home/thread-swipe-actions", () => ({
  ThreadSwipeable: (props: {
    threadKey: string;
    primaryAction: { label: string; onPress: () => void; destructive?: boolean };
    secondaryAction?: { label: string } | null;
    children: (close: () => void) => ReactNode;
  }) => {
    mocks.swipeableProps.push({
      threadKey: props.threadKey,
      primaryAction: props.primaryAction,
      secondaryAction: props.secondaryAction,
    });
    return (
      <div data-swipeable={props.threadKey}>
        <button
          data-swipe-primary={props.threadKey}
          type="button"
          onClick={props.primaryAction.onPress}
        >
          {props.primaryAction.label}
        </button>
        {props.secondaryAction ? (
          <span data-swipe-secondary={props.threadKey}>{props.secondaryAction.label}</span>
        ) : null}
        {props.children(() => {})}
      </div>
    );
  },
}));
vi.mock("./thread-row-menu", () => ({
  ThreadRowMenu: (props: {
    accessibilityLabel?: string;
    actions: Array<{ id?: string; title?: string }>;
    children: ReactNode;
  }) => {
    mocks.menuActionsByLabel.set(props.accessibilityLabel ?? "", props.actions);
    return <>{props.children}</>;
  },
}));
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: {
    actions: Array<{ id: string; title: string; attributes?: { disabled?: boolean } }>;
    onPressAction: (e: { nativeEvent: { event: string } }) => void;
    children: ReactNode;
  }) => (
    <div>
      {props.children}
      {props.actions.map((action) => (
        <button
          key={action.id}
          type="button"
          disabled={action.attributes?.disabled}
          onClick={() => props.onPressAction({ nativeEvent: { event: action.id } })}
        >
          {action.title}
        </button>
      ))}
    </div>
  ),
}));
vi.mock("../../components/ui/RowPressable", () => ({
  RowPressable: (props: { children: ReactNode; onPress?: () => void; accessibilityLabel?: string }) => (
    <div data-row={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </div>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string; tintColorClassName?: string }) => (
    <span data-symbol={props.name} data-tint={props.tintColorClassName} />
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: (props: { colorClassName?: string }) => (
    <span data-spinner={props.colorClassName} />
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children: ReactNode; className?: string }) => (
    <span className={props.className}>{props.children}</span>
  ),
}));
vi.mock("../../components/ProjectFavicon", () => ({ ProjectFavicon: () => null }));
vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: () => null,
  ProviderInstanceIcon: () => null,
}));
vi.mock("../../components/EnvironmentMachineSymbol", () => ({
  EnvironmentMachineSymbol: () => null,
}));
vi.mock("../../state/atom-registry", () => ({
  appAtomRegistry: { set: () => {}, get: () => undefined },
}));
vi.mock("../../state/thread-order", () => ({
  threadArrangementOpenAtom: {},
}));
vi.mock("../../lib/copyThreadReference", () => ({ copyThreadShell: () => Promise.resolve() }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: () => {} }));
vi.mock("./turnThreadIntoProject", () => ({
  canTurnThreadIntoProject: () => false,
  turnThreadIntoProject: () => Promise.resolve(),
}));
vi.mock("./use-pending-draft-branch", () => ({ usePendingDraftBranch: () => null }));
vi.mock("../../state/threadOutboxWaitReasons", () => ({ useQueuedMessageWaitReason: () => null }));
vi.mock("../../state/threadOutboxRetryRequests", () => ({
  retryQueuedMessage: () => {},
  UPLOAD_RETRY_EXHAUSTED_REASON: "upload_retry_exhausted",
}));
vi.mock("../../components/ui/Dialog", () => ({ alert: () => {}, confirm: () => {} }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, vars?: Record<string, string>) =>
    vars ? text.replace(/\{(\w+)\}/g, (_, k) => vars[k] ?? "") : text,
}));
vi.mock("./CustomSnoozeSheet", () => ({ CustomSnoozeSheet: () => null }));

import { ThreadListV2LaunchGroupRow } from "./thread-list-v2-group-rows";
import { ThreadListV2Row } from "./thread-list-v2-items";
import { ThreadListV2PriorityHeader } from "./thread-list-v2-priority-header";
import { DONE_STATUS_LABEL, STATUS_LABEL_BY_STATUS } from "./thread-list-v2-row-meta";
import { buildThreadListV2Items, buildThreadListV2ListItems } from "./threadListV2";

const NOW = "2026-12-03T12:05:00.000Z";
const ENV_ID = EnvironmentId.make("machine");

const noopRowCallbacks = {
  onSelectThread: () => {},
  onOpenThreadPullRequests: () => {},
  onDeleteThread: () => {},
  onNewThreadOnBranch: () => {},
  onRenameThread: () => {},
  onRegenerateThreadTitle: () => {},
  onMarkThreadUnread: () => {},
  onSettleThread: async () => true,
  onSnoozeThread: () => {},
  onUnsnoozeThread: () => {},
  onUnsettleThread: () => {},
  onArchiveThread: () => {},
  onPinThread: () => {},
  onUnpinThread: () => {},
  onSetThreadAutoSettle: () => {},
  settlementSupported: true,
  snoozeSupported: true,
  snoozePresets: [],
  pinningSupported: true,
  autoSettleOptOutSupported: true,
  titleRegenerationSupported: true,
  forkWorkspaceSupported: true,
  onSwipeableWillOpen: () => {},
  onSwipeableClose: () => {},
} as const;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function mount(node: ReactNode) {
  const registry = AtomRegistry.make();
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(<RegistryContext.Provider value={registry}>{node}</RegistryContext.Provider>);
  });
  return container;
}

beforeEach(() => {
  mocks.visitCalls = [];
  mocks.visitShouldFailRemote = false;
  mocks.interruptCalls = [];
  mocks.swipeableProps = [];
  mocks.menuActionsByLabel.clear();
});

afterEach(() => {
  if (root) {
    act(() => {
      root!.unmount();
    });
    root = null;
  }
  container?.remove();
  container = null;
});

describe("M2 mobile Priority list, remote fold, and remote mark-read", () => {
  it("folds two remote threads launched on two machines under their host launcher into one Priority row with '2 threads'", () => {
    const coordinator = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("thr-coord"),
      title: "Coordinator",
      lastVisitedAt: NOW,
    });
    const remoteLane1Base = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("goat2-remote:cc-02:thr-lane-1"),
      title: "Lane 1 on cc-02",
      markedUnreadCompletionAt: "2026-12-03T12:00:00.000Z",
      lastVisitedAt: "2026-12-03T11:59:00.000Z",
    });
    const remoteLane1: EnvironmentThreadShell = {
      ...remoteLane1Base,
      source: {
        ...remoteLane1Base.source,
        remoteMachine: { nodeId: "cc-02", name: "cc-02" },
        launchedBy: {
          kind: "launch",
          threadId: ThreadId.make("thr-coord"),
          environmentId: ENV_ID,
          environmentLabel: "Mac Studio",
          threadTitle: "Coordinator",
          via: "thread_launch",
        },
      },
    };
    const remoteLane2Base = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("goat2-remote:cc-03:thr-lane-2"),
      title: "Lane 2 on cc-03",
      markedUnreadCompletionAt: "2026-12-03T12:00:00.000Z",
      lastVisitedAt: "2026-12-03T11:59:00.000Z",
    });
    const remoteLane2: EnvironmentThreadShell = {
      ...remoteLane2Base,
      source: {
        ...remoteLane2Base.source,
        remoteMachine: { nodeId: "cc-03", name: "cc-03" },
        launchedBy: {
          kind: "launch",
          threadId: ThreadId.make("thr-coord"),
          environmentId: ENV_ID,
          environmentLabel: "Mac Studio",
          threadTitle: "Coordinator",
          via: "thread_launch",
        },
      },
    };
    const threads = [coordinator, remoteLane1, remoteLane2];

    const collapsedLayout = buildThreadListV2Items({
      threads,
      environmentId: null,
      searchQuery: "",
      settlementEnvironmentIds: new Set([ENV_ID]),
      snoozeEnvironmentIds: new Set([ENV_ID]),
      now: NOW,
    });
    expect(
      collapsedLayout.items.slice(0, collapsedLayout.priorityCount).map((row) => row.thread.title),
    ).toEqual(["Coordinator"]);
    expect((collapsedLayout.launchMarkers ?? []).map((m) => m.entry)).toEqual([
      expect.objectContaining({
        kind: "launch-group",
        label: "2 threads",
        expanded: false,
      }),
    ]);

    const expandedLayout = buildThreadListV2Items({
      threads,
      environmentId: null,
      searchQuery: "",
      settlementEnvironmentIds: new Set([ENV_ID]),
      snoozeEnvironmentIds: new Set([ENV_ID]),
      launchGroups: {
        expanded: { [`${ENV_ID}:thr-coord`]: true },
        showAll: new Set(),
        routeCollapsed: new Set(),
      },
      now: NOW,
    });
    expect(
      expandedLayout.items.slice(0, expandedLayout.priorityCount).map((row) => row.thread.title),
    ).toEqual(["Coordinator", "Lane 1 on cc-02", "Lane 2 on cc-03"]);

    const listItems = buildThreadListV2ListItems({
      items: collapsedLayout.items,
      pendingTasks: [],
      launchMarkers: collapsedLayout.launchMarkers,
      priorityCount: collapsedLayout.priorityCount,
    });
    const groupMarker = listItems.find((entry) => entry.type === "v2-launch-group");
    expect(groupMarker).toBeDefined();
    if (groupMarker?.type === "v2-launch-group") {
      const el = mount(
        <ThreadListV2LaunchGroupRow
          parentKey={groupMarker.parentKey}
          depth={groupMarker.depth}
          label={groupMarker.label}
          states={groupMarker.states}
          expanded={groupMarker.expanded}
          onToggle={() => {}}
        />,
      );
      expect(el.textContent).toContain("2 threads");
    }
  });

  it("marks both local and remote unread rows read on Mark all as read, and restores remote row when host refuses", async () => {
    const localUnread = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("thr-local"),
      title: "Local unread",
      markedUnreadCompletionAt: "2026-12-03T12:00:00.000Z",
      lastVisitedAt: "2026-12-03T11:59:00.000Z",
    });
    const remoteBase = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("goat2-remote:cc-02:thr-remote"),
      title: "Remote unread",
      markedUnreadCompletionAt: "2026-12-03T12:00:00.000Z",
      lastVisitedAt: "2026-12-03T11:59:00.000Z",
    });
    const remoteUnread: EnvironmentThreadShell = {
      ...remoteBase,
      source: {
        ...remoteBase.source,
        remoteMachine: { nodeId: "cc-02", name: "cc-02" },
      },
    };
    const rows = [
      {
        thread: localUnread,
        variant: "card" as const,
        snoozed: false,
        pinned: false,
        wokeAt: null,
        timeLabel: "5m",
        hasQueuedMessages: false,
        isLast: false,
      },
      {
        thread: remoteUnread,
        variant: "card" as const,
        snoozed: false,
        pinned: false,
        wokeAt: null,
        timeLabel: "5m",
        hasQueuedMessages: false,
        isLast: true,
      },
    ];

    const released: string[][] = [];
    const restored: string[] = [];
    const el = mount(
      <ThreadListV2PriorityHeader
        rows={rows}
        foldedUnseen={[]}
        onRelease={(keys) => released.push([...keys])}
        onRestore={(key) => restored.push(key)}
      />,
    );
    const markAllBtn = Array.from(el.querySelectorAll("button")).find(
      (b) => b.textContent === "Mark all as read",
    );
    expect(markAllBtn).toBeDefined();
    expect(markAllBtn?.disabled).toBe(false);

    await act(async () => {
      markAllBtn?.click();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(mocks.visitCalls.map((c) => c.threadId)).toEqual([
      "thr-local",
      "goat2-remote:cc-02:thr-remote",
    ]);
    expect(restored).toEqual([]);

    // When host does not support remoteMarkRead (remote visit fails), local stays read and remote row is restored.
    mocks.visitCalls = [];
    mocks.visitShouldFailRemote = true;
    await act(async () => {
      markAllBtn?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(restored).toEqual([`${ENV_ID}:goat2-remote:cc-02:thr-remote`]);
  });

  it("renders GOAT 1 mobile status word + live duration + per-state colors (blue for needs you only), drops remote footer line, and scopes remote swipe actions to Stop and Read", () => {
    const workingThread = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("thr-working"),
      title: "Running build",
      runtime: {
        status: "running",
        activeRunId: RunId.make("run-1"),
        activityStartedAt: "2026-12-03T12:02:00.000Z",
        providerInstanceId: ProviderInstanceId.make("codex"),
        providerName: "Codex",
        lastError: null,
        updatedAt: NOW,
      },
    });
    const waitingThread = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("thr-waiting"),
      title: "Waiting on child",
      latestRun: {
        runId: RunId.make("run-2"),
        status: "completed",
        requestedAt: "2026-12-03T12:00:00.000Z",
        startedAt: "2026-12-03T12:00:00.000Z",
        completedAt: "2026-12-03T12:03:00.000Z",
        assistantMessageId: null,
      },
      runtime: {
        status: "idle",
        activeRunId: null,
        providerInstanceId: ProviderInstanceId.make("codex"),
        providerName: "Codex",
        lastError: null,
        updatedAt: NOW,
      },
    });
    const unreadThread = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("thr-done"),
      title: "Finished task",
      markedUnreadCompletionAt: "2026-12-03T12:04:00.000Z",
      lastVisitedAt: "2026-12-03T12:00:00.000Z",
    });

    const remoteRunningBase = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("goat2-remote:cc-02:thr-r-run"),
      title: "Remote running",
      runtime: {
        status: "running",
        activeRunId: RunId.make("run-r1"),
        activityStartedAt: "2026-12-03T12:02:00.000Z",
        providerInstanceId: ProviderInstanceId.make("codex"),
        providerName: "Codex",
        lastError: null,
        updatedAt: NOW,
      },
    });
    const remoteRunning: EnvironmentThreadShell = {
      ...remoteRunningBase,
      source: {
        ...remoteRunningBase.source,
        remoteMachine: { nodeId: "cc-02", name: "cc-02" },
      },
    };
    const remoteUnreadBase = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("goat2-remote:cc-02:thr-r-unread"),
      title: "Remote unread",
      markedUnreadCompletionAt: "2026-12-03T12:04:00.000Z",
      lastVisitedAt: "2026-12-03T12:00:00.000Z",
    });
    const remoteUnread: EnvironmentThreadShell = {
      ...remoteUnreadBase,
      source: {
        ...remoteUnreadBase.source,
        remoteMachine: { nodeId: "cc-02", name: "cc-02" },
      },
    };
    const remoteIdleBase = makeThreadShellFixture({
      environmentId: ENV_ID,
      id: ThreadId.make("goat2-remote:cc-02:thr-r-idle"),
      title: "Remote idle",
      lastVisitedAt: "2026-12-03T12:05:00.000Z",
    });
    const remoteIdle: EnvironmentThreadShell = {
      ...remoteIdleBase,
      source: {
        ...remoteIdleBase.source,
        remoteMachine: { nodeId: "cc-02", name: "cc-02" },
      },
    };

    // Per-state colors restored, while Working stays grey (blue reserved for needs you only).
    expect(STATUS_LABEL_BY_STATUS.working?.className).toBe("text-foreground-muted");
    expect(STATUS_LABEL_BY_STATUS.waiting?.className).toBe("text-foreground-muted");
    expect(DONE_STATUS_LABEL.className).toBe("text-adaptive-emerald-700-300");
    expect(STATUS_LABEL_BY_STATUS.approval?.className).not.toBe(
      STATUS_LABEL_BY_STATUS.input?.className,
    );
    expect(STATUS_LABEL_BY_STATUS.failed?.className).toBe("text-danger-foreground");

    const el = mount(
      <div>
        {[workingThread, waitingThread, unreadThread, remoteRunning, remoteUnread, remoteIdle].map(
          (thread) => (
            <ThreadListV2Row
              key={thread.id}
              thread={thread}
              variant="card"
              wokeAt={null}
              timeLabel="5m"
              snoozePresetMinute="2026-12-03T12:05"
              project={null}
              providers={undefined}
              providerInstance={null}
              environmentLabel={thread.source.remoteMachine?.name ?? null}
              {...noopRowCallbacks}
            />
          ),
        )}
      </div>,
    );

    // Bold status words + live elapsed durations visible on rows.
    expect(el.textContent).toContain("Working 3m");
    expect(el.textContent).toContain("Waiting 2m");
    expect(el.textContent).toContain("Done");
    // No "Manage this thread on …" footer line on remote rows.
    expect(el.textContent).not.toContain("Manage this thread on");

    // Remote running row swipe: ONLY Stop, no secondary action.
    const remoteRunSwipe = mocks.swipeableProps.find(
      (p) => p.threadKey === `${ENV_ID}:goat2-remote:cc-02:thr-r-run`,
    );
    expect(remoteRunSwipe?.primaryAction.label).toBe("Stop");
    expect(remoteRunSwipe?.secondaryAction).toBeNull();
    act(() => {
      remoteRunSwipe?.primaryAction.onPress();
    });
    expect(mocks.interruptCalls).toEqual([
      { environmentId: ENV_ID, threadId: "goat2-remote:cc-02:thr-r-run" },
    ]);

    // Remote unread row swipe: ONLY Read, no secondary action.
    const remoteUnreadSwipe = mocks.swipeableProps.find(
      (p) => p.threadKey === `${ENV_ID}:goat2-remote:cc-02:thr-r-unread`,
    );
    expect(remoteUnreadSwipe?.primaryAction.label).toBe("Read");
    expect(remoteUnreadSwipe?.secondaryAction).toBeNull();
    act(() => {
      remoteUnreadSwipe?.primaryAction.onPress();
    });
    expect(mocks.visitCalls).toEqual([
      expect.objectContaining({
        environmentId: ENV_ID,
        threadId: "goat2-remote:cc-02:thr-r-unread",
      }),
    ]);

    // Remote idle/read row: no swipe actions enabled.
    const remoteIdleSwipe = mocks.swipeableProps.find(
      (p) => p.threadKey === `${ENV_ID}:goat2-remote:cc-02:thr-r-idle`,
    );
    expect(remoteIdleSwipe).toBeUndefined();

    // Remote row long-press menus expose only supported actions (stop / mark-read / copy), never settle/snooze/delete/archive.
    const remoteRunMenu = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote running"),
    )?.[1];
    expect(remoteRunMenu?.map((a) => a.id)).toEqual(["stop", "copy-thread", "copy-thread-id"]);

    const remoteUnreadMenu = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote unread"),
    )?.[1];
    expect(remoteUnreadMenu?.map((a) => a.id)).toEqual([
      "mark-read",
      "copy-thread",
      "copy-thread-id",
    ]);

    const remoteIdleMenu = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote idle"),
    )?.[1];
    expect(remoteIdleMenu?.map((a) => a.id)).toEqual(["copy-thread", "copy-thread-id"]);
  });
});
