import "./goatBotNativeModules.testkit";
import "./mobileBotWorkSafeArea.testkit";
import { act, useEffect, useImperativeHandle, useRef, useState, type ReactNode, type Ref } from "react";
import { createRoot } from "react-dom/client";
import type { GoatBotRow } from "@goat2/client-runtime/goatBot";
import { BotThreadRow } from "@goat2/contracts";
import * as Schema from "effect/Schema";
import { expect, it, vi } from "vite-plus/test";
// Home lists the phone's saved and fleet computers; these tests do not look at them.
// S5c-C2: the bot model policy dock reads the session's goat2 methods; GoatBotScreen.modelDock.test covers it.
// The box's $ / @ / / suggestions read live machine state; this screen test does not need them.
// Find in chat has its own tests (features/conversation-find); the chat only places it.
vi.mock("../conversation-find/ConversationFind", () => ({
  BotConversationFind: () => null,
  botConversationFindKey: (environmentId: string, threadId: string) => `bot:${environmentId}:${threadId}`,
}));
vi.mock("../conversation-find/BotFindHeaderButton", () => ({
  BotFindHeaderButton: () => null,
  BotFindChipButton: () => null,
}));
vi.mock("./useGoatBotTriggerSources", () => ({ useGoatBotTriggerSources: () => null }));
vi.mock("./useGoatBotScreenModelPolicy", () => ({ useGoatBotScreenModelPolicy: () => ({ dock: null, holdsDraft: false, replacesBanner: false, captions: new Map(), locale: "en" }) }));
vi.mock("./useMobileBotComputers", () => ({ useMobileBotComputers: () => [] }));

vi.mock("../../state/session", () => ({ useEnvironmentScope: () => false }));
vi.mock("./GoatBotHeroFace", () => ({ GoatBotHeroFace: () => null }));
// A custom avatar loads over the Pen HTTP tunnel; these tests show no avatar picture.
vi.mock("./useMobileBotAvatarUri", () => ({ useMobileBotAvatarUri: () => null }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => false }));

const session = vi.hoisted(() => ({
  rows: [] as GoatBotRow[],
  canSend: true,
  onSend: vi.fn(() => true),
  notes: [] as Array<{ index: number; date: string | null; text: string }>,
  refresh: vi.fn(),
  // The home's reads: null while loading, "failed" when the read failed, and a failed refresh
  // that still holds an earlier read.
  routines: null as Read,
  tasks: null as Read,
  dispatch: vi.fn(),
  scrollToIndex: vi.fn(
    (_params: { index: number; viewPosition: number; viewOffset: number }) => {},
  ),
  homeKeys: [] as string[],
  // Home's entries the virtualized list has mounted; null mounts them all.
  window: null as null | string[],
  // The bot's computer: the selected environment and the session follow it together.
  connected: true,
}));
type Read =
  | null
  | "failed"
  | ReadonlyArray<object>
  | { readonly failedAfter: ReadonlyArray<object> }
  | { readonly refreshing: ReadonlyArray<object> };
// Editing a member from its chat reads secure storage and bot permissions; these tests do not.
vi.mock("./MobileNewBotNameRow", () => ({
  useMobileBotEditing: () => ({ nameRow: null, editSheet: null, openEdit: undefined }),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => null }));
// The chat reads Reduce Motion for its jump to unread; these suites do not stand in AccessibilityInfo.
vi.mock("../../lib/appState", () => ({
  useAppActive: () => true,
  useReduceMotionEnabled: () => false,
}));

