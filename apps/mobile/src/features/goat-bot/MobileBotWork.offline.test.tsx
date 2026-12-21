vi.mock("../board", () => ({ MobileBoardHandoff: () => null }));
import "./goatBotNativeModules.testkit";
import "./mobileBotWorkSafeArea.testkit";
import { useState } from "react";
import { act, useEffect, useImperativeHandle, useRef, type ReactNode, type Ref } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";
// Home lists the phone's saved and fleet computers; these tests do not look at them.
vi.mock("./useMobileBotComputers", () => ({ useMobileBotComputers: () => [] }));
vi.mock("../../lib/appState", async (original) => ({
  ...(await original<typeof import("../../lib/appState")>()),
  useReduceMotionEnabled: () => false,
}));
import { BotThreadRow, ChannelTaskId } from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

type Props = Record<string, unknown> & { children?: ReactNode };
const forward = (props: Props) => ({
  "data-testid": props.testID as string | undefined,
  "data-pointer-events": props.pointerEvents as string | undefined,
  "aria-label": props.accessibilityLabel as string | undefined,
  "aria-hidden": props.accessibilityElementsHidden === true ? true : undefined,
});
const nativeAlert = vi.hoisted(() => vi.fn());
const nativePlatform = vi.hoisted(() => ({ OS: "ios" as "ios" | "android" }));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));

