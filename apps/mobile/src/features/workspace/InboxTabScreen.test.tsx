// @vitest-environment jsdom
import { EnvironmentId, ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import { NativeWorkspaceTabActivityContext } from "../../native/v5-workspace-context";
import { WorkspaceTabsContext } from "./workspace-tabs-context";
import { initialWorkspaceTabsState } from "./workspace-tabs-state";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native-svg", () => ({ default: () => null, Path: () => null }));
vi.mock("uniwind", () => ({ withUniwind: <T,>(component: T) => component }));
const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  selectDetail: vi.fn(),
  skip: vi.fn(),
  retry: vi.fn(),
  onRespond: vi.fn(),
  onSubmit: vi.fn(),
  onAnswerDecision: vi.fn(),
  summaryAtom: Symbol("summaryAtom"),
  pendingFeed: false,
  pendingAtom: Symbol("pendingFeed"),
  threadShellsAtom: Symbol("threadShellsAtom"),
  summaryCount: 0,
  threadShells: [] as Array<Record<string, unknown>>,
  workspaceEnvironments: [] as Array<Record<string, unknown>>,
  inboxState: { loadingRefs: [], errors: [], unlistedApprovals: 0 } as {
    loadingRefs: ScopedThreadRef[];
    errors: Array<{ ref: ScopedThreadRef; message: string; code?: string }>;
    unlistedApprovals: number;
    overflowRefs?: ScopedThreadRef[];
  },
  queue: [] as Array<Record<string, unknown>>,
  errorsById: {} as Record<string, string>,
  savedConnectionsById: {} as Record<string, { readonly environmentLabel: string }>,
}));

vi.mock("../../components/ui/Chip", () => ({
  Chip: (props: {
    label: string;
    leadingContent?: ReactNode;
    selected?: boolean;
    glass?: boolean;
    trailingIcon?: string;
    maxFontSizeMultiplier?: number;
  }) => (
    <span
      data-chip-glass={String(props.glass)}
      data-chip-selected={String(props.selected)}
      data-font-scale={props.maxFontSizeMultiplier}
    >
      {props.leadingContent}
      {props.label}
      <span data-symbol={props.trailingIcon} />
    </span>
  ),
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  Modal: (props: { visible?: boolean; children?: ReactNode }) =>
    props.visible ? <div data-testid="fleet-modal">{props.children}</div> : null,
  View: (props: { children?: ReactNode; testID?: string; className?: string }) => (
    <div data-testid={props.testID} className={props.className}>
      {props.children}
    </div>
  ),
  ScrollView: (props: {
    children?: ReactNode;
    testID?: string;
    contentOffset?: { y: number };
    onScroll?: (event: { nativeEvent: { contentOffset: { y: number } } }) => void;
  }) => (
    <div data-testid={props.testID} data-offset={props.contentOffset?.y}
      onScroll={() => props.onScroll?.({ nativeEvent: { contentOffset: { y: 128 } } })}>
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    accessibilityRole?: string;
    accessibilityState?: { selected?: boolean; expanded?: boolean };
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      role={props.accessibilityRole}
      aria-selected={props.accessibilityState?.selected}
      aria-expanded={props.accessibilityState?.expanded}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: <T,>(props: {
    data: ReadonlyArray<T>;
    keyExtractor: (item: T) => string;
    renderItem: (info: { item: T; index: number }) => ReactNode;
  }) => (
    <div data-testid="legend-list">
      {props.data.map((item, index) => (
        <div key={props.keyExtractor(item)}>{props.renderItem({ item, index })}</div>
      ))}
    </div>
  ),
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 20, left: 0 }),
}));
vi.mock("@react-navigation/native", () => ({
  useIsFocused: () => true,
  useNavigation: () => ({ isFocused: () => true, navigate: mocks.navigate }),
}));
vi.mock("expo-haptics", () => ({
  notificationAsync: async () => {},
  NotificationFeedbackType: { Success: "success" },
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: symbol) => {
    if (atom === mocks.pendingAtom) return mocks.pendingFeed;
    if (atom === mocks.threadShellsAtom) return mocks.threadShells;
    return { count: mocks.summaryCount, refs: [] };
  },
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string; tabular?: boolean }) => (
    <span data-testid={props.testID} data-tabular={props.tabular ? "true" : undefined}>
      {props.children}
    </span>
  ),
  AppTextInput: (props: { value?: string; onChangeText?: (value: string) => void }) => (
    <input
      value={props.value ?? ""}
      onChange={(event) => props.onChangeText?.(event.currentTarget.value)}
    />
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress?: () => void }) => (
    <button type="button" onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));