vi.mock("react-native", () => ({
  AccessibilityInfo: {
    isScreenReaderEnabled: async () => false,
    addEventListener: () => ({ remove: () => {} }),
  },
  ActivityIndicator: () => null,
  StyleSheet: { hairlineWidth: 1 },
  // Views report where they sit, as native layout does once they mount.
  View: function View({
    children,
    onLayout,
  }: {
    children?: ReactNode;
    onLayout?: (event: { nativeEvent: { layout: { y: number } } }) => void;
  }) {
    useEffect(() => onLayout?.({ nativeEvent: { layout: { y: 240 } } }), [onLayout]);
    return <div>{children}</div>;
  },
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Modal: function Modal({
    children,
    visible,
    onDismiss,
  }: {
    children?: ReactNode;
    visible: boolean;
    onDismiss?: () => void;
  }) {
    const shown = useRef(visible);
    useEffect(() => {
      if (shown.current && !visible) onDismiss?.();
      shown.current = visible;
    }, [visible, onDismiss]);
    return visible ? <section aria-label="Work sheet">{children}</section> : null;
  },
  Alert: { alert: vi.fn() },
  Switch: () => null,
  Text: ({ children, className }: { children?: ReactNode; className?: string }) => (
    <span className={className}>{children}</span>
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
  }) => (
    <button onClick={onPress} disabled={disabled} aria-label={accessibilityLabel}>
      {children}
    </button>
  ),
  TextInput: ({
    value,
    onChangeText,
    accessibilityLabel,
    accessibilityState,
  }: {
    value?: string;
    onChangeText?: (text: string) => void;
    accessibilityLabel?: string;
    accessibilityState?: { disabled?: boolean };
  }) => (
    <textarea
      aria-label={accessibilityLabel}
      aria-disabled={accessibilityState?.disabled}
      value={value}
      onChange={(event) => onChangeText?.(event.currentTarget.value)}
    />
  ),
  Platform: { OS: "ios" },
  // Opening the home sheet from an event line puts the keyboard away first.
  Keyboard: { dismiss: () => {} },
  useWindowDimensions: () => ({ width: 393, height: 852 }),
}));
// The row menu is native; these tests do not open it.
vi.mock("./MobileBotRowMenu", () => ({
  MobileBotRowMenu: (props: { label: string; row?: ReactNode }) => (
    <>
      {props.row}
      <button aria-label={props.label} />
    </>
  ),
}));
vi.mock("../settings/appearance/AppearancePreferencesProvider", () => ({
  useAppearancePreferences: () => ({
    themeAppearance: "light",
    appearance: { baseFontSize: 16 },
  }),
}));
vi.mock("../../components/GoatWordmark", () => ({ GoatWordmark: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
// A message's long press menu is native; its bubble renders as is.
vi.mock("../../components/ui/Menu", () => ({
  Menu: (props: { children?: import("react").ReactNode }) => props.children,
}));
vi.mock("./useMobileGoatBotModel", () => ({ useMobileGoatBotModelMenu: () => null }));
vi.mock("./useMobileGoatBotMemberModel", () => ({ useMobileGoatBotMemberModelMenu: () => null }));
vi.mock("./GoatBotModelPill", () => ({ GoatBotModelPill: () => null }));
// The composer is GoatBotScreen.composer.test's; these rows need only its box and Send.
vi.mock("./GoatBotComposer", () => import("./goatBotComposerTestStub"));
vi.mock("./GoatBotComposerMenu", () => ({ GoatBotComposerMenu: () => null }));
// The header chip opens the home; it renders as a button here.
vi.mock("../../lib/copyTextWithHaptic", () => ({ tryCopyTextWithHaptic: async () => true }));
vi.mock("./GoatBotFace", () => ({
  GoatBotHeaderFace: (props: { title: string; onPress?: () => void }) =>
    props.onPress ? (
      <button aria-label={`Open ${props.title} home`} onClick={props.onPress}>
        {props.title}
      </button>
    ) : null,
  GoatBotFaceAvatar: () => null,
  GoatBotProgressFace: () => null,
}));
vi.mock("./GoatBotShimmerText", () => ({ GoatBotShimmerText: () => null }));
vi.mock("../../native/StackHeader", () => ({ NativeStackScreenOptions: () => null }));
// The native Markdown renderer cannot load under Vitest.
vi.mock("./GoatBotMarkdown", () => ({ GoatBotMarkdown: () => null }));
vi.mock("./GoatBotComposerAttachments", () => ({
  GoatBotAttachButton: () => null,
  goatBotAttachmentPick: () => async () => {},
  goatBotAttachmentPaste: () => async () => {},
  GoatBotAttachmentStrip: () => null,
  releaseGoatBotAttachments: () => {},
}));
type HomeListProps = {
  data: ReadonlyArray<{ key: string }>;
  renderItem: (info: { item: { key: string }; index: number }) => ReactNode;
  ref?: Ref<unknown>;
};
vi.mock("@legendapp/list/react-native", () => {
  // Home's list mounts the entries in session.window (all of them when null) and reports those
  // measured; scrolling to an entry mounts it, as the real list does.
  function HomeList(props: HomeListProps) {
    const [, setLayouts] = useState(0);
    const mounted = (key: string | undefined) =>
      key !== undefined && (session.window === null || session.window.includes(key));
    useImperativeHandle(props.ref, () => ({
      getState: () => ({
        data: props.data,
        sizeAtIndex: (index: number) => (mounted(props.data[index]?.key) ? 40 : undefined),
        positionAtIndex: (index: number) => index * 40,
      }),
      scrollToIndex: async (params: { index: number; viewPosition: number; viewOffset: number }) => {
        session.scrollToIndex(params);
        const key = props.data[params.index]?.key;
        if (session.window !== null && key !== undefined && !mounted(key))
          session.window = [...session.window, key];
        setLayouts((count) => count + 1);
      },
      scrollToOffset: async () => {},
    }));
    session.homeKeys = props.data.map((item) => item.key);
    return (
      <div>
        {props.data.map((item, index) =>
          mounted(item.key) ? <div key={item.key}>{props.renderItem({ item, index })}</div> : null,
        )}
      </div>
    );
  }
  return {
    LegendList: (
      props: {
        testID?: string;
        data?: ReadonlyArray<{ id: string }>;
        renderItem?: (info: { item: { id: string } }) => ReactNode;
      } & Record<string, unknown>,
    ) =>
      props.testID === "goat-bot-home-scroll" ? (
        <HomeList {...(props as unknown as HomeListProps)} />
      ) : (
        <div data-testid="goat-bot-chat-list" data-scrolls-to-top={String(props.scrollsToTop ?? true)}>
          {props.data?.map((item) => (
            <div key={item.id}>{props.renderItem?.({ item })}</div>
          ))}
        </div>
      ),
  };
});
vi.mock("@react-navigation/elements", async () => ({
  HeaderHeightContext: (await import("react")).createContext<number | undefined>(undefined),
}));
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ dispatch: session.dispatch }),
  StackActions: { push: (name: string, params: object) => ({ name, params }) },
}));
vi.mock("react-native-reanimated", () => ({
  default: { View: (props: { children?: unknown }) => props.children },
  useAnimatedStyle: (style: () => object) => style(),
}));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardAvoidingView: ({ children }: { children: ReactNode }) => <div>{children}</div>,
  useReanimatedKeyboardAnimation: () => ({ progress: { value: 0 } }),
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({ NativeScrollView: () => null }));
vi.mock("../settings/SettingsMemoryEntryPoints", () => ({ MemoryReportLink: () => null }));
vi.mock("../workspace/useSelectWorkspaceDetail", () => ({
  useSelectWorkspaceDetail: () => () => {},
}));
vi.mock("../../state/use-remote-environment-registry", () => ({
  useRemoteConnectionStatus: () => ({ connectedEnvironments: [] }),
  useRemoteEnvironmentConnected: () => false,
}));
vi.mock("./useMobileGoatBotHomeSettings", () => ({
  useMobileGoatBotHomeSettings: () => ({ moveTarget: null, error: null }),
}));
// GOAT Bot's steps are read from the thread state, which loads the environment runtime.
vi.mock("../../state/threads", async () => {
  const { Atom } = await import("effect/reactivity");
  const { EMPTY_ENVIRONMENT_THREAD_STATE } = await import("@goat2/client-runtime/state/threads");
  // A Bot chat reads its earlier-history pages (useGoatBotHistoryControls); none are loaded here.
  const noHistory = Atom.make(EMPTY_ENVIRONMENT_THREAD_STATE.history);
  return {
    environmentThreadDetails: { historyAtom: () => noHistory },
    threadEnvironment: { setRuntimeMode: { label: "setRuntimeMode" } },
  };
});
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => async () => undefined }));
vi.mock("./useMobileGoatBotSession", () => ({
  // Like the real session, a deleted member's chat cannot send.
  useMobileGoatBotSession: (
    _visible: boolean,
    _taskId: unknown,
    member: { state?: string } | null = null,
  ) => ({
    availability: "ready",
    rows: session.rows,
    canSend: session.canSend && member?.state !== "deleted",
    attachmentSupport: null,
    onSend: session.onSend,
    onRetryInput: () => {},
    replyingSince: null,
    activity: null,
    supportsTaskThreads: true,
    homeConnected: session.connected,
    taskChips: new Map(),
    streamingReplyIds: new Set<string>(),
    streamingReplySources: new Map<string, string>(),
    visibleTurnItems: [],
    boundedSnapshots: false,
  }),
}));
vi.mock("@effect/atom-react", () => ({ useAtomValue: () => true }));
// A streaming reply's live text comes from the thread store; these event lines stream nothing.
vi.mock("./useGoatBotReplyText", () => ({ useGoatBotReplyText: () => null }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    // Home's shared current work; its links are not read in this file.
    homeCurrentOpenableWorkAtom: () => "home-current",
    listBotThreads: () => "tasks",
    listChildWork: () => "child",
    listBotNotes: () => "notes",
    updateTaskView: { permissionAtom: () => "permission" },
  },
}));
vi.mock("../../state/server", () => ({
  serverEnvironment: {
    scheduledTasksLive: () => "routines",
    setScheduledTaskEnabled: { permissionAtom: () => "permission" },
    upsertScheduledTask: { permissionAtom: () => "permission" },
    runScheduledTaskNow: { permissionAtom: () => "permission" },
  },
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    presentationById: new Map([
      [
        "env",
        {
          serverConfig: {
            environment: {
              capabilities: {
                goatBotTaskThreads: true,
                goatBotNotes: true,
                goatBotChildWork: true,
                goatBotMembers: true,
              },
            },
          },
        },
      ],
    ]),
  }),
}));
vi.mock("./goatBotHomeMode", async (original) => ({
  ...(await original<typeof import("./goatBotHomeMode")>()),
  pickMobileGoatBotHomeEnvironment: () => ({ environmentId: "env", connected: session.connected }),
}));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ environments: [], botRef: { threadId: "bot" } }),
}));
vi.mock("./MobileBotCheckInForm", () => ({ MobileBotCheckInForm: () => null }));
// A member's model menu reads server config and native menus this test does not load.
vi.mock("./useMobileGoatBotMemberModel", () => ({ useMobileGoatBotMemberModelMenu: () => null }));
vi.mock("./MobileBotStatusCard", () => ({ MobileBotStatusCard: () => null }));
vi.mock("./MobileBotChannelsRow", () => ({ MobileBotChannelsRow: () => null }));
// The home sheet's peek reads thread detail, which needs the native runtime.
vi.mock("./MobileBotPeek", () => ({
  MobileBotPeek: (props: { entry: { row: { task: { taskId: string } } } }) => (
    <section aria-label={`Peek ${props.entry.row.task.taskId}`} />
  ),
}));
vi.mock("../../components/ui/ThemedSwitch", () => ({ ThemedSwitch: () => null }));
vi.mock("./MobileBotComputer", () => ({ MobileBotComputer: () => null }));
vi.mock("./MobileBotLibrary", () => ({ MobileBotLibrary: () => null }));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (atom: string | null) => {
    const read =
      atom === "routines" ? session.routines : atom === "tasks" ? session.tasks : undefined;
    const stale = typeof read === "object" && read !== null && "failedAfter" in read;
    const refreshing = typeof read === "object" && read !== null && "refreshing" in read;
    const value = stale ? read.failedAfter : refreshing ? read.refreshing : read;
    const failed = value === "failed" || stale;
    const data =
      value === undefined
        ? atom === "notes"
          ? { revision: "r", notes: [], truncated: false }
          : null
        : value === "failed" || value === null
          ? null
          : atom === "routines"
            ? { tasks: value }
            : { rows: value };
    return {
      data,
      cause: null,
      error: failed ? new Error("failed") : null,
      isPending: (data === null && !failed) || refreshing,
      isSuccess: data !== null && !failed,
      refresh: () => {},
    };
  },
}));

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import { GoatBotScreen } from "./GoatBotScreen";