vi.mock("react-native", () => ({
  StyleSheet: { hairlineWidth: 1 },
  Platform: nativePlatform,
  Switch: () => null,
  View: (props: Props) => <div {...forward(props)}>{props.children}</div>,
  ScrollView: (props: Props) => <div {...forward(props)}>{props.children}</div>,
  // Android's system back and an iOS swipe-down both reach the sheet as onRequestClose.
  Modal: function Modal(
    props: Props & { visible: boolean; onRequestClose?: () => void; onDismiss?: () => void },
  ) {
    const shown = useRef(props.visible);
    useEffect(() => {
      if (shown.current && !props.visible && nativePlatform.OS === "ios") props.onDismiss?.();
      shown.current = props.visible;
    }, [props.visible, props.onDismiss]);
    return props.visible ? (
      <div>
        <button aria-label="System back" onClick={props.onRequestClose} />
        {props.children}
      </div>
    ) : null;
  },
  Alert: { alert: nativeAlert },
  Text: (props: Props) => <span>{props.children}</span>,
  Pressable: (
    props: Props & {
      onPress?: () => void;
      accessibilityLabel?: string;
      disabled?: boolean;
      accessibilityState?: { selected?: boolean; disabled?: boolean };
    },
  ) => (
    <button
      onClick={props.onPress}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      aria-disabled={props.accessibilityState?.disabled}
      aria-pressed={props.accessibilityState?.selected}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("@legendapp/list/react-native", async () =>
  (await import("./mobileBotHomeListTestHarness")).mockMobileBotHomeList({
    hidden: () => state.hidden,
    onScrollToIndex: (key) => state.scrolled.push(key),
    attributes: (props) => forward(props as Props),
  }),
);
// The row menu is native; this stands in for it and hands its choices to the Alert mock.
vi.mock("./MobileBotRowMenu", () => ({
  MobileBotRowMenu: (props: {
    label: string;
    title: string;
    actions: ReadonlyArray<{ id: string; title: string }>;
    onSelect: (id: string) => void;
    row?: ReactNode;
  }) => (
    <>
      {props.row}
      <button
        aria-label={props.label}
        onClick={() =>
          nativeAlert(
            props.title,
            undefined,
            props.actions.map((action) => ({
              text: action.title,
              onPress: () => props.onSelect(action.id),
            })),
          )
        }
      />
    </>
  ),
}));
const state = vi.hoisted(() => ({
  // Whether the screen is focused and the app active; a task is marked read only then.
  seen: true,
  run: vi.fn(async () => ({ _tag: "Success" as string })),
  rows: [] as BotThreadRow[],
  remoteWork: [] as object[],
  groups: [] as object[],
  childKeys: [] as unknown[],
  childError: null as string | null,
  childPending: false,
  childRefresh: vi.fn(),
  scrolled: [] as string[],
  remoteOpenable: true,
  connected: true,
  retrySupported: false,
  botRef: { threadId: "bot", environmentId: "env" } as {
    threadId: string;
    environmentId: string;
  } | null,
  otherConnected: false,
  rows2: [] as BotThreadRow[],
  taskKeys: [] as string[],
  taskSupported: true,
  configMissing: false,
  refused: false,
  childSupported: true,
  membersSupported: true,
  taskError: null as unknown,
  taskPending: false,
  canUpdate: true,
  detail: null as null | { status: string; data: boolean; error: string | null },
  messages: [] as object[],
  runs: [] as object[],
  operate: false,
  threadAction: vi.fn(async (_action: string, _input: unknown) => ({ _tag: "Success" })),
  life: [] as string[],
  draft: vi.fn(() => true),
  openTask: vi.fn(),
  openThread: vi.fn(),
  workRevision: null as string | null,
  hidden: [] as string[],
  machinesKey: undefined as string | undefined,
  // The check-in save the form starts; a test settles it when it chooses.
  upsert: vi.fn<() => Promise<unknown>>(),
  // The live routines list; a saved check-in arrives here.
  routineTasks: [] as object[],
  // How often Home drew its status card: once per Home render.
  statusRenders: 0,
  // The work list the chat behind Home keeps for its computer and bot.
  chatWork: null as GoatBotKeptWork | null,
}));
vi.mock("@effect/atom-react", () => ({
  useAtomValue: (atom: unknown) =>
    atom === "openable"
      ? state.remoteOpenable
      : atom === "update-permission"
        ? state.canUpdate
        : true,
}));
vi.mock("../../native/StackHeader", () => ({
  NativeStackScreenOptions: (props: {
    options: { unstable_headerRightItems: () => { label: string; onPress: () => void }[] };
  }) =>
    props.options.unstable_headerRightItems().map((item) => (
      <button key={item.label} onClick={item.onPress}>
        {item.label}
      </button>
    )),
}));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardEvents: { addListener: () => ({ remove: () => {} }) },
}));
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    // Home's shared current work; its links are not read in this file.
    homeCurrentOpenableWorkAtom: () => "home-current",
    listBotThreads: (key: { environmentId: string }) => {
      state.taskKeys.push(key.environmentId);
      return key.environmentId === "env2" ? "task2" : "task";
    },
    listChildWork: (key: unknown) => {
      state.childKeys.push(key);
      return "child";
    },
    remoteWorkOpenable: () => "openable",
    updateTaskView: { permissionAtom: () => "update-permission" },
    retryTask: { label: "retry", permissionAtom: () => "permission" },
  },
}));
vi.mock("../../state/server", () => ({
  serverEnvironment: {
    scheduledTasksLive: () => "routines",
    upsertScheduledTask: { label: "upsert", permissionAtom: () => "permission", run: state.upsert },
    setScheduledTaskEnabled: { permissionAtom: () => "permission" },
    runScheduledTaskNow: { permissionAtom: () => "permission" },
  },
}));
vi.mock("../../state/entities", () => ({
  useThreadShell: (ref: { threadId: string; environmentId: string } | null) => state.operate && ref ? { id: ref.threadId, environmentId: ref.environmentId } : ({ id: "bot", projectId: "bot-project", modelSelection: null }),
}));
vi.mock("@expo/ui/community/datetime-picker", () => ({
  DateTimePicker: (props: { onValueChange: (event: unknown, date: Date) => void }) => (
    <button onClick={() => props.onValueChange(undefined, new Date(2026, 10, 11, 7, 30))}>
      Set 07:30
    </button>
  ),
}));
vi.mock("../../state/session", () => ({ useEnvironmentScope: () => state.operate }));
vi.mock("../../state/threads", () => ({
  threadEnvironment: { pin: "pin", unpin: "unpin", settle: "settle", unsettle: "unsettle" },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (action: string) => (input: unknown) => state.threadAction(action, input),
}));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({
    presentationById: new Map([
      [
        "env",
        {
          serverConfig: state.configMissing ? null : {
            environment: {
              capabilities: {
                threadPinning: true,
                threadSettlement: true,
                goatBotTaskThreads: state.taskSupported,
                goatBotChildWork: state.childSupported,
                goatBotMembers: state.membersSupported,
                goatBotTaskRetry: state.retrySupported,
              },
            },
          },
        },
      ],

      [
        "env2",
        {
          serverConfig: {
            environment: {
              capabilities: {
                goatBotTaskThreads: state.taskSupported,
                goatBotChildWork: state.childSupported,
                goatBotMembers: state.membersSupported,
                goatBotTaskRetry: state.retrySupported,
              },
            },
          },
        },
      ],
    ]),
  }),
}));
vi.mock("../../state/query", () => ({
  useEnvironmentQuery: (key: string | null) => ({
    data:
      key === "task2"
        ? { rows: state.rows2, remoteWork: [] }
        : key === "task"
          ? state.taskPending
            ? null
            : { rows: state.rows, remoteWork: state.remoteWork }
          : key === "child"
            ? state.childPending || state.childError
              ? null
              : { groups: state.groups }
            : key === "routines"
              ? { tasks: state.routineTasks }
              : null,
    error: key === "task" ? state.taskError : key === "child" ? state.childError : null,
    cause: key === "task" ? state.taskError : null,
    isPending: key === "task" ? state.taskPending : key === "child" && state.childPending,
    isSuccess: key !== null,
    refresh: key === "child" ? state.childRefresh : vi.fn(),
  }),
}));
// Stands in for the thread-state subscription useAtomValue holds while a consumer is mounted.
function useSubscription(name: string, target: { threadId: string | null }) {
  useEffect(() => {
    if (target.threadId === null) return;
    state.life.push(`mount:${name}:${target.threadId}`);
    return () => {
      state.life.push(`cleanup:${name}:${target.threadId}`);
    };
  }, [name, target.threadId]);
}
vi.mock("../../state/use-thread-detail", () => ({
  useThreadDetail: (target: { threadId: string | null }) => {
    useSubscription("detail", target);
    const detail = state.detail ?? { status: "live", data: true, error: null };
    return {
      status: detail.status,
      data: detail.data ? Option.some({ runs: state.runs }) : Option.none(),
      error: detail.error === null ? Option.none() : Option.some(detail.error),
    };
  },
  useThreadVisibleTurnItems: (target: { threadId: string | null }) => {
    useSubscription("items", target);
    return state.messages;
  },
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({ useScaledTextRole: () => ({}) }));
vi.mock("./GoatBotFace", () => ({ GoatBotFaceAvatar: () => null }));
vi.mock("./GoatBotTaskRow", () => ({ GoatBotTaskRow: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./MobileBotStatusCard", () => ({
  MobileBotStatusCard: () => {
    state.statusRenders += 1;
    return <p>status card</p>;
  },
}));
vi.mock("./MobileBotChannelsRow", () => ({ MobileBotChannelsRow: () => null }));
vi.mock("./MobileBotComputer", () => ({
  MobileBotComputer: (props: { workKey?: string }) => {
    state.machinesKey = props.workKey;
    return <p>bot computer</p>;
  },
}));
vi.mock("./MobileBotLibrary", () => ({ MobileBotLibrary: () => <p>bot files</p> }));
vi.mock("./MobileBotMemory", () => ({
  MobileBotMemory: (props: { onDraft?: (text: string) => void }) => (
    <button onClick={() => props.onDraft?.("Remember this")}>Draft a note</button>
  ),
}));
// The real environment selector runs over these computers; "env2" is a second one, connected only
// when a test asks for it.
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({
    environments: [
      {
        environmentId: "env",
        connected: state.connected,
        refused: state.refused,
        supportsChannelLedger: true,
        primary: true,
        label: "jun-mac",
      },
      ...(state.otherConnected
        ? [
            {
              environmentId: "env2",
              connected: true,
              supportsChannelLedger: true,
              primary: false,
              label: "zz-mini",
            },
          ]
        : []),
    ],
    botRef: state.botRef,
  }),
}));
vi.mock("./useMobileGoatBotMemberModel", () => ({ useMobileGoatBotMemberModelMenu: () => null }));
vi.mock("./GoatBotMarkdown", () => ({
  GoatBotMarkdown: (props: {
    text: string;
    environmentId: string | null;
    onSelectThread: (thread: { environmentId: string; id: string }) => void;
  }) => (
    <button
      aria-label={`Link in: ${props.text}`}
      onClick={() => props.onSelectThread({ environmentId: "env", id: "linked" })}
    >
      {props.text}
    </button>
  ),
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress: () => void }) => (
    <button onClick={props.onPress}>{props.label}</button>
  ),
}));
// Read acknowledgements and pin changes go to state.run so a test sees what the server would
// receive; every other command runs as before.
vi.mock("@goat2/client-runtime/state/runtime", async (importOriginal) => {
  const real = await importOriginal<typeof import("@goat2/client-runtime/state/runtime")>();
  const runAtomCommand = ((...args: Parameters<typeof real.runAtomCommand>) =>
    ["readThrough", "pinned", "clientRequestId"].some(
      (key) =>
        (args[2] as { input?: Record<string, unknown> } | undefined)?.input?.[key] !== undefined,
    )
      ? state.run(...(args as unknown as []))
      : real.runAtomCommand(...args)) as typeof real.runAtomCommand;
  return { ...real, runAtomCommand };
});
import { resetTaskReadAcknowledgementsForTests } from "@goat2/client-runtime/goatBot";
import { MobileBotWork } from "./MobileBotWork";
import { goatBotWorkListScope, type GoatBotKeptWork } from "./useKeptWhileOffline";

