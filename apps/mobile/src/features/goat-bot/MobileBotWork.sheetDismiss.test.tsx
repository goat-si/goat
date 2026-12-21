// @vitest-environment jsdom
import "./goatBotNativeModules.testkit";
import "./mobileBotWorkSafeArea.testkit";
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { BotId, BotThreadRow, ChannelTaskId, EnvironmentId, ThreadId } from "@goat2/contracts";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

vi.mock("./useMobileBotComputers", () => ({ useMobileBotComputers: () => [] }));
vi.mock("../../lib/appState", async (original) => ({
  ...(await original<typeof import("../../lib/appState")>()),
  useReduceMotionEnabled: () => false,
}));

type Props = Record<string, unknown> & { children?: ReactNode };

const nativePlatform = vi.hoisted(() => ({ OS: "ios" as "ios" | "android" }));
const modalEvents = vi.hoisted(() => ({
  dismissCallbacks: [] as Array<() => void>,
  visibleCount: 0,
}));

vi.mock("../../state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("react-native", () => ({
  StyleSheet: { absoluteFill: {}, hairlineWidth: 1 },
  Platform: nativePlatform,
  Switch: () => null,
  View: (props: Props) => <div data-testid={props.testID as string | undefined}>{props.children}</div>,
  ScrollView: (props: Props) => <div>{props.children}</div>,
  TextInput: (props: { accessibilityLabel?: string }) => <input aria-label={props.accessibilityLabel} />,
  Modal: (
    props: Props & {
      visible: boolean;
      onRequestClose?: () => void;
      onDismiss?: () => void;
    },
  ) => {
    if (props.visible) {
      return (
        <div data-modal-visible="true">
          <button aria-label="System back" onClick={props.onRequestClose} />
          {props.children}
        </div>
      );
    }
    return props.onDismiss ? (
      <button
        aria-label="Modal dismissed"
        onClick={props.onDismiss}
        ref={(node) => {
          if (node && props.onDismiss) modalEvents.dismissCallbacks.push(props.onDismiss);
        }}
      />
    ) : null;
  },
  Alert: { alert: vi.fn() },
  AccessibilityInfo: { announceForAccessibility: () => {} },
  Text: (props: Props) => <span>{props.children}</span>,
  Pressable: (
    props: Props & {
      onPress?: () => void;
      accessibilityLabel?: string;
      disabled?: boolean;
    },
  ) => (
    <button
      onClick={props.onPress}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("react-native-reanimated", () => {
  const chain = { duration: () => chain, reduceMotion: () => chain };
  return {
    default: { View: ({ children }: { children?: ReactNode }) => <div>{children}</div> },
    FadeIn: chain,
    ReduceMotion: { System: "system" },
  };
});
vi.mock("@legendapp/list/react-native", async () =>
  (await import("./mobileBotHomeListTestHarness")).mockMobileBotHomeList(),
);
vi.mock("./MobileBotRowMenu", () => ({
  MobileBotRowMenu: (props: { label: string; row?: ReactNode }) => (
    <>
      {props.row}
      <button aria-label={props.label} />
    </>
  ),
}));

const state = vi.hoisted(() => ({
  rows: [] as BotThreadRow[],
  followedThreads: [] as Array<{ environmentId: EnvironmentId; threadId: ThreadId; status?: string }>,
  openTask: vi.fn(),
  openThread: vi.fn(),
  onBack: vi.fn(),
}));

vi.mock("@effect/atom-react", () => ({ useAtomValue: () => true, RegistryContext: { _currentValue: {} } }));
vi.mock("../../state/use-atom-command", () => ({ useAtomCommand: () => vi.fn(async () => ({ _tag: "Success" })) }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("react-native-keyboard-controller", () => ({
  KeyboardEvents: { addListener: () => ({ remove: () => {} }) },
}));
vi.mock("../../state/channels", () => ({
  channelEnvironment: {
    homeCurrentOpenableWorkAtom: () => "home-current",
    listBotThreads: () => "task",
    listChildWork: () => "child",
    remoteWorkOpenable: () => "openable",
    updateTaskView: { permissionAtom: () => "update-permission" },
    retryTask: { label: "retry", permissionAtom: () => "permission" },
    stopFollowingThread: { permissionAtom: () => "stop-follow" },
  },
}));
vi.mock("../../state/server", () => ({
  serverEnvironment: {
    scheduledTasksLive: () => "routines",
    upsertScheduledTask: { permissionAtom: () => "permission" },
    setScheduledTaskEnabled: { permissionAtom: () => "permission" },
    runScheduledTaskNow: { permissionAtom: () => "permission" },
  },
}));
vi.mock("../../state/entities", () => ({
  useThreadShell: () => ({ id: "bot", projectId: "bot-project", modelSelection: null }),
  useQuietThreadShell: () => ({ id: "followed-1", title: "Followed worker thread" }),
}));
vi.mock("@expo/ui/community/datetime-picker", () => ({ DateTimePicker: () => null }));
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
                goatBotChildWork: true,
                goatBotMembers: true,
                goatBotThreadFollows: true,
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
      key === "task"
        ? { rows: state.rows, remoteWork: [], followedThreads: state.followedThreads }
        : key === "child"
          ? { groups: [] }
          : key === "routines"
            ? { tasks: [] }
            : null,
    error: null,
    cause: null,
    isPending: false,
    isSuccess: key !== null,
    refresh: vi.fn(),
  }),
}));
vi.mock("../../state/use-thread-detail", () => ({
  useThreadDetail: () => ({ status: "live", data: Option.some({ runs: [] }), error: Option.none() }),
  useThreadVisibleTurnItems: () => [],
}));
vi.mock("../settings/appearance/useScaledTextRole", () => ({ useScaledTextRole: () => ({}) }));
vi.mock("./GoatBotFace", () => ({ GoatBotFaceAvatar: () => null }));
vi.mock("./GoatBotTaskRow", () => ({ GoatBotTaskRow: () => null }));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./MobileBotStatusCard", () => ({
  MobileBotStatusCard: (props: { onOpenTask: (id: ChannelTaskId) => void }) => (
    <button onClick={() => props.onOpenTask(ChannelTaskId.make("t1"))}>Open status task</button>
  ),
}));
vi.mock("./MobileBotChannelsRow", () => ({ MobileBotChannelsRow: () => null }));
vi.mock("./MobileBotComputer", () => ({ MobileBotComputer: () => null }));
vi.mock("./MobileBotLibrary", () => ({ MobileBotLibrary: () => null }));
vi.mock("./MobileBotMemory", () => ({ MobileBotMemory: () => null }));
vi.mock("./MobileBotRoutines", () => ({ MobileBotRoutines: () => null }));
vi.mock("./goatBotHomeMode", async (original) => ({
  ...(await original<typeof import("./goatBotHomeMode")>()),
  pickMobileGoatBotHomeEnvironment: () => ({
    environmentId: EnvironmentId.make("env"),
    connected: true,
    label: "mac-studio",
  }),
}));
vi.mock("./useMobileGoatBotHomeMode", () => ({
  useMobileGoatBotHomeMode: () => ({ environments: [], botRef: { threadId: "bot" } }),
}));
vi.mock("./GoatBotMarkdown", () => ({
  GoatBotMarkdown: (props: { text: string }) => <span>{props.text}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: { label: string; onPress: () => void }) => (
    <button onClick={props.onPress}>{props.label}</button>
  ),
}));
vi.mock("../board", () => ({
  MobileBoardHandoff: () => null,
}));