vi.mock("../../components/ui/GlassSurface", () => ({
  GlassSurface: (props: { children?: ReactNode }) => <div>{props.children}</div>,
}));
vi.mock("../../i18n/I18nProvider", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));
vi.mock("../../components/ProjectFavicon", () => ({ ProjectFavicon: () => null }));
vi.mock("../goat-bot/useMobileBotRoster", () => ({ useMobileBotRoster: () => ({ listedBots: [] }) }));
vi.mock("../goat-bot/GoatBotFace", () => ({ GoatBotFaceAvatar: () => null }));
vi.mock("../../state/entities", () => ({
  useThreadShell: (ref: ScopedThreadRef | null) => mocks.threadShells.find((s) =>
    s.environmentId === ref?.environmentId && s.id === ref?.threadId) ?? null,
  useProject: () => null,
}));
vi.mock("../../state/threads", () => ({
  decisionInbox: { summaryAtom: mocks.summaryAtom },
  pendingDecisionFeedAtom: mocks.pendingAtom,
  environmentThreadShells: { threadShellsAtom: mocks.threadShellsAtom },
}));
vi.mock("../../state/workspace", () => ({
  useWorkspaceState: () => ({ environments: mocks.workspaceEnvironments }),
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useSavedRemoteConnection: (id: EnvironmentId | null) =>
    id ? (mocks.savedConnectionsById[String(id)] ?? null) : null,
  useSavedRemoteConnections: () => ({
    savedConnectionsById: mocks.savedConnectionsById,
  }),
}));
vi.mock("../decisions/DecisionDurableCard", () => ({
  DecisionDurableCard: (props: { item: { decision: { title: string } }; disabled?: boolean }) => (
    <div data-testid="decision-card" data-disabled={String(Boolean(props.disabled))}>
      {props.item.decision.title}
    </div>
  ),
}));
vi.mock("../decisions/decisionInboxSideChat", () => ({
  useDecisionInboxSideChat: () => ({}),
}));
vi.mock("../decisions/useDecisionInbox", () => ({
  useDecisionInboxSessionState: () => ({ errorsById: mocks.errorsById, busyById: {} }),
  useDecisionInbox: () => ({
    state: mocks.inboxState,
    queue: mocks.queue,
    current: mocks.queue[0] ?? null,
    position: mocks.queue.length > 0 ? 1 : 0,
    paused: false,
    responding: false,
    drafts: {},
    answers: null,
    canOperateThread: true,
    error: null,
    skip: mocks.skip,
    retry: mocks.retry,
    onRespond: mocks.onRespond,
    onSubmit: mocks.onSubmit,
    onAnswerDecision: mocks.onAnswerDecision,
    onChangeDecisionDraft: vi.fn(),
    decisionDraft: "",
    onSelectOption: vi.fn(),
    onChangeCustomAnswer: vi.fn(),
  }),
}));
vi.mock("../settings/settings-navigation", () => ({
  openSettings: vi.fn(),
}));
vi.mock("../showcase/mobilePreviewDemo", () => ({
  dismissMobileDemoInboxItem: vi.fn(),
  isMobilePreviewDemoAllowed: () => false,
  useMobilePreviewDemoState: () => ({ enabled: false, inbox: [], accountName: "G" }),
}));
vi.mock("../threads/HumanHandoffCard", () => ({
  HumanHandoffCard: (props: { handoff?: { title?: string; computerUseForeground?: { target?: string } } }) => (
    <div
      data-testid="handoff-card"
      data-target={props.handoff?.computerUseForeground?.target ?? "browser"}
    >
      {props.handoff?.title ?? "Handoff"}
    </div>
  ),
}));
vi.mock("../threads/SecretRequestCard", () => ({
  SecretRequestCard: (props: { projectedItem: { item: { label?: string } } }) => (
    <div data-testid="secret-request-card">{props.projectedItem.item.label ?? "Secret"}</div>
  ),
}));
vi.mock("../threads/PendingApprovalCard", () => ({
  PendingApprovalCard: (props: { approval: { appName?: string } }) => (
    <div data-testid="approval-card">{props.approval.appName ?? "Approval"}</div>
  ),
}));
vi.mock("../threads/PendingUserInputBody", () => ({
  PendingUserInputBody: () => <div data-testid="user-input-body" />,
}));
vi.mock("./AccountMenuPopover", () => ({
  AccountAvatarButton: () => <button type="button">G</button>,
}));
vi.mock("./useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => mocks.selectDetail,
}));
vi.mock("./WorkspaceBotGlyph", () => ({
  WorkspaceBotGlyph: () => null,
}));
vi.mock("./WorkspaceMuseDock", () => ({
  museDockBottomClearance: () => 96,
}));