// The chat's header chip opens the home; this stands in for it.
function WorkWithChip(props: Omit<Parameters<typeof MobileBotWork>[0], "open" | "onOpenChange">) {
  const [open, setOpen] = useState(false);
  return (
    <>
      {props.taskId === undefined ? <button onClick={() => setOpen(true)}>Work</button> : null}
      <MobileBotWork {...props} open={open} onOpenChange={setOpen} />
    </>
  );
}

const at = "2026-11-11T02:00:00.000Z";
const decode = Schema.decodeUnknownSync(BotThreadRow);
const task = (taskId: string, title: string, worker?: string) =>
  decode({
    kind: "task",
    task: { taskId, title, status: "running", updatedAt: at },
    view: { taskId, pinnedAt: null, doneAt: null, readThrough: null },
    lastActivityAt: at,
    unread: false,
    mainMessagesSinceQuiet: 0,
    ...(worker ? { worker: { environmentId: "env", threadId: worker } } : {}),
  });

const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | undefined;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  Object.assign(state, {
    rows: [],
    remoteWork: [],
    groups: [],
    childKeys: [],
    childError: null,
    childPending: false,
    scrolled: [],
    remoteOpenable: true,
    connected: true,
    taskSupported: true,
    configMissing: false,
    refused: false,
    childSupported: true,
    membersSupported: true,
    retrySupported: false,
    botRef: { threadId: "bot", environmentId: "env" },
    otherConnected: false,
    rows2: [],
    taskKeys: [],
    taskError: null,
    taskPending: false,
    canUpdate: true,
    detail: null,
    messages: [],
    runs: [],
    operate: false,
    life: [],
    workRevision: null,
    hidden: [],
    machinesKey: undefined,
    routineTasks: [],
    statusRenders: 0,
    chatWork: null,
  });
  state.draft.mockClear();
  state.openTask.mockClear();
  state.openThread.mockClear();
  state.childRefresh.mockClear();
});
async function open(taskId?: string) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root ??= createRoot(container);
  await act(async () =>
    root?.render(
      <WorkWithChip
        visible
        seen={state.seen}
        taskId={taskId === undefined ? undefined : ChannelTaskId.make(taskId)}
        onOpenTask={state.openTask}
        onOpenThread={state.openThread}
        onDraft={state.draft}
        workRevision={state.workRevision}
        chatWork={state.chatWork}
      />,
    ),
  );
  if (taskId === undefined) await press("Work");
}
const button = (label: string) =>
  [...container.querySelectorAll("button")].find(
    (item) =>
      item.textContent === label ||
      item.getAttribute("aria-label") === label ||
      // A task row reads "<title>, <status>…".
      item.getAttribute("aria-label")?.startsWith(`${label}, `) === true,
  );