import { MobileBotWork } from "./MobileBotWork";
import { useAfterSheetGone } from "./useAfterSheetGone";

const at = "2026-12-20T09:00:00.000Z";
const decode = Schema.decodeUnknownSync(BotThreadRow);
const taskRow = (taskId: string, title: string, worker?: string) =>
  decode({
    kind: "task",
    task: { taskId, title, status: "running", updatedAt: at },
    view: { taskId, pinnedAt: null, doneAt: null, readThrough: null },
    lastActivityAt: at,
    unread: false,
    mainMessagesSinceQuiet: 0,
    ...(worker ? { worker: { environmentId: "env", threadId: worker } } : {}),
  });
const codingRow = (taskId: string, threadId: string, title: string, workKind?: "coding" | "chore") =>
  decode({
    kind: "coding",
    taskId,
    environmentId: "env",
    threadId,
    title,
    state: "bound",
    ...(workKind ? { workKind } : {}),
    lastActivityAt: at,
  });

const shuffle = {
  botId: BotId.make("shuffle"),
  environmentId: EnvironmentId.make("env"),
  threadId: ThreadId.make("shuffle-thread"),
  name: "셔플",
  defaultModelSelection: null,
};

function Harness(props: {
  readonly taskId?: ChannelTaskId;
  readonly visible?: boolean;
  readonly onBack?: () => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button onClick={() => setOpen(true)}>Open Home</button>
      <MobileBotWork
        visible={props.visible ?? true}
        open={open}
        onOpenChange={setOpen}
        taskId={props.taskId}
        member={shuffle}
        onBack={props.onBack}
        onOpenTask={state.openTask}
        onOpenThread={state.openThread}
      />
    </>
  );
}