const at = "2026-11-11T02:00:00.000Z";
const decodeRow = Schema.decodeUnknownSync(BotThreadRow);
const listedTask = (taskId: string) =>
  decodeRow({
    kind: "task",
    task: { taskId, title: "Check disks", status: "running", updatedAt: at },
    view: { taskId, pinnedAt: null, doneAt: null, readThrough: null },
    lastActivityAt: at,
    unread: false,
    mainMessagesSinceQuiet: 0,
  });
const routine = (id: string, title: string) => ({
  id,
  title,
  prompt: "Check the disks",
  enabled: true,
  schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [] },
  threadId: "bot",
  nextRunAt: null,
  lastRunAt: null,
  lastRunStatus: null,
  lastRunError: null,
});
const event = (subject: { kind: "routine" | "task"; id: string; name: string }): GoatBotRow =>
  ({
    kind: "event",
    id: `event-${subject.id}`,
    text: `${subject.kind === "routine" ? "Routine" : "Task"} ${subject.name} ran`,
    createdAt: at,
    subject,
  }) as GoatBotRow;

async function render(rows: GoatBotRow[]) {
  session.rows = rows;
  session.connected = true;
  session.dispatch.mockClear();
  session.scrollToIndex.mockClear();
  session.window = null;
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => root.render(<GoatBotScreen visible />));
  return {
    container,
    rerender: () => act(async () => root.render(<GoatBotScreen visible />)),
    sheet: () => container.querySelector('[aria-label="Work sheet"]'),
    button: (label: string) =>
      [...container.querySelectorAll("button")].find(
        (button) => button.getAttribute("aria-label") === label || button.textContent === label,
      ),
    unmount: async () => {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}
async function press(button: HTMLButtonElement | undefined) {
  expect(button).toBeDefined();
  await act(async () => button?.click());
}

// IMG_3454: a tap near the transparent header lands on the status bar, and UIKit's scroll-to-top threw the
// reader to the oldest row of a long chat.
it("the chat keeps the reader's place when the status bar is tapped", async () => {
  session.routines = [];
  session.tasks = [];
  const view = await render([event({ kind: "routine", id: "r-1", name: "Daily check" })]);
  const chat = view.container.querySelector('[data-testid="goat-bot-chat-list"]');
  expect(chat).not.toBeNull();
  expect(chat?.getAttribute("data-scrolls-to-top")).toBe("false");
  await view.unmount();
});

it("a routine's event line opens Home with that routine scrolled into view, even from Library", async () => {
  session.routines = [routine("r-other", "Inbox sweep"), routine("r-1", "Daily check")];
  session.tasks = [];
  const view = await render([event({ kind: "routine", id: "r-1", name: "Daily check" })]);
  // The person last left the sheet on Library.
  await press(view.button("Open GOAT Bot home"));
  await press(view.button("Library"));
  await press(view.button("Close"));
  await press(view.button("Routine Daily check ran. Open routine Daily check"));
  expect(view.sheet()?.textContent).toContain("Daily check");
  expect(view.sheet()?.textContent).toContain("Routines");
  // Home lists the routine and the list scrolls to its row, with the clearance the list leaves above it.
  expect(session.scrollToIndex).toHaveBeenCalledTimes(1);
  const [scroll] = session.scrollToIndex.mock.calls[0] ?? [];
  expect(session.homeKeys[scroll?.index ?? -1]).toBe("routines");
  expect(scroll).toMatchObject({ viewPosition: 0, viewOffset: 8 - 240 });
  await view.unmount();
});

it("reveals and lands on a sixth routine opened from its event", async () => {
  session.routines = Array.from({ length: 6 }, (_, i) => routine(`r-${i}`, `Routine ${i}`));
  session.tasks = [];
  const view = await render([event({ kind: "routine", id: "r-5", name: "Routine 5" })]);
  await press(view.button("Open GOAT Bot home"));
  expect(view.sheet()?.textContent).not.toContain("Routine 5");
  await press(view.button("Close"));
  session.scrollToIndex.mockClear();
  await press(view.button("Routine Routine 5 ran. Open routine Routine 5"));
  expect(view.sheet()?.textContent).toContain("Routine 5");
  expect(view.button("Show less")).toBeDefined();
  const [scroll] = session.scrollToIndex.mock.calls.at(-1) ?? [];
  expect(session.homeKeys[scroll?.index ?? -1]).toBe("routines");
  await view.unmount();
});

it("a routine named Routine chips its name, and a shortened name still opens its routine by id", async () => {
  const long =
    "Weekly release notes for the mobile and web clients, gathered from every merged pull request";
  session.routines = [routine("r-1", "Routine"), routine("r-2", long)];
  session.tasks = [];
  // The server shortens a long routine name in both the line and its subject.
  const shortened = long.slice(0, 40) + "…";
  const view = await render([
    {
      kind: "event",
      id: "event-r-1",
      text: "Routine Routine paused",
      createdAt: at,
      subject: { kind: "routine", id: "r-1", name: "Routine" },
    } as GoatBotRow,
    {
      kind: "event",
      id: "event-r-2",
      text: `Routine ${shortened} paused`,
      createdAt: at,
      subject: { kind: "routine", id: "r-2", name: shortened },
    } as GoatBotRow,
  ]);
  const chips = [...view.container.querySelectorAll("span.underline")];
  expect(chips.map((chip) => chip.textContent)).toEqual(["Routine", shortened]);
  // The routine's own name is underlined, not the line's leading kind word.
  expect(chips[0]?.previousSibling?.textContent).toBe("Routine ");
  expect(chips[0]?.nextSibling?.textContent).toBe(" paused");
  await press(view.button(`Routine ${shortened} paused. Open routine ${shortened}`));
  expect(view.sheet()?.textContent).toContain(long);
  const [scroll] = session.scrollToIndex.mock.calls[0] ?? [];
  expect(session.homeKeys[scroll?.index ?? -1]).toBe("routines");
  await view.unmount();
});

it("a task tapped during a failed refresh peeks once a retry lists it, or opens its screen if not", async () => {
  session.routines = [];
  session.tasks = { failedAfter: [] };
  const view = await render([
    event({ kind: "task", id: "task-1", name: "Check disks" }),
    event({ kind: "task", id: "task-gone", name: "Old work" }),
  ]);
  await press(view.button("Task Check disks ran. Open task Check disks"));
  session.tasks = [listedTask("task-1")];
  await view.rerender();
  expect(view.container.querySelector('[aria-label="Peek task-1"]')).not.toBeNull();
  await press(view.button("Close"));
  session.tasks = { failedAfter: [listedTask("task-1")] };
  await view.rerender();
  await press(view.button("Task Old work ran. Open task Old work"));
  expect(session.dispatch).not.toHaveBeenCalled();
  session.tasks = [listedTask("task-1")];
  await view.rerender();
  expect(session.dispatch).toHaveBeenCalledWith(
    expect.objectContaining({ name: "GoatBot", params: { taskId: "task-gone" } }),
  );
  await view.unmount();
});

it("a list still refreshing is not read as the task being gone", async () => {
  session.routines = [];
  session.tasks = { refreshing: [] };
  const view = await render([event({ kind: "task", id: "task-1", name: "Check disks" })]);
  await press(view.button("Task Check disks ran. Open task Check disks"));
  expect(session.dispatch).not.toHaveBeenCalled();
  expect(view.sheet()).not.toBeNull();
  session.tasks = [listedTask("task-1")];
  await view.rerender();
  expect(view.container.querySelector('[aria-label="Peek task-1"]')).not.toBeNull();
  await view.unmount();
});

it("a routine that is gone leaves its event line plain; one still loading or failed still opens Home", async () => {
  session.tasks = [];
  session.routines = [routine("r-other", "Inbox sweep")];
  const line = event({ kind: "routine", id: "r-1", name: "Daily check" });
  const view = await render([line]);
  expect(view.button("Routine Daily check ran. Open routine Daily check")).toBeUndefined();
  expect(view.container.textContent).toContain("Routine Daily check ran");
  for (const state of [null, "failed"] as const) {
    session.routines = state;
    await view.rerender();
    await press(view.button("Routine Daily check ran. Open routine Daily check"));
    expect(view.sheet()?.textContent).toContain(
      state === null ? "Loading routines" : "Couldn't load routines",
    );
    await press(view.button("Close"));
  }
  await view.unmount();
});

it("a task's event line peeks at a listed task in Home, and opens the task screen for one that left the list", async () => {
  session.routines = [];
  session.tasks = [listedTask("task-1")];
  const view = await render([
    event({ kind: "task", id: "task-1", name: "Check disks" }),
    event({ kind: "task", id: "task-gone", name: "Old work" }),
  ]);
  await press(view.button("Task Check disks ran. Open task Check disks"));
  expect(view.container.querySelector('[aria-label="Peek task-1"]')).not.toBeNull();
  expect(session.dispatch).not.toHaveBeenCalled();
  await press(view.button("Close"));
  await press(view.button("Task Old work ran. Open task Old work"));
  expect(view.sheet()).toBeNull();
  expect(session.dispatch).toHaveBeenCalledWith(
    expect.objectContaining({ name: "GoatBot", params: { taskId: "task-gone" } }),
  );
  await view.unmount();
});

it("a task list still loading or failed is not read as the task being gone", async () => {
  session.routines = [];
  session.tasks = null;
  const view = await render([event({ kind: "task", id: "task-1", name: "Check disks" })]);
  await press(view.button("Task Check disks ran. Open task Check disks"));
  expect(session.dispatch).not.toHaveBeenCalled();
  expect(view.sheet()).not.toBeNull();
  // Once the list arrives with the task, Home peeks at it.
  session.tasks = [listedTask("task-1")];
  await view.rerender();
  expect(view.container.querySelector('[aria-label="Peek task-1"]')).not.toBeNull();
  await press(view.button("Close"));
  session.tasks = "failed";
  await view.rerender();
  await press(view.button("Task Check disks ran. Open task Check disks"));
  expect(session.dispatch).not.toHaveBeenCalled();
  expect(view.sheet()).not.toBeNull();
  await view.unmount();
});

it("a routine below Home's window is scrolled to by its entry first, then onto its row", async () => {
  session.routines = [routine("r-1", "Daily check")];
  session.tasks = [];
  const view = await render([event({ kind: "routine", id: "r-1", name: "Daily check" })]);
  // Home opens scrolled to its top: the routines entry is outside the list's window.
  session.window = [];
  await press(view.button("Routine Daily check ran. Open routine Daily check"));
  const calls = session.scrollToIndex.mock.calls.map(([params]) => params);
  const routinesIndex = session.homeKeys.indexOf("routines");
  // The entry comes into the window with that clearance, and its row then refines the place.
  expect(calls).toEqual([
    { index: routinesIndex, viewPosition: 0, viewOffset: 8 },
    { index: routinesIndex, viewPosition: 0, viewOffset: 8 - 240 },
  ]);
  await view.unmount();
});

it("a task the loading list turns out not to have opens its own screen once the list arrives", async () => {
  session.routines = [];
  session.tasks = null;
  const view = await render([event({ kind: "task", id: "task-gone", name: "Old work" })]);
  await press(view.button("Task Old work ran. Open task Old work"));
  expect(view.sheet()).not.toBeNull();
  session.tasks = [listedTask("task-1")];
  await view.rerender();
  expect(view.sheet()).toBeNull();
  expect(session.dispatch).toHaveBeenCalledWith(
    expect.objectContaining({ name: "GoatBot", params: { taskId: "task-gone" } }),
  );
  await view.unmount();
});

it("a refresh that failed is not read as absence, though an earlier read lacked the subject", async () => {
  session.routines = { failedAfter: [routine("r-other", "Inbox sweep")] };
  session.tasks = { failedAfter: [] };
  const view = await render([
    event({ kind: "routine", id: "r-1", name: "Daily check" }),
    event({ kind: "task", id: "task-1", name: "Check disks" }),
  ]);
  await press(view.button("Routine Daily check ran. Open routine Daily check"));
  expect(view.sheet()?.textContent).toContain("Couldn't load routines");
  await press(view.button("Close"));
  await press(view.button("Task Check disks ran. Open task Check disks"));
  expect(session.dispatch).not.toHaveBeenCalled();
  expect(view.sheet()).not.toBeNull();
  await view.unmount();
});

it("offline, a task's event line opens Home with its focus held and never a task screen; online, a settled read without the task opens it (#3427)", async () => {
  session.routines = [];
  session.tasks = [listedTask("task-1")];
  const view = await render([event({ kind: "task", id: "task-gone", name: "Old work" })]);
  session.connected = false;
  await view.rerender();
  await press(view.button("Task Old work ran. Open task Old work"));
  expect(view.sheet()).not.toBeNull();
  expect(view.container.querySelector('[aria-label="Peek task-gone"]')).toBeNull();
  expect(session.dispatch).not.toHaveBeenCalled();
  session.connected = true;
  await view.rerender();
  expect(session.dispatch).toHaveBeenCalledTimes(1);
  expect(session.dispatch).toHaveBeenCalledWith(
    expect.objectContaining({ name: "GoatBot", params: { taskId: "task-gone" } }),
  );
  await view.unmount();
});