async function press(label: string) {
  const target = button(label);
  expect(target, label).toBeDefined();
  await act(async () => target?.click());
}
const home = () => container.querySelector('[data-testid="goat-bot-home-scroll"]');

async function toggleWork(title: string) {
  await press(`Actions for ${title}`);
  const choices = nativeAlert.mock.calls.at(-1)?.[2] as Array<{ onPress?: () => void }>;
  await act(async () => choices[0]?.onPress?.());
}

const unreadTask = (taskId: string, title: string) =>
  decode({
    kind: "task",
    task: { taskId, title, status: "running", updatedAt: at },
    view: { taskId, pinnedAt: null, doneAt: null, readThrough: null },
    lastActivityAt: at,
    unread: true,
    mainMessagesSinceQuiet: 0,
  });
// The read requests sent to the server, as the input each one carried.
const reads = () =>
  state.run.mock.calls
    .map((call) => (call as unknown as [unknown, unknown, { input: { readThrough?: string } }])[2])
    .filter((value) => value?.input?.readThrough !== undefined)
    .map((value) => value.input);
function setupReads(result: { _tag: string } = { _tag: "Success" }) {
  resetTaskReadAcknowledgementsForTests();
  state.run.mockReset();
  state.run.mockResolvedValue(result);
  state.seen = true;
  nativeAlert.mockClear();
}

it("keeps an offline task screen's actions and links listed but inert, until it reconnects", async () => {
  setupReads();
  state.rows = [task("t1", "Fix the build", "worker")];
  state.remoteWork = [
    {
      childWorkId: "r1",
      taskId: "t1",
      callerThreadId: "bot",
      host: "mini",
      state: "running",
      lastActivityAt: at,
      environmentId: "remote",
      threadId: "remote-thread",
    },
  ];
  const pins = () =>
    state.run.mock.calls.filter(
      (call) =>
        (call as unknown as [unknown, unknown, { input: { pinned?: boolean } }])[2]?.input
          ?.pinned !== undefined,
    ).length;
  await open("t1");
  state.connected = false;
  await open("t1");
  for (const label of ["Pin", "Mark done", "Open work thread", "Open work thread on mini"]) {
    const control = button(label);
    expect(control?.hasAttribute("disabled"), label).toBe(true);
    expect(control?.getAttribute("aria-disabled"), label).toBe("true");
    await act(async () => control?.click());
  }
  expect(state.openThread).not.toHaveBeenCalled();
  expect(pins()).toBe(0);
  state.connected = true;
  await open("t1");
  await press("Pin");
  expect(pins()).toBe(1);
  await press("Open work thread");
  expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id: "worker" });
});