let root: ReturnType<typeof createRoot> | undefined;
const container = document.createElement("div");

afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  nativePlatform.OS = "ios";
  state.rows = [];
  state.followedThreads = [];
  state.openTask.mockReset();
  state.openThread.mockReset();
  state.onBack.mockReset();
  modalEvents.dismissCallbacks = [];
});

async function mount(node: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  root ??= createRoot(container);
  await act(async () => root?.render(node));
}

const findButton = (label: string) =>
  [...container.querySelectorAll("button")].find(
    (item) =>
      item.textContent === label ||
      item.getAttribute("aria-label") === label ||
      item.getAttribute("aria-label")?.startsWith(`${label}, `) === true,
  );

async function press(label: string) {
  const target = findButton(label);
  expect(target, label).toBeDefined();
  await act(async () => target?.click());
}

describe("MobileBotWork iOS modal dismissal ordering before stack push/pop", () => {
  it("defers Go to thread and Open task from Home Peek until the iOS Modal finishes dismissing", async () => {
    state.rows = [taskRow("t1", "Build release", "worker-1")];
    await mount(<Harness />);
    await press("Open Home");
    await press("Build release");
    await press("Go to thread");

    // Modal is closed, and stack push MUST NOT fire before iOS onDismiss completes.
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(state.openThread).not.toHaveBeenCalled();

    await press("Modal dismissed");
    expect(state.openThread).toHaveBeenCalledTimes(1);
    expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id: "worker-1" });

    // Reopen Home and test Open task deferral as well.
    await press("Open Home");
    await press("Build release");
    await press("Open task");
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(state.openTask).not.toHaveBeenCalled();

    await press("Modal dismissed");
    expect(state.openTask).toHaveBeenCalledTimes(1);
    expect(state.openTask).toHaveBeenCalledWith("t1", "Build release");
  });

  it("closes the Home sheet and defers followed-thread navigation until iOS onDismiss", async () => {
    state.followedThreads = [
      { environmentId: EnvironmentId.make("env"), threadId: ThreadId.make("followed-1") },
    ];
    await mount(<Harness />);
    await press("Open Home");
    await press("Followed worker thread");

    // Previously followed threads left the Modal open (visible=true) while pushing Thread underneath.
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(state.openThread).not.toHaveBeenCalled();

    await press("Modal dismissed");
    expect(state.openThread).toHaveBeenCalledTimes(1);
    expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id: "followed-1" });
  });

  it("defers status card Open task until iOS onDismiss and drops navigation if closed manually", async () => {
    state.rows = [taskRow("t1", "Build release")];
    await mount(<Harness />);
    await press("Open Home");
    await press("Open status task");

    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(state.openTask).not.toHaveBeenCalled();

    await press("Modal dismissed");
    expect(state.openTask).toHaveBeenCalledTimes(1);
    expect(state.openTask).toHaveBeenCalledWith("t1", undefined);

    // Reopen Home, stage a close without navigation (manual Close), and confirm stale trips stay cleared.
    state.openTask.mockReset();
    await press("Open Home");
    await press("Close");
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    await press("Modal dismissed");
    expect(state.openTask).not.toHaveBeenCalled();
  });

  it("dismisses direct chore timeline full-screen Modal before pushing Details or popping Back on iOS", async () => {
    state.rows = [
      taskRow("t-chore", "Travel guide"),
      codingRow("t-chore", "guide-worker", "Travel guide", "chore"),
    ];
    await mount(<Harness taskId={ChannelTaskId.make("t-chore")} onBack={state.onBack} />);
    expect(container.querySelector('[data-modal-visible="true"]')).not.toBeNull();

    // Tapping Details must hide the full-screen Modal first and push Thread only after onDismiss.
    await press("Details");
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(state.openThread).not.toHaveBeenCalled();

    await press("Modal dismissed");
    expect(state.openThread).toHaveBeenCalledTimes(1);
    expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id: "guide-worker" });

    // Simulate returning from Thread (blur -> focus) and tapping ‹ Back on the direct timeline.
    await mount(<Harness taskId={ChannelTaskId.make("t-chore")} visible={false} onBack={state.onBack} />);
    await mount(<Harness taskId={ChannelTaskId.make("t-chore")} visible onBack={state.onBack} />);
    expect(container.querySelector('[data-modal-visible="true"]')).not.toBeNull();

    await press("‹ Back");
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(state.onBack).not.toHaveBeenCalled();

    await press("Modal dismissed");
    expect(state.onBack).toHaveBeenCalledTimes(1);
  });

  it("recovers direct chore timeline if direct drops mid-dismiss or navigation stays focused (no blank deadlock)", async () => {
    const choreRows = [
      taskRow("t-chore", "Travel guide"),
      codingRow("t-chore", "guide-worker", "Travel guide", "chore"),
    ];
    state.rows = choreRows;
    await mount(<Harness taskId={ChannelTaskId.make("t-chore")} onBack={state.onBack} />);
    expect(container.querySelector('[data-modal-visible="true"]')).not.toBeNull();

    // Start dismissing via Details, then transiently lose `direct` before iOS onDismiss fires.
    await press("Details");
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    state.rows = [taskRow("t-chore", "Travel guide")];
    await mount(<Harness taskId={ChannelTaskId.make("t-chore")} onBack={state.onBack} />);

    // Restoring `direct` must reopen the modal cleanly rather than staying wedged with visible=false.
    state.rows = choreRows;
    await mount(<Harness taskId={ChannelTaskId.make("t-chore")} onBack={state.onBack} />);
    expect(container.querySelector('[data-modal-visible="true"]')).not.toBeNull();
    expect(state.openThread).not.toHaveBeenCalled();

    // Now complete Details dismissal while staying focused (`visible` never flips false):
    // must transition out of closing without re-opening modal or leaving a dead blank view.
    await press("Details");
    await press("Modal dismissed");
    expect(state.openThread).toHaveBeenCalledTimes(1);
    expect(container.querySelector('[data-modal-visible="true"]')).toBeNull();
    expect(container.textContent).toContain("Travel guide");
  });

  it("runs immediately on Android where Modal has no onDismiss callback", async () => {
    nativePlatform.OS = "android";
    state.rows = [taskRow("t1", "Build release", "worker-1")];
    await mount(<Harness />);
    await press("Open Home");
    await press("Build release");
    await press("Go to thread");

    expect(state.openThread).toHaveBeenCalledTimes(1);
    expect(state.openThread).toHaveBeenCalledWith({ environmentId: "env", id: "worker-1" });
  });

  it("fires held navigation even when onDismiss runs synchronously before a re-render commits", async () => {
    const ran = vi.fn();
    let api: ReturnType<typeof useAfterSheetGone> | null = null;
    function Probe() {
      api = useAfterSheetGone(true, true, "scope-1");
      return null;
    }
    await mount(<Probe />);
    act(() => {
      api!.hold(ran);
      api!.gone();
    });
    expect(ran).toHaveBeenCalledTimes(1);
  });
});