const { InboxTabScreen, INLINE_APPROVAL_UNDO_MS } = await import("./InboxTabScreen");
const { resetFleetUiState, selectFleetMachine } = await import("../fleet/fleetModel");
Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("InboxTabScreen 30-machine Grouped Inbox", () => {
  beforeEach(() => {
    resetFleetUiState();
    vi.useRealTimers();
    mocks.navigate.mockReset();
    mocks.selectDetail.mockReset();
    mocks.onRespond.mockReset();
    mocks.onSubmit.mockReset();
    mocks.onAnswerDecision.mockReset();
    mocks.summaryCount = 0;
    mocks.inboxState = { loadingRefs: [], errors: [], unlistedApprovals: 0 };
    mocks.threadShells = [];
    mocks.queue = [];
    mocks.savedConnectionsById = {
      "env-mac": { environmentLabel: "Mac Studio" },
      "env-linux": { environmentLabel: "Linux Box" },
      "env-mini": { environmentLabel: "Mac mini" },
    };
  });

  it("shows a renamed thread in a mounted group even when the request still carries its old title", () => {
    const ref = { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("job") };
    mocks.queue = [{ id: "ask", ref, kind: "decision", routing: { routedTo: "person", threadTitle: "Before" },
      decision: { title: "Choose channel" } }];
    const host = document.createElement("div");
    const root = createRoot(host);
    const draw = () => act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
    try {
      draw();
      expect(host.textContent).toContain("Before");
      mocks.threadShells = [{ environmentId: ref.environmentId, id: ref.threadId, title: "After" }];
      draw();
      expect(host.textContent).toContain("After");
      expect(host.textContent).not.toContain("Before");
      expect(host.textContent).toContain("Choose channel");
    } finally {
      act(() => root.unmount());
    }
  });

  it("does not report empty while the selected machine reconnects before its feed", () => {
    mocks.workspaceEnvironments = [{ environmentId: "env-mac", isEnabled: true, connectionState: "reconnecting" }];
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
    try {
      expect(host.textContent).not.toContain("Nothing needs you");
      expect(host.textContent).toContain("Loading requests");
      mocks.pendingFeed = true;
      mocks.workspaceEnvironments = [{ environmentId: "env-mac", isEnabled: true, connectionState: "connected" }];
      act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
      expect(host.textContent).toContain("Loading requests");
      mocks.pendingFeed = false;
      mocks.workspaceEnvironments = [];
      act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
      expect(host.textContent).toContain("Nothing needs you");
    } finally {
      mocks.workspaceEnvironments = [];
      mocks.pendingFeed = false;
      act(() => root.unmount());
    }
  });

  it("renders Grouped Inbox by default with machine groups, kind filters, and Focus toggle", () => {
    mocks.summaryCount = 2;
    mocks.queue = [];
    const headerHost = document.createElement("div");
    const headerRoot = createRoot(headerHost);
    act(() => {
      headerRoot.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });
    // Owner report 2026-12-04: one shared tab header on Bots, Threads, Inbox and Library.
    const header = headerHost.querySelector('[data-testid="workspace-tab-header"]');
    expect(header?.querySelector('[data-testid="workspace-tab-header-leading"] button')).not.toBeNull();
    expect(
      header?.querySelector('[data-testid="workspace-tab-header-title"]')?.textContent,
    ).toContain("Inbox");
    expect(
      header?.querySelector('[data-testid="workspace-tab-header-title"] [data-testid="inbox-header-badge"]'),
    ).not.toBeNull();
    expect(
      header?.querySelector(
        '[data-testid="workspace-tab-header-trailing"] button[aria-label="Decision history"]',
      ),
    ).not.toBeNull();
    act(() => headerRoot.unmount());

    mocks.summaryCount = 2;
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: { requestId: "req-1", appName: "Allow deploy", requestKind: "command" },
      },
      {
        id: "item-2",
        kind: "decision",
        ref: { environmentId: EnvironmentId.make("env-linux"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "DB bot" },
        decision: { title: "Pick queue backend" },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    let offset = 0;
    const render = (active: boolean) => act(() => root.render(
      <WorkspaceTabsContext value={{
        state: initialWorkspaceTabsState("inbox"), dispatch: vi.fn(), settingsOpen: false,
        isTabActive: () => active, bottomClearance: 0,
        getScrollOffset: () => offset, recordScrollOffset: (_, next) => { offset = next; },
      }}>
        <NativeWorkspaceTabActivityContext value={{ active, isActive: () => active }}>
          <InboxTabScreen onOpenAccountMenu={() => {}} />
        </NativeWorkspaceTabActivityContext>
      </WorkspaceTabsContext>,
    ));
    render(true);

    // Grouped view is default and groups items by machine
    expect(host.querySelector('[data-testid="inbox-grouped-list"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="inbox-group-env-mac"]')?.textContent).toContain(
      "Mac Studio",
    );
    expect(host.querySelector('[data-testid="inbox-group-env-linux"]')?.textContent).toContain(
      "Linux Box",
    );
    expect(host.querySelector('[data-testid="inbox-machine-pill"]')?.textContent).toContain(
      "All machines",
    );
    act(() => selectFleetMachine(EnvironmentId.make("env-linux")));
    expect(host.querySelector('[data-testid="inbox-machine-pill"]')?.textContent).toContain(
      "Linux Box",
    );
    expect(host.querySelector('[data-testid="inbox-group-env-mac"]')).toBeNull();
    expect(host.querySelector('[data-testid="inbox-group-env-linux"]')).not.toBeNull();
    act(() => selectFleetMachine(null));

    // Kind filter narrows grouped queue
    const decisionFilter = host.querySelector(
      '[data-testid="inbox-filter-decision"]',
    ) as HTMLButtonElement;
    act(() => {
      decisionFilter.click();
    });
    expect(host.querySelector('[data-testid="approval-card"]')).toBeNull();

    act(() => host.querySelector("[data-offset]")?.dispatchEvent(new Event("scroll")));
    render(false);
    expect(host.querySelector('[data-testid="inbox-grouped-list"]')).toBeNull();
    render(true);
    expect(host.querySelector('[data-testid="inbox-filter-decision"]')?.getAttribute("aria-selected")).toBe("true");
    expect(host.querySelector("[data-offset]")?.getAttribute("data-offset")).toBe("128");

    // Reset to All and toggle Focus mode -> hides grouped list below focus card
    const allFilter = host.querySelector('[data-testid="inbox-filter-all"]') as HTMLButtonElement;
    act(() => {
      allFilter.click();
    });
    const focusMode = host.querySelector('[data-testid="inbox-mode-focus"]') as HTMLButtonElement;
    act(() => {
      focusMode.click();
    });
    expect(host.querySelector('[data-testid="inbox-grouped-list"]')).toBeNull();
    expect(host.querySelector('[data-testid="approval-card"]')).not.toBeNull();

    act(() => root.unmount());
  });

  it("collapses multiple unreachable machines into one banner and expands on tap", () => {
    mocks.inboxState = {
      loadingRefs: [],
      errors: [
        {
          ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
          message: "Mac Studio timeout",
        },
        {
          ref: { environmentId: EnvironmentId.make("env-linux"), threadId: ThreadId.make("t-2") },
          message: "Linux Box unreachable",
        },
        {
          ref: { environmentId: EnvironmentId.make("env-mini"), threadId: ThreadId.make("t-3") },
          message: "Mac mini asleep",
        },
      ],
      unlistedApprovals: 0,
    };

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    const banner = host.querySelector('[data-testid="inbox-unreachable-banner"]');
    expect(banner?.textContent).toContain("3 machines unreachable · View");
    // Collapsed by default so individual error cards don't stack
    expect(banner?.textContent).not.toContain("Mac Studio timeout");

    const toggle = host.querySelector(
      '[data-testid="inbox-unreachable-toggle"]',
    ) as HTMLButtonElement;
    act(() => {
      toggle.click();
    });
    expect(banner?.textContent).toContain("Mac Studio timeout");
    expect(banner?.textContent).toContain("Linux Box unreachable");
    expect(banner?.textContent).toContain("Mac mini asleep");

    act(() => root.unmount());
  });

  it("opens an overflow row on the owning machine without a detail subscription", () => {
    const ref = { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("goat2-remote:peer:overflow-task") };
    mocks.inboxState = { ...mocks.inboxState, overflowRefs: [ref] };
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
    expect(host.textContent).toContain("overflow-task");
    const button = [...host.querySelectorAll("button")].find((el) => el.textContent === "Open thread");
    expect(button).toBeDefined();
    act(() => button!.click());
    expect(mocks.selectDetail).toHaveBeenCalledWith({ name: "Thread", params: ref });
    act(() => root.unmount());
  });

  it("shows an outdated remote without expanding a banner and removes it when resolved", () => {
    mocks.queue = [{
      id: "local-item", kind: "approval",
      ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
      routing: { routedTo: "person", threadTitle: "Local thread" },
      request: { requestId: "req-1", appName: "Local approval", requestKind: "command" },
    }];
    mocks.inboxState = {
      loadingRefs: [],
      errors: [{ ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("goat2-remote:peer-1:t-1") }, message: "old", code: "remote_outdated" }],
      unlistedApprovals: 0,
    };
    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
    expect(host.textContent).toContain("Update GOAT 2 on peer-1");
    expect(host.textContent).toContain("Local approval");
    expect(host.querySelector('[data-testid="inbox-unreachable-banner"]')).toBeNull();
    mocks.inboxState = { loadingRefs: [], errors: [], unlistedApprovals: 0 };
    act(() => root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />));
    expect(host.textContent).not.toContain("Update GOAT 2 on peer-1");
    act(() => root.unmount());
  });

  it("renders non-blocking skeleton placeholders instead of a blocking spinner while loading", () => {
    mocks.inboxState = {
      loadingRefs: [
        { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
      ],
      errors: [],
      unlistedApprovals: 0,
    };

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    expect(host.querySelector('[data-testid="inbox-loading-skeleton"]')).not.toBeNull();
    expect(host.textContent).toContain("Loading requests…");

    act(() => root.unmount());
  });

  it("expands grouped rows in place as a single-open accordion with secondary Open thread link", () => {
    mocks.summaryCount = 2;
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: {
          requestId: "req-1",
          appName: "Allow deploy",
          detail: "pnpm release --dry-run",
          requestKind: "command",
        },
      },
      {
        id: "item-2",
        kind: "decision",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "DB bot" },
        decision: { title: "Pick queue backend" },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    // Collapsed by default: no expanded card and no primary "Open" button on collapsed rows
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-1"]')).toBeNull();
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-2"]')).toBeNull();

    // Tap row 1 -> expands row 1 in place with command preview + secondary Open thread link
    const row1 = host.querySelector('[data-testid="inbox-group-row-item-1"]') as HTMLButtonElement;
    act(() => {
      row1.click();
    });
    const expanded1 = host.querySelector('[data-testid="inbox-group-expanded-item-1"]');
    expect(expanded1).not.toBeNull();
    expect(expanded1?.textContent).toContain("pnpm release --dry-run");
    expect(expanded1?.textContent).toContain("Allow once");
    expect(expanded1?.textContent).toContain("Decline");
    // The command sits on a flat recessed tray inside the card, never a second bordered card (PHIL-01).
    const detailTray = host.querySelector('[data-testid="inbox-approval-detail-item-1"]');
    expect(detailTray?.textContent).toContain("pnpm release --dry-run");
    expect(detailTray?.className.split(/\s+/)).not.toContain("border");
    expect(detailTray?.className).not.toMatch(/\bborder-border\b/);

    // Secondary Open thread link navigates to thread
    const openLink = host.querySelector(
      '[data-testid="inbox-inline-open-thread-item-1"]',
    ) as HTMLButtonElement;
    expect(openLink).not.toBeNull();
    act(() => {
      openLink.click();
    });
    expect(mocks.selectDetail).toHaveBeenCalledWith({
      name: "Thread",
      params: { environmentId: "env-mac", threadId: "t-1" },
    });

    // Single-open accordion: tapping row 2 collapses row 1 and expands row 2
    const row2 = host.querySelector('[data-testid="inbox-group-row-item-2"]') as HTMLButtonElement;
    act(() => {
      row2.click();
    });
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-1"]')).toBeNull();
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-2"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="decision-card"]')?.textContent).toContain(
      "Pick queue backend",
    );

    // Tapping already-expanded row 2 collapses it
    act(() => {
      row2.click();
    });
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-2"]')).toBeNull();

    act(() => root.unmount());
  });

  it("stages inline Approve/Decline with a real Undo window, auto-expands the next item, and commits on expiry", () => {
    vi.useFakeTimers();
    mocks.summaryCount = 2;
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: {
          requestId: "req-1",
          appName: "Allow deploy",
          detail: "git push origin main",
          requestKind: "command",
        },
      },
      {
        id: "item-2",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "Build bot" },
        request: {
          requestId: "req-2",
          appName: "Allow test run",
          detail: "pnpm test",
          requestKind: "command",
        },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    // Expand row 1 and tap Approve -> collapses into "Approved · Undo" and auto-expands row 2
    const row1 = host.querySelector('[data-testid="inbox-group-row-item-1"]') as HTMLButtonElement;
    act(() => {
      row1.click();
    });
    const approveBtn = host.querySelector(
      '[data-testid="inbox-inline-approve-item-1"]',
    ) as HTMLButtonElement;
    act(() => {
      approveBtn.click();
    });

    expect(host.querySelector('[data-testid="inbox-inline-undo-item-1"]')?.textContent).toContain(
      "Approved · Undo",
    );
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-2"]')).not.toBeNull();
    expect(mocks.onRespond).not.toHaveBeenCalled();

    // Tap Undo within the window -> cancels dispatch and re-expands row 1
    const undoBtn = host.querySelector(
      '[data-testid="inbox-inline-undo-button-item-1"]',
    ) as HTMLButtonElement;
    act(() => {
      undoBtn.click();
    });
    act(() => {
      vi.advanceTimersByTime(INLINE_APPROVAL_UNDO_MS + 100);
    });
    expect(mocks.onRespond).not.toHaveBeenCalled();
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-1"]')).not.toBeNull();

    // Now tap Decline and let the undo window elapse -> dispatches real onRespond("req-1", "decline")
    const declineBtn = host.querySelector(
      '[data-testid="inbox-inline-decline-item-1"]',
    ) as HTMLButtonElement;
    act(() => {
      declineBtn.click();
    });
    expect(host.querySelector('[data-testid="inbox-inline-undo-item-1"]')?.textContent).toContain(
      "Declined · Undo",
    );
    act(() => {
      vi.advanceTimersByTime(INLINE_APPROVAL_UNDO_MS);
    });
    expect(mocks.onRespond).toHaveBeenCalledOnce();
    expect(mocks.onRespond).toHaveBeenCalledWith("req-1", "decline", {
      itemId: "item-1",
      allowUnfocused: true,
    });

    act(() => root.unmount());
    vi.useRealTimers();
  });

  it("disables auto-expanded next decision during undo window and shows errorsById on collapsed rows", () => {
    vi.useFakeTimers();
    mocks.summaryCount = 2;
    mocks.errorsById = { "item-1": "Approval request expired on host." };
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: {
          requestId: "req-1",
          appName: "Allow deploy",
          detail: "git push origin main",
          requestKind: "command",
        },
      },
      {
        id: "item-2",
        kind: "decision",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "Planner" },
        decision: { title: "Pick storage engine" },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    // Collapsed row 1 still surfaces its session error alert visibly.
    expect(host.querySelector('[data-testid="inbox-inline-error-item-1"]')?.textContent).toBe(
      "Approval request expired on host.",
    );

    // Expanding row 1 and staging Approve auto-expands decision row 2 while disabling its inputs
    // until current advances to item-2 (prevents dropped/misrouted choices during undo window).
    act(() => {
      (host.querySelector('[data-testid="inbox-group-row-item-1"]') as HTMLButtonElement).click();
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-approve-item-1"]') as HTMLButtonElement
      ).click();
    });
    const nextDecisionCard = host.querySelector('[data-testid="decision-card"]');
    expect(nextDecisionCard).not.toBeNull();
    expect(nextDecisionCard?.getAttribute("data-disabled")).toBe("true");

    act(() => root.unmount());
    mocks.errorsById = {};
    vi.useRealTimers();
  });

  it("keeps independent 3.5s undo timers for rapid Row 1 + Row 2 approvals and commits both cleanly", () => {
    vi.useFakeTimers();
    mocks.summaryCount = 2;
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: {
          requestId: "req-1",
          appName: "Allow deploy",
          detail: "git push origin main",
          requestKind: "command",
        },
      },
      {
        id: "item-2",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "Build bot" },
        request: {
          requestId: "req-2",
          appName: "Allow test run",
          detail: "pnpm test",
          requestKind: "command",
        },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    // Expand Row 1 and approve -> Row 1 staged, Row 2 auto-expanded
    act(() => {
      (host.querySelector('[data-testid="inbox-group-row-item-1"]') as HTMLButtonElement).click();
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-approve-item-1"]') as HTMLButtonElement
      ).click();
    });
    expect(host.querySelector('[data-testid="inbox-inline-undo-item-1"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-2"]')).not.toBeNull();

    // 1 second later, decline Row 2 -> BOTH rows show independent undo banners, neither committed yet
    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-decline-item-2"]') as HTMLButtonElement
      ).click();
    });
    expect(host.querySelector('[data-testid="inbox-inline-undo-item-1"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="inbox-inline-undo-item-2"]')).not.toBeNull();
    expect(mocks.onRespond).not.toHaveBeenCalled();

    // After 2.5s more (3.5s total for Row 1): Row 1 commits, Row 2 still in undo window
    act(() => {
      vi.advanceTimersByTime(INLINE_APPROVAL_UNDO_MS - 1_000);
    });
    expect(mocks.onRespond).toHaveBeenCalledTimes(1);
    expect(mocks.onRespond).toHaveBeenNthCalledWith(1, "req-1", "accept", {
      itemId: "item-1",
      allowUnfocused: true,
    });
    expect(host.querySelector('[data-testid="inbox-inline-undo-item-2"]')).not.toBeNull();

    // After 1s more (3.5s total for Row 2): Row 2 commits independently
    act(() => {
      vi.advanceTimersByTime(1_000);
    });
    expect(mocks.onRespond).toHaveBeenCalledTimes(2);
    expect(mocks.onRespond).toHaveBeenNthCalledWith(2, "req-2", "decline", {
      itemId: "item-2",
      allowUnfocused: true,
    });

    act(() => root.unmount());
    vi.useRealTimers();
  });

  it("cancels only Row 1 on Undo while Row 2 keeps its independent timer and commits", () => {
    vi.useFakeTimers();
    mocks.summaryCount = 2;
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: {
          requestId: "req-1",
          appName: "Allow deploy",
          detail: "git push origin main",
          requestKind: "command",
        },
      },
      {
        id: "item-2",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "Build bot" },
        request: {
          requestId: "req-2",
          appName: "Allow test run",
          detail: "pnpm test",
          requestKind: "command",
        },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    act(() => {
      (host.querySelector('[data-testid="inbox-group-row-item-1"]') as HTMLButtonElement).click();
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-approve-item-1"]') as HTMLButtonElement
      ).click();
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-decline-item-2"]') as HTMLButtonElement
      ).click();
    });

    // Undo Row 1 only
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-undo-button-item-1"]') as HTMLButtonElement
      ).click();
    });
    expect(host.querySelector('[data-testid="inbox-group-expanded-item-1"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="inbox-inline-undo-item-2"]')).not.toBeNull();

    // Advance past undo window -> ONLY Row 2 commits
    act(() => {
      vi.advanceTimersByTime(INLINE_APPROVAL_UNDO_MS + 100);
    });
    expect(mocks.onRespond).toHaveBeenCalledTimes(1);
    expect(mocks.onRespond).toHaveBeenCalledWith("req-2", "decline", {
      itemId: "item-2",
      allowUnfocused: true,
    });

    act(() => root.unmount());
    vi.useRealTimers();
  });

  it("flushes all pending staged approvals on unmount/tab switch with allowUnfocused and zero double-dispatch", () => {
    vi.useFakeTimers();
    mocks.summaryCount = 2;
    mocks.queue = [
      {
        id: "item-1",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Release bot" },
        request: {
          requestId: "req-1",
          appName: "Allow deploy",
          detail: "git push origin main",
          requestKind: "command",
        },
      },
      {
        id: "item-2",
        kind: "approval",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "Build bot" },
        request: {
          requestId: "req-2",
          appName: "Allow test run",
          detail: "pnpm test",
          requestKind: "command",
        },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    act(() => {
      (host.querySelector('[data-testid="inbox-group-row-item-1"]') as HTMLButtonElement).click();
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-approve-item-1"]') as HTMLButtonElement
      ).click();
    });
    act(() => {
      (
        host.querySelector('[data-testid="inbox-inline-decline-item-2"]') as HTMLButtonElement
      ).click();
    });
    expect(mocks.onRespond).not.toHaveBeenCalled();

    // Unmount (same lifecycle as switching tabs when inboxVisible flips false)
    act(() => root.unmount());

    expect(mocks.onRespond).toHaveBeenCalledTimes(2);
    expect(mocks.onRespond).toHaveBeenNthCalledWith(1, "req-1", "accept", {
      itemId: "item-1",
      allowUnfocused: true,
    });
    expect(mocks.onRespond).toHaveBeenNthCalledWith(2, "req-2", "decline", {
      itemId: "item-2",
      allowUnfocused: true,
    });

    // Advancing timers after flush must NOT double-dispatch!
    act(() => {
      vi.advanceTimersByTime(INLINE_APPROVAL_UNDO_MS * 2);
    });
    expect(mocks.onRespond).toHaveBeenCalledTimes(2);
    vi.useRealTimers();
  });

  it("renders SecretRequestCard and desktop-aware HumanHandoffCard in Grouped and Focus views (U4)", () => {
    mocks.queue = [
      {
        id: "secret-1",
        kind: "secret",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-1") },
        routing: { routedTo: "person", threadTitle: "Deploy bot" },
        item: {
          id: "req-sec-1",
          type: "secret_request",
          label: "Deploy API Token",
          reason: "Needed for deploy",
          kind: "secret",
          status: "waiting",
        },
      },
      {
        id: "handoff-1",
        kind: "handoff",
        ref: { environmentId: EnvironmentId.make("env-mac"), threadId: ThreadId.make("t-2") },
        routing: { routedTo: "person", threadTitle: "Desktop bot" },
        handoff: {
          handoffId: "ho-desktop-1",
          title: "Approve macOS dialog",
          computerUseForeground: { purpose: "Approve dialog", target: "desktop" },
        },
      },
    ];

    const host = document.createElement("div");
    const root = createRoot(host);
    act(() => {
      root.render(<InboxTabScreen onOpenAccountMenu={() => {}} />);
    });

    // Grouped view shows "Secret" and "Desktop handoff" labels
    expect(host.textContent).toContain("Deploy API Token");
    expect(host.textContent).toContain("Desktop handoff");

    // Expanding secret row renders SecretRequestCard
    act(() => {
      (host.querySelector('[data-testid="inbox-group-row-secret-1"]') as HTMLButtonElement).click();
    });
    expect(host.querySelector('[data-testid="secret-request-card"]')?.textContent).toBe(
      "Deploy API Token",
    );

    // Expanding desktop handoff row renders HumanHandoffCard with desktop target
    act(() => {
      (host.querySelector('[data-testid="inbox-group-row-handoff-1"]') as HTMLButtonElement).click();
    });
    const handoffCard = host.querySelector('[data-testid="handoff-card"]');
    expect(handoffCard?.getAttribute("data-target")).toBe("desktop");

    act(() => root.unmount());
  });
});