it("keeps a failed task's Retry and its problem on screen offline, closed until it reconnects", async () => {
  setupReads();
  state.retrySupported = true;
  state.rows = [
    decode({
      kind: "task",
      task: { taskId: "t1", title: "Fix the build", status: "failed", updatedAt: at },
      view: { taskId: "t1", pinnedAt: null, doneAt: null, readThrough: null },
      lastActivityAt: at,
      unread: false,
      mainMessagesSinceQuiet: 0,
    }),
  ];
  const retries = () =>
    state.run.mock.calls.filter(
      (call) =>
        (call as unknown as [unknown, unknown, { input: { clientRequestId?: string } }])[2]?.input
          ?.clientRequestId !== undefined,
    ).length;
  await open("t1");
  state.run.mockResolvedValueOnce({
    _tag: "Success",
    value: { status: "refused", reason: "elsewhere" },
  } as never);
  await press("Retry");
  const problem = "This ran on another computer. Check it there, then ask again in chat.";
  expect(container.textContent).toContain(problem);
  state.connected = false;
  await open("t1");
  const retry = button("Retry");
  expect(retry?.hasAttribute("disabled")).toBe(true);
  expect(retry?.getAttribute("aria-disabled")).toBe("true");
  expect(container.textContent).toContain(problem);
  await act(async () => retry?.click());
  expect(retries()).toBe(1);
  state.connected = true;
  await open("t1");
  state.run.mockResolvedValueOnce({
    _tag: "Success",
    value: { status: "started", taskId: "t1", generation: 2 },
  } as never);
  await press("Retry");
  expect(retries()).toBe(2);
});

it("keeps an offline task screen's child-only work readable from the last read, without reading again", async () => {
  state.rows = [task("t1", "Fix the build")];
  state.groups = [
    {
      taskId: "t1",
      truncated: false,
      children: [
        {
          childWorkId: "c1",
          surface: "thread_launch",
          state: "running",
          destination: { threadId: "child-thread" },
        },
        {
          childWorkId: "c2",
          surface: "delegate_local",
          state: "running",
          destination: { host: "studio" },
        },
      ],
    },
  ];
  await open("t1");
  expect(container.textContent).toContain("studio · running");
  const childReads = state.childKeys.length;
  state.connected = false;
  await open("t1");
  expect(state.childKeys).toHaveLength(childReads);
  expect(container.textContent).toContain("studio · running");
  const link = button("Open work thread");
  expect(link?.hasAttribute("disabled")).toBe(true);
  expect(link?.getAttribute("aria-disabled")).toBe("true");
  await act(async () => link?.click());
  expect(state.openThread).not.toHaveBeenCalled();
  state.connected = true;
  await open("t1");
  expect(state.childKeys.length).toBeGreaterThan(childReads);
  await press("Open work thread");
  expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id: "child-thread" });
});

it("does not mark an offline task screen read, and does once it reconnects", async () => {
  setupReads();
  state.rows = [unreadTask("t1", "Check the disks")];
  state.seen = false;
  await open("t1");
  state.connected = false;
  state.seen = true;
  await open("t1");
  expect(reads()).toEqual([]);
  state.connected = true;
  await open("t1");
  expect(reads()).toEqual([{ taskId: "t1", readThrough: at }]);
});

it("keeps Home's expanded child-only work readable offline, with its links closed", async () => {
  state.rows = [task("t1", "Fix the build")];
  state.groups = [
    {
      taskId: "t1",
      truncated: false,
      children: [
        {
          childWorkId: "c1",
          surface: "thread_launch",
          state: "running",
          destination: { threadId: "child-thread" },
        },
        {
          childWorkId: "c2",
          surface: "delegate_local",
          state: "running",
          destination: { host: "studio" },
        },
      ],
    },
  ];
  await open();
  await toggleWork("Fix the build");
  state.connected = false;
  await open();
  expect(home()?.textContent).toContain("studio · running");
  expect(home()?.textContent).not.toContain("No other work.");
  expect(home()?.textContent).not.toContain("Loading work…");
  expect(home()?.textContent).not.toContain("Couldn't load subagents.");
  const link = button("Open work thread");
  expect(link?.hasAttribute("disabled")).toBe(true);
  await act(async () => link?.click());
  expect(state.openThread).not.toHaveBeenCalled();
});

