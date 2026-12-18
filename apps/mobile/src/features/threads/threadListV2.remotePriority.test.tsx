import { RegistryContext } from "@effect/atom-react";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { EnvironmentId, ProjectId, ProviderDriverKind, ProviderInstanceId, RunId, ThreadId } from "@goat2/contracts";
import * as Exit from "effect/Exit";
import { AtomRegistry } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import { projectThreadShell } from "../../../../../packages/client-runtime/src/goat2/shellProjection.ts";

type ThreadCard = Parameters<typeof projectThreadShell>[0];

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
  menuPressByLabel: new Map<string, (e: { nativeEvent: { event: string } }) => void>(),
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
    onPressAction?: (e: { nativeEvent: { event: string } }) => void;
    children: ReactNode;
  }) => {
    mocks.menuActionsByLabel.set(props.accessibilityLabel ?? "", props.actions);
    if (props.onPressAction) {
      mocks.menuPressByLabel.set(props.accessibilityLabel ?? "", props.onPressAction);
    }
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
vi.mock("../../components/ProjectFavicon", () => ({
  ProjectFavicon: (props: { projectTitle: string; workspaceRoot?: string; faviconPath?: string }) => (
    <span data-project={props.projectTitle} data-root={props.workspaceRoot} data-icon={props.faviconPath} />
  ),
}));
vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: () => null,
  ProviderInstanceIcon: () => <span data-provider />,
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

import { ThreadListV2LaunchGroupRow, ThreadListV2LaunchMoreRow } from "./thread-list-v2-group-rows";
import { ThreadListV2PendingRow, ThreadListV2Row } from "./thread-list-v2-items";
import { ThreadListV2PriorityHeader } from "./thread-list-v2-priority-header";
import * as threadListV2RowMeta from "./thread-list-v2-row-meta";
import { STATUS_LABEL_BY_STATUS } from "./thread-list-v2-row-meta";
import { buildThreadListV2Items, buildThreadListV2ListItems } from "./threadListV2";
import { resolveThreadListV2WokeAt } from "./threadListV2LaunchFold";
import { encodeRemoteMachineThreadId } from "@goat2/client";
import {
  clearRemoteThreadCommandsCapability,
  setRemoteThreadCommandsCapability,
} from "@goat2/client/remote-capabilities";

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
  mocks.menuPressByLabel.clear();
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

describe("Thread list project metadata", () => {
  const project = {
    environmentId: ENV_ID, id: ProjectId.make("project"), title: "Project", workspaceRoot: "/work/folder",
    faviconPath: "mark.svg", repositoryIdentity: null, defaultModelSelection: null, scripts: [],
    createdAt: NOW, updatedAt: NOW,
  };

  function expectMetadata(view: HTMLElement, label: string) {
    const icons = view.querySelectorAll('[data-project="Project"]');
    expect(icons).toHaveLength(1);
    const icon = icons[0]!;
    expect(icon.getAttribute("data-root")).toBe(project.workspaceRoot);
    expect(icon.getAttribute("data-icon")).toBe(project.faviconPath);
    expect(icon.parentElement?.firstElementChild).toBe(icon);
    expect(icon.nextElementSibling?.textContent).toContain(label);
    expect(icon.parentElement?.textContent).not.toContain("Task title");
    const title = Array.from(view.querySelectorAll("span")).find((el) => el.textContent === "Task title");
    expect(title?.compareDocumentPosition(icon)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  }

  it.each(["card", "slim"] as const)("leads the %s metadata even on a worktree search hit", (variant) => {
    const thread = makeThreadShellFixture({
      environmentId: ENV_ID, id: ThreadId.make("hit"), projectId: project.id,
      title: "Task title", worktreePath: "/work/branch",
      runtime: {
        status: "failed", activeRunId: null, providerInstanceId: ProviderInstanceId.make("codex"),
        providerName: "Codex", lastError: "Run failed", updatedAt: NOW,
      },
    });
    const view = mount(
      <ThreadListV2Row
        thread={thread} variant={variant} wokeAt={null} timeLabel="5m" snoozePresetMinute=""
        project={project} providers={undefined} environmentLabel={null}
        providerInstance={{ driverKind: ProviderDriverKind.make("codex"), displayName: "Codex", showBadge: false }}
        searchMatch={{ environmentId: ENV_ID, threadId: thread.id, projectId: project.id,
          source: "user", snippet: "Matched text", messageCreatedAt: NOW }}
        {...noopRowCallbacks}
      />,
    );
    expectMetadata(view, "folder");
    expect(view.querySelector("[data-provider]")?.parentElement?.parentElement?.textContent)
      .toContain("Task title");
    expect(view.textContent).toContain("Matched text");
    expect(view.querySelector('[data-symbol="arrow.triangle.branch"]')).not.toBeNull();
  });

  it("keeps the folder beside its mark when a history notice is present", () => {
    const base = makeThreadShellFixture({ environmentId: ENV_ID, title: "Task title", projectId: project.id });
    const view = mount(
      <ThreadListV2Row
        thread={{ ...base, source: { ...base.source, historyArchive: "archived" } }}
        variant="slim" pane="sidebar" selected wokeAt={null} timeLabel="5m" snoozePresetMinute=""
        project={project} providers={undefined} providerInstance={null} environmentLabel={null}
        {...noopRowCallbacks}
      />,
    );
    expectMetadata(view, "folder");
    expect(view.textContent).toContain("Archived, restores on open");
  });

  it("puts the draft title and status before the project", () => {
    const view = mount(
      <ThreadListV2PendingRow
        pendingTask={{ kind: "draft", key: "draft", environmentId: ENV_ID, projectId: project.id,
          projectTitle: undefined, projectCwd: undefined, branch: null, title: "Task title",
          createdAt: NOW, draftKey: "draft", draft: { text: "Draft", attachments: [] } }}
        project={project} environmentLabel="Studio" showPendingDivider={false}
        onSelectPendingTask={() => {}} onDeletePendingTask={() => {}}
        onSwipeableWillOpen={() => {}} onSwipeableClose={() => {}}
      />,
    );
    expectMetadata(view, "Project");
    expect(view.textContent).toContain("Draft");
    expect(view.textContent).toContain("Studio");
  });
});

describe("M2 mobile Priority list, remote fold, and remote mark-read", () => {
  it("marks persistent and confirmed paused threads without replacing the title", () => {
    const base = makeThreadShellFixture({ environmentId: ENV_ID, id: ThreadId.make("persistent"), title: "Task" });
    const rows = [null, RunId.make("paused-run")].map((persistencePausedRunId, index) => ({
      ...base,
      id: ThreadId.make(`thread-${index}`),
      modelSelection: { ...base.modelSelection, options: [{ id: "persistenceMode", value: true }] },
      persistencePausedRunId,
    }));
    const view = mount(<div>{[base, ...rows].map((thread) => (
      <ThreadListV2Row
        key={thread.id} thread={thread} variant="card" wokeAt={null}
        timeLabel="5m" snoozePresetMinute="2026-12-03T12:05"
        project={null} providers={undefined} providerInstance={null} environmentLabel={null}
        {...noopRowCallbacks}
      />
    ))}</div>);
    expect(view.querySelectorAll('[data-symbol="repeat"]')).toHaveLength(1);
    expect(view.querySelectorAll('[data-symbol="pause"]')).toHaveLength(1);
    expect(view.querySelector('[data-row*="Persistence mode"][data-row*="Paused"]')?.textContent)
      .toContain("Task");
  });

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

  it("offers the next 25 launched threads, never every hidden one", () => {
    const pressed: string[] = [];
    const el = mount(<ThreadListV2LaunchMoreRow parentKey="env:launcher" depth={0} hidden={1370} onShowAll={(key) => pressed.push(key)} />);
    expect(el.textContent).toBe("+25 more");
    const button = el.querySelector('[aria-label="Show 25 more of 1370 launched threads"]') ?? el.firstElementChild;
    act(() => (button as HTMLElement).click());
    expect(pressed).toEqual(["env:launcher"]);
    expect(mount(<ThreadListV2LaunchMoreRow parentKey="env:small" depth={0} hidden={3} onShowAll={() => {}} />).textContent).toBe("+3 more");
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

    // Working stays grey; needs-you states (Input, Request) share the needs-you signal (PHIL-03, INV-08).
    expect(STATUS_LABEL_BY_STATUS.working?.className).toBe("text-foreground-muted");
    expect(STATUS_LABEL_BY_STATUS.waiting?.className).toBe("text-foreground-muted");
    for (const status of ["input", "request"] as const) {
      expect(STATUS_LABEL_BY_STATUS[status]?.className).toBe("text-focus");
      expect(STATUS_LABEL_BY_STATUS[status]?.iconTintClassName).toBe("accent-focus");
    }
    // No decorative hue is left in the row status table, and finished rows carry no Done label.
    expect(JSON.stringify(STATUS_LABEL_BY_STATUS)).not.toMatch(/adaptive-(?:indigo|fuchsia|emerald)/);
    expect("DONE_STATUS_LABEL" in threadListV2RowMeta).toBe(false);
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
    // Unread finished rows: weight 600 title only, no green check-circle Done label (INV-08).
    expect(el.textContent).not.toContain("Done");
    expect(el.querySelector('[data-symbol="checkmark.circle"]')).toBeNull();
    expect(el.querySelector('[data-tint*="emerald"]')).toBeNull();
    const titleSpan = (title: string) =>
      Array.from(el.querySelectorAll("span")).find((node) => node.textContent === title);
    expect(titleSpan("Finished task")?.className).toContain("font-goat-semibold");
    expect(titleSpan("Remote unread")?.className).toContain("font-goat-semibold");
    expect(titleSpan("Remote idle")?.className).toContain("font-goat-medium");
    expect(titleSpan("Remote idle")?.className).not.toContain("font-goat-semibold");
    const rowLabels = Array.from(mocks.menuActionsByLabel.keys());
    expect(rowLabels.some((label) => label.startsWith("Finished task, Unread"))).toBe(true);
    expect(rowLabels.some((label) => label.startsWith("Remote idle, Unread"))).toBe(false);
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
    // Copy thread comes first on every row (owner 2026-12-10).
    expect(remoteRunMenu?.map((a) => a.id)).toEqual(["copy-thread", "stop", "copy-thread-id"]);

    const remoteUnreadMenu = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote unread"),
    )?.[1];
    expect(remoteUnreadMenu?.map((a) => a.id)).toEqual([
      "copy-thread",
      "mark-read",
      "copy-thread-id",
    ]);

    const remoteIdleMenu = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote idle"),
    )?.[1];
    expect(remoteIdleMenu?.map((a) => a.id)).toEqual(["copy-thread", "copy-thread-id"]);

    // A host that forwards thread commands to the thread's machine (host_status.remoteThreadCommands) gets pin, settle,
    // snooze, rename and auto-settle on remote rows too, as on the web, over Pen 2 or a hub alike (owner 2026-12-10).
    const capabilityOwner = {};
    act(() => setRemoteThreadCommandsCapability(ENV_ID, capabilityOwner, true));
    const forwardedMenu = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote idle"),
    )?.[1];
    expect(forwardedMenu?.map((a) => a.id)).toEqual([
      "copy-thread",
      "pin",
      "settle",
      "snooze",
      "rename",
      "auto-settle",
      "copy-thread-id",
    ]);
    act(() => clearRemoteThreadCommandsCapability(ENV_ID, capabilityOwner));
  });

  it("projects remote woken ThreadCards into Priority with Woke badge, dismiss, Read swipe/menu, and Mark all as read", async () => {
    const cc02 = { nodeId: "cc-02", name: "cc-02" };
    const wokeAt = "2026-12-03T12:04:00.000Z";
    const projectRemoteCard = (card: ThreadCard): EnvironmentThreadShell => {
      const { machine, ...localView } = card;
      const projected = projectThreadShell(localView, new Map([[card.id, localView]]), [])!;
      return presentThreadShell(ENV_ID, {
        ...projected,
        id: ThreadId.make(encodeRemoteMachineThreadId(machine!.nodeId, projected.id)),
        projectId: ProjectId.make(`goat2-remote:${machine!.nodeId}:proj-1`),
        remoteMachine: machine!,
      });
    };

    // Card woken by remote host timer (snoozedUntil retired to null, host serves wokeAt = until,
    // updatedAt >= wokeAt, unread=false).
    const remoteTimerWokeCard = {
      id: "thr-r-timer-woke",
      kind: "human",
      title: "Remote timer woke",
      projectId: "proj-1",
      botId: null,
      parent: null,
      machine: cc02,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5.4" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      engineRef: null,
      status: "idle",
      needsYou: null,
      latestAnswerExcerpt: "",
      children: { total: 0, running: 0, needsYou: 0 },
      followUpMode: "steer",
      archivedAt: null,
      snoozedAt: null,
      snoozedUntil: null,
      lastSnoozeWakeAt: wokeAt,
      wokeAt,
      lastActivityAt: "2026-12-03T11:30:00.000Z",
      updatedAt: "2026-12-03T12:04:00.050Z",
      epoch: "e",
      appliedSeq: 12,
      cardSeq: 3,
      unread: false,
    } as ThreadCard;

    // Card with manual unsnooze or host-dismissed wake: lastSnoozeWakeAt stays set, wokeAt omitted.
    const remoteManualUnsnoozeCard = {
      ...remoteTimerWokeCard,
      id: "thr-r-manual-unsnooze",
      title: "Remote manual unsnooze",
      wokeAt: undefined,
      cardSeq: 5,
    } as ThreadCard;

    // Card with expired snoozedUntil + unread completion updating after wokeAt.
    const remoteExpiredUnreadCard = {
      ...remoteTimerWokeCard,
      id: "thr-r-expired-unread",
      title: "Remote expired unread",
      snoozedAt: "2026-12-03T11:20:00.000Z",
      snoozedUntil: "2026-12-03T12:03:00.000Z",
      lastSnoozeWakeAt: null,
      wokeAt: undefined,
      lastActivityAt: "2026-12-03T12:04:30.000Z",
      updatedAt: "2026-12-03T12:04:30.000Z",
      unread: true,
      cardSeq: 4,
    } as ThreadCard;

    const timerWokeThread = projectRemoteCard(remoteTimerWokeCard);
    const expiredUnreadThread = projectRemoteCard(remoteExpiredUnreadCard);
    const manualUnsnoozeThread = projectRemoteCard(remoteManualUnsnoozeCard);

    expect(resolveThreadListV2WokeAt(timerWokeThread, { now: NOW })).toBe(wokeAt);
    expect(resolveThreadListV2WokeAt(expiredUnreadThread, { now: NOW })).toBe(
      "2026-12-03T12:03:00.000Z",
    );
    expect(resolveThreadListV2WokeAt(manualUnsnoozeThread, { now: NOW })).toBeNull();

    const layout = buildThreadListV2Items({
      threads: [timerWokeThread, expiredUnreadThread],
      environmentId: null,
      searchQuery: "",
      settlementEnvironmentIds: new Set([ENV_ID]),
      snoozeEnvironmentIds: new Set([ENV_ID]),
      now: NOW,
    });
    expect(layout.priorityCount).toBe(2);
    const listItems = buildThreadListV2ListItems({
      items: layout.items,
      pendingTasks: [],
      priorityCount: layout.priorityCount,
      snoozeLabelNow: NOW,
    });
    const timerRowEntry = listItems.find(
      (entry) => entry.type === "v2-thread" && entry.item.thread.id === timerWokeThread.id,
    );
    expect(timerRowEntry?.type).toBe("v2-thread");
    if (timerRowEntry?.type !== "v2-thread") throw new Error("expected v2-thread");
    expect(timerRowEntry.item.wokeAt).toBe(wokeAt);

    const rowEl = mount(
      <ThreadListV2Row
        thread={timerWokeThread}
        variant={timerRowEntry.item.variant}
        hasQueuedMessages={timerRowEntry.hasQueuedMessages}
        snoozed={timerRowEntry.item.snoozed}
        pinned={timerRowEntry.item.pinned}
        wokeAt={timerRowEntry.item.wokeAt}
        lift={timerRowEntry.item.lift}
        timeLabel={timerRowEntry.timeLabel}
        snoozePresetMinute="2026-12-03T12:05"
        project={null}
        providers={undefined}
        providerInstance={null}
        environmentLabel={timerWokeThread.source.remoteMachine?.name ?? null}
        {...noopRowCallbacks}
      />,
    );

    // Bold "Woke" + bell.badge + no "Manage this thread on …" footer.
    expect(rowEl.textContent).toContain("Woke");
    expect(rowEl.textContent).not.toContain("Manage this thread on");
    const dismissBtn = rowEl.querySelector('button[aria-label="Dismiss Woke notification"]');
    expect(dismissBtn).not.toBeNull();
    expect(dismissBtn?.querySelector('[data-symbol="bell.badge"]')).not.toBeNull();
    expect(dismissBtn?.querySelector("span.font-goat-bold")?.textContent).toBe("Woke");

    // 1. Tapping "Dismiss Woke notification" visits with wokeAt.
    act(() => {
      (dismissBtn as HTMLButtonElement).click();
    });
    expect(mocks.visitCalls).toEqual([
      {
        environmentId: ENV_ID,
        threadId: timerWokeThread.id,
        visitedAt: wokeAt,
      },
    ]);

    // 2. Swipe exposes ONLY "Read" and marks remote read.
    mocks.visitCalls = [];
    const wokeSwipe = mocks.swipeableProps.find(
      (p) => p.threadKey === `${ENV_ID}:${timerWokeThread.id}`,
    );
    expect(wokeSwipe?.primaryAction.label).toBe("Read");
    expect(wokeSwipe?.secondaryAction).toBeNull();
    act(() => {
      wokeSwipe?.primaryAction.onPress();
    });
    expect(mocks.visitCalls).toEqual([
      expect.objectContaining({
        environmentId: ENV_ID,
        threadId: timerWokeThread.id,
      }),
    ]);

    // 3. Long-press menu exposes ["copy-thread", "mark-read", "copy-thread-id"] and triggers mark-read.
    mocks.visitCalls = [];
    const wokeMenuEntry = Array.from(mocks.menuActionsByLabel.entries()).find(([label]) =>
      label.includes("Remote timer woke"),
    );
    expect(wokeMenuEntry?.[1].map((a) => a.id)).toEqual([
      "copy-thread",
      "mark-read",
      "copy-thread-id",
    ]);
    const wokeMenuPress = mocks.menuPressByLabel.get(wokeMenuEntry![0]);
    act(() => {
      wokeMenuPress?.({ nativeEvent: { event: "mark-read" } });
    });
    expect(mocks.visitCalls).toEqual([
      expect.objectContaining({
        environmentId: ENV_ID,
        threadId: timerWokeThread.id,
      }),
    ]);

    // 4. Priority header "Mark all as read" includes the woken remote row and restores on host refusal.
    mocks.visitCalls = [];
    const headerRows = [
      {
        thread: timerWokeThread,
        variant: "card" as const,
        snoozed: false,
        pinned: false,
        wokeAt,
        timeLabel: timerRowEntry.timeLabel,
        hasQueuedMessages: false,
        isLast: true,
      },
    ];
    const released: string[][] = [];
    const restored: string[] = [];
    const headerEl = mount(
      <ThreadListV2PriorityHeader
        rows={headerRows}
        foldedUnseen={[]}
        onRelease={(keys) => released.push([...keys])}
        onRestore={(key) => restored.push(key)}
      />,
    );
    const markAllBtn = Array.from(headerEl.querySelectorAll("button")).find(
      (b) => b.textContent === "Mark all as read",
    );
    expect(markAllBtn).toBeDefined();
    expect(markAllBtn?.disabled).toBe(false);

    await act(async () => {
      markAllBtn?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(released).toEqual([[`${ENV_ID}:${timerWokeThread.id}`]]);
    expect(mocks.visitCalls.map((c) => c.threadId)).toEqual([timerWokeThread.id]);
    expect(restored).toEqual([]);

    mocks.visitCalls = [];
    mocks.visitShouldFailRemote = true;
    await act(async () => {
      markAllBtn?.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(restored).toEqual([`${ENV_ID}:${timerWokeThread.id}`]);
  });
});