it("offline, an expanded task's thread and remote links stay listed but do not open", async () => {
  state.rows = [
    task("t1", "Fix the build", "worker"),
    decode({
      kind: "coding",
      taskId: "t1",
      environmentId: "env",
      threadId: "thread-a",
      title: "Patch web",
      state: "bound",
      lastActivityAt: at,
    }),
  ];
  state.remoteWork = [
    {
      childWorkId: "r1",
      taskId: "t1",
      callerThreadId: "bot",
      host: "mini",
      state: "running",
      lastActivityAt: at,
      environmentId: "remote",
      threadId: "remote-thread",
    },
  ];
  await open();
  await toggleWork("Fix the build");
  await press("GOAT thread: Patch web");
  expect(state.openThread).toHaveBeenLastCalledWith({ environmentId: "env", id: "thread-a" });
  state.openThread.mockClear();
  state.connected = false;
  await open();
  for (const label of ["GOAT thread: Patch web", "Open work thread on mini"]) {
    const link = button(label);
    expect(link?.hasAttribute("disabled"), label).toBe(true);
    expect(link?.getAttribute("aria-disabled"), label).toBe("true");
    await act(async () => link?.click());
  }
  expect(state.openThread).not.toHaveBeenCalled();
});

it("lists read-only cached work through missing config and pending query until a live empty list", async () => {
  state.rows = [task("t1", "Cached work", "worker")];
  await open();
  state.connected = false;
  await open();
  state.connected = true;
  state.configMissing = true;
  await open();
  expect(button("Cached work")?.hasAttribute("disabled")).toBe(true);
  state.configMissing = false;
  state.taskPending = true;
  await open();
  expect(home()?.textContent).toContain("Cached work");
  state.taskPending = false;
  state.rows = [];
  await open();
  expect(home()?.textContent).not.toContain("Cached work");
});

it("does not resurrect work after the same id is re-paired while offline", async () => {
  const { installDisplayStore, clearDisplayData } = await import("../../persistence/pairedDisplayCache");
  const { createMemoryKvBackend } = await import("../../persistence/hot-shell-store");
  const stop = installDisplayStore({ kv: createMemoryKvBackend(), now: Date.now,
    scopes: async () => [], seal: async (s) => s, open: async (s) => s });
  try {
    state.rows = [task("t1", "Prior pairing", "worker")];
    await open();
    state.connected = false;
    await open();
    expect(home()?.textContent).toContain("Prior pairing");
    await act(async () => clearDisplayData("env"));
    expect(home()?.textContent).not.toContain("Prior pairing");
  } finally {
    stop();
  }
});

it("drops previous data on denial and never borrows it on a later disconnect", async () => {
  state.rows = [task("t1", "Denied work", "worker")];
  await open();
  expect(home()?.textContent).toContain("Denied work");
  state.taskError = { _tag: "EnvironmentAuthorizationError" };
  await open();
  expect(home()?.textContent).not.toContain("Denied work");
  state.connected = false;
  await open();
  expect(home()?.textContent).not.toContain("Denied work");
});

it("keeps list-derived work visible after disconnect without reading children", async () => {
  state.rows = [task("t1", "Task one", "worker")];
  state.remoteWork = [
    {
      childWorkId: "r1",
      taskId: "t1",
      callerThreadId: "bot",
      host: "mini",
      state: "running",
      lastActivityAt: at,
      environmentId: "remote",
      threadId: "remote-thread",
    },
  ];
  await open();
  await toggleWork("Task one");
  state.childKeys = [];
  state.connected = false;
  await open();
  expect(state.childKeys).toEqual([]);
  expect(home()?.textContent).toContain("Open work thread on mini");
  expect(home()?.textContent).toContain("Open work thread");
});

it("keeps an offline task listed, but it neither opens nor offers task actions", async () => {
  setupReads();
  state.rows = [unreadTask("t1", "Check the disks")];
  await open();
  await press("Check the disks");
  expect(button("Back to home. Check the disks")).toBeDefined();
  const sent = reads().length;
  // The list was read while connected; the computer then goes offline with the peek open.
  state.connected = false;
  await open();
  expect(button("Back to home. Check the disks")).toBeUndefined();
  expect(button("Check the disks")?.hasAttribute("disabled")).toBe(true);
  await press("Actions for Check the disks");
  expect(
    ((nativeAlert.mock.calls.at(-1)?.[2] ?? []) as Array<{ text: string }>).map(
      (item) => item.text,
    ),
  ).toEqual(["Show work"]);
  expect(reads()).toHaveLength(sent);
});

it("keeps an offline row's pull requests on screen and in its name, while the row stays closed", async () => {
  state.rows = [
    decode({
      ...task("t1", "Fix the slow test"),
      pullRequests: [{ repository: "goat-si/goat", number: 42, state: "merged", watching: false }],
    }),
  ];
  await open();
  expect(home()?.textContent).toContain("#42 Merged");
  state.connected = false;
  await open();
  expect(home()?.textContent).toContain("#42 Merged");
  const row = button("Fix the slow test");
  expect(row?.getAttribute("aria-label")).toContain("Pull request goat-si/goat#42, Merged");
  expect(row?.hasAttribute("disabled")).toBe(true);
});

it("a minute re-renders a row's time, not Home or its list", async () => {
  vi.useFakeTimers({ now: Date.parse("2026-11-11T02:05:00.000Z") });
  try {
    state.rows = [task("t1", "Check the disks")];
    await open();
    expect(home()?.textContent).toContain("Working · 5m");
    const drawn = state.statusRenders;
    await act(async () => vi.advanceTimersByTime(60_000));
    expect(home()?.textContent).toContain("Working · 6m");
    expect(state.statusRenders).toBe(drawn);
  } finally {
    vi.useRealTimers();
  }
});

it("rows behind a task's peek stop following the clock, and show the right time once it closes", async () => {
  vi.useFakeTimers({ now: Date.parse("2026-11-11T02:05:00.000Z") });
  try {
    state.rows = [task("t1", "Check the disks")];
    await open();
    await press("Check the disks");
    expect(button("Back to home. Check the disks")).toBeDefined();
    await act(async () => vi.advanceTimersByTime(10 * 60_000));
    expect(home()?.textContent).toContain("Working · 5m");
    await press("Back to home. Check the disks");
    expect(home()?.textContent).toContain("Working · 15m");
  } finally {
    vi.useRealTimers();
  }
});

it("keeps its work listed when the bot's thread changes in the render its computer drops, as the chat does (S2f P2-a)", async () => {
  state.rows = [task("t1", "Check the disks")];
  await open();
  expect(button("Check the disks")?.hasAttribute("disabled")).toBe(false);
  // One render: the bot's conversation moves to a new thread and its computer goes offline.
  state.botRef = { threadId: "bot-2", environmentId: "env" };
  state.connected = false;
  await open();
  expect(button("Check the disks")?.hasAttribute("disabled")).toBe(true);
});

it("with no list of its own, lists offline the work the chat kept for this computer and bot only (S2f P2-a)", async () => {
  const list = { rows: [task("t1", "Check the disks")], remoteWork: [] } as never;
  state.connected = false;
  state.chatWork = { scope: goatBotWorkListScope("env", null), list };
  await open();
  expect(button("Check the disks")?.hasAttribute("disabled")).toBe(true);
  // Another bot's list, or another computer's, is not this one's.
  for (const scope of [goatBotWorkListScope("env", "scout"), goatBotWorkListScope("env2", null)]) {
    state.chatWork = { scope, list };
    await open();
    expect(button("Check the disks"), scope).toBeUndefined();
  }
});

it("with no bot computer saved, keeps nothing once that computer disconnects and none is connected", async () => {
  state.botRef = null;
  state.rows = [task("t1", "Fix the build")];
  await open();
  expect(button("Fix the build")).toBeDefined();
  const listReads = state.taskKeys.length;
  state.connected = false;
  await open();
  // Home follows the selector, as on dev: no computer is selected, so nothing is kept or read.
  expect(home()?.textContent).toContain(
    "GOAT Bot's tasks are unavailable while the computer is offline.",
  );
  expect(button("Fix the build")).toBeUndefined();
  expect(state.taskKeys).toHaveLength(listReads);
  state.connected = true;
  await open();
  expect(state.taskKeys.length).toBeGreaterThan(listReads);
  expect(button("Fix the build")?.hasAttribute("disabled")).toBe(false);
});

it("with no bot computer saved, follows another connected computer and shows only its work", async () => {
  state.botRef = null;
  state.otherConnected = true;
  state.rows = [task("t1", "Fix the build")];
  state.rows2 = [task("t2", "Patch the mini")];
  await open();
  expect(button("Fix the build")).toBeDefined();
  state.connected = false;
  await open();
  expect(state.taskKeys.at(-1)).toBe("env2");
  expect(button("Patch the mini")?.hasAttribute("disabled")).toBe(false);
  expect(button("Fix the build")).toBeUndefined();
});

it("a routine's recent runs show while its computer is connected and are gone while it is offline", async () => {
  state.routineTasks = [
    {
      id: "goat-bot-check-in:bot",
      title: "Check in",
      prompt: "Check in",
      enabled: true,
      schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
      threadId: "bot",
      nextRunAt: null,
      lastRunAt: null,
      lastRunStatus: null,
      lastRunError: null,
      recentRuns: [
        {
          firingId: "firing-1",
          status: "completed",
          requestedAt: "2026-11-14T09:00:00.000Z",
          completedAt: "2026-11-14T09:00:05.000Z",
        },
      ],
    },
  ];
  const runDots = () =>
    [...container.querySelectorAll("button")].filter((item) =>
      item.getAttribute("aria-label")?.startsWith("Run on "),
    );
  await open();
  expect(runDots()).toHaveLength(1);
  state.connected = false;
  await open();
  expect(home()?.textContent).toContain("Routines are unavailable while");
  expect(runDots()).toHaveLength(0);
});

it("opens a GOAT 2 chore in Home before any activity and keeps its scoped thread behind Details", async () => {
  const id = "remote:mini:guide";
  state.operate = true;
  state.rows = [
    task(id, "Prepare a travel guide"),
    decode({ kind: "coding", taskId: id, environmentId: "env", threadId: id,
      title: "Prepare a travel guide", state: "bound", workKind: "chore", lastActivityAt: at }),
  ];
  await open();
  await press("Prepare a travel guide");
  expect(container.textContent).toContain("Task started");
  expect(container.textContent).toContain("Getting ready");
  expect(button("Go to thread")).toBeUndefined();
  expect(container.querySelectorAll("[data-safe-view]")).toHaveLength(1);
  expect(button("‹ Back")?.closest("[data-safe-view]")).toBe(home()?.closest("[data-safe-view]"));
  await press("‹ Back");
  expect(button("Details")).toBeUndefined();
  await press("Prepare a travel guide");
  await act(async () => { await import("./MobileGeneralThreadActions"); });
  await press("Pin");
  expect(state.threadAction).toHaveBeenCalledWith("pin", { environmentId: "env", input: { threadId: id } });
  await press("Mark done");
  expect(state.threadAction).toHaveBeenCalledWith("settle", { environmentId: "env", input: { threadId: id } });
  await press("Details");
  expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id });
});


it("keeps the active command inside the native detail sheet and closes it on Back", async () => {
  state.rows = [
    task("work", "Review notes"),
    decode({ kind: "coding", taskId: "work", environmentId: "env", threadId: "work",
      title: "Review notes", state: "bound", workKind: "chore", lastActivityAt: at }),
  ];
  state.runs = [{ id: "current", status: "running", startedAt: at }];
  state.messages = [
    { item: { id: "old", runId: "previous", type: "assistant_message", text: "Previous answer" } },
    { item: { id: "cmd", runId: "current", type: "command_execution", status: "running", input: "cat notes.txt" } },
  ];
  await open();
  await press("Review notes");
  expect(container.textContent).not.toContain("Previous answer");
  expect(container.textContent).not.toContain("cat notes.txt");
  await press("Gathering information");
  expect(container.textContent).toContain("cat notes.txt");
  const detail = container.querySelector<HTMLElement>("[data-safe-provider] [data-safe-provider] [data-safe-view]");
  expect(detail?.textContent).toContain("cat notes.txt");
  expect(detail?.style.paddingBottom).toBe("34px");
  const back = [...container.querySelectorAll('button[aria-label="System back"]')].at(-1);
  await act(async () => (back as HTMLButtonElement).click());
  expect(container.textContent).not.toContain("cat notes.txt");
  expect(button("Details")).toBeDefined();
});

it("finishes a cached running task from its live worker and ignores an older attempt", async () => {
  state.rows = [
    task("trip", "Plan a trip"),
    decode({ kind: "coding", taskId: "trip", environmentId: "env", threadId: "trip",
      title: "Plan a trip", state: "bound", workKind: "chore", lastActivityAt: at }),
  ];
  state.runs = [{ id: "old", status: "completed", completedAt: Date.parse(at) - 1000 }];
  state.messages = [{ item: { id: "a", runId: "old", type: "assistant_message", text: "Old result" } }];
  await open();
  await press("Plan a trip");
  expect(container.textContent).not.toContain("Old result");
  expect(container.textContent).toContain("Getting ready");
  state.runs = [...state.runs, { id: "fresh", status: "completed", completedAt: Date.parse(at) + 1000 }];
  state.messages = [...state.messages, { item: { id: "b", runId: "fresh", type: "assistant_message", text: "New result" } }];
  await press("Getting ready");
  expect(container.textContent).toContain("New result");
  expect(container.textContent).not.toContain("Old result");
});
