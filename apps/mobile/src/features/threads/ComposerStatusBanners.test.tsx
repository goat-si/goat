import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../../../../../packages/client-runtime/src/goat2/threadProjection";
import { projectShellSnapshot } from "../../../../../packages/client-runtime/src/goat2/shellProjection";
import { presentThreadShell } from "@goat2/client-runtime/state/shell";
import { presentRunStartHold, presentRunStop } from "@goat2/client-runtime/state/thread-execution";
import {
  deriveThreadTurnSubagents,
  resolveSubagentPillSegment,
} from "@goat2/client-runtime/state/thread-subagents";
import { childThreadInputsTitle } from "@goat2/client-runtime/state/threads";
import {
  EnvironmentId,
  NodeId,
  PlanId,
  RunId,
  ThreadId,
  ThreadPullRequestLink,
  type OrchestrationV2ProviderGoal,
  type OrchestrationV2ThreadProjection,
} from "@goat2/contracts";
import { derivePendingBackgroundWork } from "@goat2/shared/orchestrationV2PendingBackgroundWork";
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "ios", select: (opts: { ios?: unknown; default?: unknown }) => opts.ios ?? opts.default },
  View: ({ children, accessibilityLabel }: { children?: ReactNode; accessibilityLabel?: string }) => (
    <div aria-label={accessibilityLabel}>{children}</div>
  ),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
  Pressable: (props: {
    className?: string;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean; disabled?: boolean };
    disabled?: boolean;
    children?: ReactNode;
    onPress?: () => void;
  }) => (
    <button
      className={props.className}
      aria-label={props.accessibilityLabel}
      aria-expanded={props.accessibilityState?.expanded}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
  useWindowDimensions: () => ({ width: 390, height: 844 }),
}));

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
    createAnimatedComponent: <T,>(Component: T) => Component,
  },
  Easing: { out: () => () => 0, cubic: () => 0 },
  FadeIn: { duration: () => ({ delay: () => ({ reduceMotion: () => undefined }), reduceMotion: () => undefined }) },
  FadeOut: { duration: () => ({ reduceMotion: () => undefined }) },
  LayoutAnimationConfig: ({ children }: { children?: ReactNode }) => <>{children}</>,
  ReduceMotion: { System: 0 },
  useAnimatedStyle: () => ({}),
  useReducedMotion: () => true,
  useSharedValue: <T,>(initial: T) => ({ value: initial, set: vi.fn() }),
  withTiming: <T,>(value: T) => value,
}));

vi.mock("expo-glass-effect", () => ({
  GlassContainer: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  GlassView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("uniwind", () => ({
  withUniwind: <T,>(Component: T) => Component,
}));

vi.mock("../../native/native-glass", () => ({
  NATIVE_LIQUID_GLASS_SUPPORTED: false,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));

vi.mock("../../components/ui/AppActivityIndicator", () => ({
  AppActivityIndicator: () => <span data-spinner="true" />,
}));

vi.mock("../../components/ui/ControlPill", () => ({
  ControlPill: (props: { accessibilityLabel?: string; onPress?: () => void }) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress} />
  ),
}));

vi.mock("../browser/browser-preview-button", () => ({
  BrowserPreviewButton: () => null,
}));

vi.mock("../devices/device-preview-button", () => ({
  DevicePreviewButton: () => null,
}));

vi.mock("./thread-work-log", () => ({
  ShimmeringWorkContent: (props: { label: string }) => <span>{props.label}</span>,
}));

vi.mock("./use-visible-second-clock", () => ({
  useVisibleSecondClock: () => Date.parse("2026-12-03T10:00:15.000Z"),
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("../../components/ui/Dialog", () => ({
  alert: vi.fn(),
  confirm: vi.fn(),
}));

vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    runStopAtom: vi.fn(),
    startHoldAtom: vi.fn(),
    threadAtom: vi.fn(),
  },
}));

vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: {
    stopHeldTurn: { permissionAtom: vi.fn() },
  },
}));

vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: () => vi.fn(),
}));

import { ComposerStatusBanners } from "./ComposerStatusBanners";
import { deriveComposerTasksFromProjection } from "./composerTasksPresentation";
import { FloatingWorkingControl } from "./floating-working-control";
import {
  backgroundStopThreadIds,
  goalFloatingStatus,
  piExtensionForControl,
  resolveComposerBackgroundPlacement,
} from "./floating-working-status";

type LogLine = Parameters<typeof applyThreadEvents>[2][number];
type ThreadCard = Parameters<typeof projectShellSnapshot>[0][number];
type DecisionItem = NonNullable<Parameters<typeof projectShellSnapshot>[3]>[number];

const ENV_ID = EnvironmentId.make("env-local");
const AT1 = "2026-12-03T10:00:00.000Z";
const AT2 = "2026-12-03T10:00:05.000Z";

type LogLineBody = LogLine extends infer L
  ? L extends LogLine
    ? Omit<L, "v" | "seq" | "at"> & { readonly at?: string }
    : never
  : never;

const line = (seq: number, body: LogLineBody): LogLine =>
  ({ ...body, v: 1, seq, at: body.at ?? AT1 }) as LogLine;

const makeCard = (id: string, overrides: Partial<ThreadCard> = {}): ThreadCard => ({
  id,
  kind: "worker",
  title: id,
  projectId: "proj-1",
  botId: null,
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5.4" },
    runtimeMode: "full-access",
    cwd: "/workspace",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  unread: false,
  latestAnswerExcerpt: "",
  lastActivityAt: AT1,
  updatedAt: AT1,
  createdAt: AT1,
  archivedAt: null,
  epoch: "ep-1",
  followUpMode: "steer",
  appliedSeq: 1,
  cardSeq: 1,
  children: { running: 0, needsYou: 0, total: 0 },
  ...overrides,
});

async function renderIntoDom(element: ReactNode) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  await act(async () => root.render(element));
  return {
    container,
    rerender: async (next: ReactNode) => {
      await act(async () => root.render(next));
    },
    [Symbol.asyncDispose]: () => act(async () => root.unmount()),
  };
}

describe("mobile composer status banners", () => {
  it("shows 6/7 tasks progress from GOAT 2 todo_list items, expands the checklist, and hides once settled & complete", async () => {
    let state = emptyThreadState("parent-1");
    state = applyThreadEvents(state, "parent-1", [
      line(1, {
        type: "thread.created",
        kind: "human",
        title: "Composer status",
        projectId: "proj-1",
        botId: null,
        parent: null,
        followUpMode: "steer",
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
      }),
      line(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        inputIds: ["in-1"],
        engineRef: null,
      }),
      line(3, {
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "todo-1",
          threadId: "parent-1",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 1,
          status: "completed",
          title: null,
          startedAt: AT1,
          completedAt: AT1,
          updatedAt: AT1,
          type: "todo_list",
          planId: "plan-1",
          steps: [
            { id: "s1", text: "Audit v1 mobile status", status: "completed", durationMs: 4_000 },
            { id: "s2", text: "Compare with desktop banners", status: "completed" },
            { id: "s3", text: "Wire task progress banner", status: "completed" },
            { id: "s4", text: "Wire Codex goal progress", status: "completed" },
            { id: "s5", text: "Wire pending background work", status: "completed" },
            { id: "s6", text: "Align child input copy", status: "completed" },
            { id: "s7", text: "Verify mobile composer banners", status: "running" },
          ],
        },
      }),
    ]);

    const projection = projectGoat2Thread(state, { environmentId: "env-local" });
    const snapshot = deriveComposerTasksFromProjection(projection, true);
    expect(snapshot).not.toBeNull();
    expect(snapshot?.countLabel).toBe("6/7 tasks");
    expect(snapshot?.currentStep).toBe("Verify mobile composer banners");

    await using view = await renderIntoDom(
      <ComposerStatusBanners
        tasks={snapshot}
        goal={null}
        activeThreadBusy
        canOperateThread
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
        onSendGoalCommand={vi.fn()}
      />,
    );

    expect(view.container.textContent).toContain("6/7 tasks");
    expect(view.container.textContent).toContain("Verify mobile composer banners");
    expect(view.container.textContent).not.toContain("Audit v1 mobile status");

    const toggle = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label*="Tasks: 6 of 7 complete"]',
    );
    expect(toggle).not.toBeNull();
    await act(async () => toggle!.click());

    expect(view.container.textContent).toContain("Audit v1 mobile status");
    expect(view.container.textContent).toContain("4.0s");
    expect(view.container.textContent).toContain("now");

    // Second tap collapses the checklist back down.
    const collapse = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label*="Collapse tasks: 6 of 7 complete"]',
    );
    expect(collapse).not.toBeNull();
    await act(async () => collapse!.click());
    expect(view.container.textContent).not.toContain("Audit v1 mobile status");

    // Once the run settles with 7/7 completed, the tasks banner hides automatically.
    const settledState = applyThreadEvents(state, "parent-1", [
      line(4, {
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "todo-2",
          threadId: "parent-1",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 2,
          status: "completed",
          title: null,
          startedAt: AT2,
          completedAt: AT2,
          updatedAt: AT2,
          type: "todo_list",
          planId: "plan-1",
          steps: [
            { id: "s1", text: "Audit v1 mobile status", status: "completed" },
            { id: "s2", text: "Verify mobile composer banners", status: "completed" },
          ],
        },
      }),
      line(5, { type: "run.finished", runId: "run-1", outcome: "completed" }),
    ]);
    const settledProjection = projectGoat2Thread(settledState, { environmentId: "env-local" });
    expect(deriveComposerTasksFromProjection(settledProjection, false)).toBeNull();
    // While still running, 2/2 stays visible until the turn settles.
    expect(deriveComposerTasksFromProjection(settledProjection, true)?.countLabel).toBe("2/2 tasks");
  });

  it("derives tasks from v1 projection.plans and ignores superseded plans", () => {
    const now = DateTime.makeUnsafe(AT1);
    const projection = {
      runs: [
        {
          id: RunId.make("run-1"),
          ordinal: 1,
          status: "running",
          startedAt: now,
          providerThreadId: null,
        },
      ],
      plans: [
        {
          id: PlanId.make("old-plan"),
          threadId: ThreadId.make("t-1"),
          runId: RunId.make("run-1"),
          nodeId: NodeId.make("n-1"),
          kind: "todo_list" as const,
          status: "superseded" as const,
          steps: [{ id: "old", text: "Superseded step", status: "pending" as const }],
        },
        {
          id: PlanId.make("live-plan"),
          threadId: ThreadId.make("t-1"),
          runId: RunId.make("run-1"),
          nodeId: NodeId.make("n-2"),
          kind: "todo_list" as const,
          status: "active" as const,
          steps: [{ id: "live", text: "Ship composer status", status: "running" as const }],
        },
      ],
      turnItems: [],
      providerThreads: [],
    } as unknown as Pick<
      OrchestrationV2ThreadProjection,
      "plans" | "turnItems" | "runs" | "providerThreads"
    >;

    const snapshot = deriveComposerTasksFromProjection(projection, true);
    expect(snapshot?.countLabel).toBe("0/1 task");
    expect(snapshot?.currentStep).toBe("Ship composer status");
  });

  it("renders active and paused Codex goal progress using presentProviderGoal with Resume and Clear actions", async () => {
    const activeGoal: OrchestrationV2ProviderGoal = {
      objective: "Keep mobile composer status in sync with desktop",
      status: "active",
      tokensUsed: 12_000,
      tokenBudget: 50_000,
      timeUsedSeconds: 180,
      checks: 2,
    };
    // goalFloatingStatus must respect working=true ("Pursuing goal") and include usage.
    const floating = goalFloatingStatus(activeGoal, true);
    expect(floating.kind).toBe("goal");
    if (floating.kind === "goal") {
      expect(floating.label).toBe("Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks");
    }

    const sendCommand = vi.fn();
    await using view = await renderIntoDom(
      <ComposerStatusBanners
        tasks={null}
        goal={activeGoal}
        activeThreadBusy
        canOperateThread
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
        onSendGoalCommand={sendCommand}
      />,
    );

    expect(view.container.textContent).toContain(
      "Pursuing goal · 12k / 50k tokens · 3m 0s · 2 checks",
    );
    expect(view.container.textContent).toContain(
      "Keep mobile composer status in sync with desktop",
    );
    expect(view.container.querySelector('button[aria-label="Resume goal"]')).toBeNull();

    const clearBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Clear goal"]',
    );
    expect(clearBtn).not.toBeNull();
    await act(async () => clearBtn!.click());
    expect(sendCommand).toHaveBeenCalledWith("/goal clear", "Failed to clear goal.");

    const pausedGoal: OrchestrationV2ProviderGoal = {
      objective: "Finish mobile QA pass",
      status: "paused",
    };
    await view.rerender(
      <ComposerStatusBanners
        tasks={null}
        goal={pausedGoal}
        activeThreadBusy={false}
        canOperateThread
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
        onSendGoalCommand={sendCommand}
      />,
    );

    expect(view.container.textContent).toContain("Goal paused");
    const resumeBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Resume goal"]',
    );
    expect(resumeBtn).not.toBeNull();
    await act(async () => resumeBtn!.click());
    expect(sendCommand).toHaveBeenCalledWith("/goal resume", "Failed to resume goal.");
  });

  it("renders pending background work above the composer from GOAT 2 shell snapshot with open and Stop actions", async () => {
    const parentCard = makeCard("parent-1", { status: "idle" });
    const childCard = makeCard("child-1", {
      title: "Audit composer UX",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:child-1" },
      status: "running",
      activeRunId: "child-run-1",
      activeRunStartedAt: AT2,
    });
    const shellSnap = projectShellSnapshot([parentCard, childCard], [], "env-local", []);
    const parentWire = shellSnap.threads.find((t) => t.id === "parent-1");
    expect(parentWire).toBeDefined();
    const parentShell = presentThreadShell(ENV_ID, parentWire!, null);
    expect(parentShell.pendingBackgroundTasks).toHaveLength(1);

    const onOpen = vi.fn();
    const onStop = vi.fn();
    await using view = await renderIntoDom(
      <ComposerStatusBanners
        tasks={null}
        goal={null}
        activeThreadBusy={false}
        canOperateThread
        pendingBackgroundTasks={parentShell.pendingBackgroundTasks}
        backgroundStopPending={false}
        onOpenBackgroundWork={onOpen}
        onStopBackgroundWork={onStop}
        onSendGoalCommand={vi.fn()}
      />,
    );

    expect(view.container.textContent).toContain("Waiting · Audit composer UX");
    const openBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Waiting · Audit composer UX: Audit composer UX"]',
    );
    expect(openBtn).not.toBeNull();
    await act(async () => openBtn!.click());
    expect(onOpen).toHaveBeenCalledOnce();

    const stopBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Stop background work"]',
    );
    expect(stopBtn).not.toBeNull();
    await act(async () => stopBtn!.click());
    expect(onStop).toHaveBeenCalledOnce();

    await view.rerender(
      <ComposerStatusBanners
        tasks={null}
        goal={null}
        activeThreadBusy={false}
        canOperateThread
        pendingBackgroundTasks={parentShell.pendingBackgroundTasks}
        backgroundStopPending
        onOpenBackgroundWork={onOpen}
        onStopBackgroundWork={onStop}
        onSendGoalCommand={vi.fn()}
      />,
    );
    expect(view.container.textContent).toContain("Stopping...");
    expect(
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Stop background work"]')
        ?.disabled,
    ).toBe(true);

    // Multi-item background work summarizes counts and lists labels.
    await view.rerender(
      <ComposerStatusBanners
        tasks={null}
        goal={null}
        activeThreadBusy={false}
        canOperateThread
        pendingBackgroundTasks={[
          ...parentShell.pendingBackgroundTasks,
          { taskId: "cmd-1", kind: "command", description: "pnpm test" },
        ]}
        backgroundStopPending={false}
        onOpenBackgroundWork={onOpen}
        onStopBackgroundWork={onStop}
        onSendGoalCommand={vi.fn()}
      />,
    );
    expect(view.container.textContent).toContain("Waiting on 1 subagent and 1 command");
    expect(view.container.textContent).toContain("Audit composer UX, pnpm test");
  });

  it("shows running subagent pill and shared childThreadInputsTitle waiting pill in FloatingWorkingControl from GOAT 2 state", async () => {
    let state = emptyThreadState("parent-1");
    state = applyThreadEvents(state, "parent-1", [
      line(1, {
        type: "thread.created",
        kind: "human",
        title: "Coordinator",
        projectId: "proj-1",
        botId: null,
        parent: null,
        followUpMode: "steer",
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
      }),
      line(2, {
        type: "run.started",
        runId: "run-1",
        generation: 1,
        inputIds: ["in-1"],
        engineRef: null,
      }),
      line(3, {
        type: "child.started",
        childThreadId: "child-1",
        task: "Check mobile status",
        byItemId: "mcp:run-1:task.create:child-1",
      }),
      line(4, {
        type: "child.started",
        childThreadId: "child-2",
        task: "Check design gate",
        byItemId: "mcp:run-1:task.create:child-2",
      }),
      line(5, {
        type: "child.reported",
        childThreadId: "child-2",
        childRunId: "child-run-2",
        childCursor: { epoch: "ep-1", seq: 2 },
        status: "completed",
        summary: "All green",
      }),
    ]);

    const child1Card = makeCard("child-1", {
      title: "Mobile status worker",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:child-1" },
      status: "needs_you",
      activeRunId: "child-run-1",
      activeRunStartedAt: AT2,
      needsYou: { kind: "approval", summary: "Run tests" },
      needsYouAt: AT2,
    });
    const child2Card = makeCard("child-2", {
      title: "Design gate worker",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:child-2" },
      status: "idle",
      latestRunOutcome: "completed",
      latestRunCompletedAt: AT2,
    });
    const child3Card = makeCard("child-3", {
      title: "Copy reviewer",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:child-3" },
      status: "needs_you",
      activeRunId: "child-run-3",
      activeRunStartedAt: AT2,
      needsYou: { kind: "question", summary: "Which copy?" },
      needsYouAt: AT2,
    });

    const projection = projectGoat2Thread(state, {
      environmentId: "env-local",
      childCards: [child1Card, child2Card],
    });
    const agents = resolveSubagentPillSegment(deriveThreadTurnSubagents(projection));
    expect(agents).toEqual({
      label: "1/2",
      accessibilityLabel: "1 of 2 agents working",
    });

    const inbox: DecisionItem[] = [
      {
        id: "dec-1",
        kind: "approval",
        status: "open",
        summary: "Run tests",
        createdAt: AT2,
        dock: { threadId: "child-1", requestId: "req-1" },
      } as unknown as DecisionItem,
      {
        id: "dec-2",
        kind: "question",
        status: "open",
        summary: "Which copy?",
        createdAt: AT2,
        dock: { threadId: "child-3", requestId: "req-2" },
      } as unknown as DecisionItem,
    ];
    const shellSnap = projectShellSnapshot(
      [makeCard("parent-1"), child1Card, child3Card],
      [],
      "env-local",
      inbox,
    );
    const waitingChildren = shellSnap.threads
      .filter((t) => t.id === "child-1" || t.id === "child-3")
      .map((t) => presentThreadShell(ENV_ID, t, null));

    expect(childThreadInputsTitle([waitingChildren[0]!])).toBe("Subagent needs approval");
    expect(childThreadInputsTitle([waitingChildren[1]!])).toBe("Subagent needs input");
    expect(childThreadInputsTitle(waitingChildren)).toBe("2 subagents need you");

    const openAgents = vi.fn();
    const openChild = vi.fn();
    await using view = await renderIntoDom(
      <FloatingWorkingControl
        colorScheme="light"
        status={{
          kind: "child-input",
          label: childThreadInputsTitle(waitingChildren),
          accessibilityLabel: "Open approval from Mobile status worker",
          onPress: openChild,
        }}
        devicePreview={null}
        browserPreview={null}
        showScrollToEnd={false}
        onScrollToEnd={vi.fn()}
        agents={agents}
        onOpenAgents={openAgents}
        queuedCount={0}
        onOpenQueue={vi.fn()}
      />,
    );

    expect(view.container.textContent).toContain("2 subagents need you");
    expect(view.container.textContent).toContain("1/2");

    const agentsBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="1 of 2 agents working"]',
    );
    expect(agentsBtn).not.toBeNull();
    await act(async () => agentsBtn!.click());
    expect(openAgents).toHaveBeenCalledOnce();

    const childBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Open approval from Mobile status worker"]',
    );
    expect(childBtn).not.toBeNull();
    await act(async () => childBtn!.click());
    expect(openChild).toHaveBeenCalledOnce();
  });

  it("folds one waiting child, one watched PR, agents, and one queued message into a single capsule row with one Stop", async () => {
    const parentCard = makeCard("parent-1", { status: "idle" });
    const childCard = makeCard("child-1", {
      title: "Audit composer UX",
      parent: { threadId: "parent-1", byItemId: "mcp:run-1:task.create:child-1" },
      status: "running",
      activeRunId: "child-run-1",
      activeRunStartedAt: AT2,
    });
    const shellSnap = projectShellSnapshot([parentCard, childCard], [], "env-local", []);
    const parentWire = shellSnap.threads.find((t) => t.id === "parent-1");
    expect(parentWire).toBeDefined();
    const parentShell = presentThreadShell(ENV_ID, parentWire!, null);
    const watchedPr = Schema.decodeUnknownSync(ThreadPullRequestLink)({
      host: "github.com",
      repository: "acme/goat",
      number: 42,
      url: "https://github.com/acme/goat/pull/42",
      source: "manual",
      linkedAt: AT1,
      snapshot: {
        state: "open",
        title: "Single status capsule",
        headBranch: "feat/capsule",
        baseBranch: "goat2",
        isDraft: false,
        updatedAt: AT1,
        syncedAt: AT1,
        checksState: "pending",
        reviewDecision: "review-required",
      },
      stack: null,
      watch: {
        startedAt: AT1,
        headSha: "abc1234",
        failedChecks: [],
        passed: false,
        remarksThrough: AT1,
        remarkIds: [],
        conflicting: false,
        wakes: 0,
        checksPending: true,
      },
    });
    // Derive the PR watch task through the shared projection used for v1/watched PR threads.
    const prWatchTasks = derivePendingBackgroundWork({
      latestRun: null,
      providerThreads: [],
      turnItems: [],
      pullRequests: [watchedPr],
    });
    const combinedTasks = [...parentShell.pendingBackgroundTasks, ...prWatchTasks];
    expect(backgroundStopThreadIds(parentShell.id, parentShell.pendingBackgroundTasks, false)).toEqual([
      ThreadId.make("child-1"),
      parentShell.id,
    ]);

    const onOpenBackground = vi.fn();
    const onOpenAgents = vi.fn();
    const onOpenQueue = vi.fn();
    const onStopBackground = vi.fn();
    const agents = { label: "1/1", accessibilityLabel: "1 of 1 agents working" };

    const placement = resolveComposerBackgroundPlacement({
      baseStatus: null,
      suppressed: false,
      pendingBackgroundTasks: combinedTasks,
      pullRequests: [watchedPr],
      activeThreadBusy: false,
      canOperateThread: true,
      stopping: false,
      availableWidth: 390,
      showScrollToEnd: false,
      agents,
      queuedCount: 1,
      devicePreviewCount: 0,
      browserTabCount: 0,
      onOpenBackgroundWork: onOpenBackground,
      onStopBackgroundWork: onStopBackground,
    });

    expect(placement.cardBackgroundTasks).toEqual([]);
    expect(placement.floatingStatus?.kind).toBe("background");
    expect(placement.effectiveBackgroundTasks).toHaveLength(2);

    await using view = await renderIntoDom(
      <div data-testid="composer-status-surface">
        <div data-testid="floating-capsule">
          <FloatingWorkingControl
            colorScheme="light"
            status={placement.floatingStatus}
            extensionStatus={piExtensionForControl(placement.floatingStatus, null)}
            devicePreview={null}
            browserPreview={null}
            showScrollToEnd={false}
            onScrollToEnd={vi.fn()}
            agents={agents}
            onOpenAgents={onOpenAgents}
            queuedCount={1}
            onOpenQueue={onOpenQueue}
          />
        </div>
        <div data-testid="composer-banners">
          <ComposerStatusBanners
            tasks={null}
            goal={null}
            activeThreadBusy={false}
            canOperateThread
            pendingBackgroundTasks={placement.cardBackgroundTasks}
            backgroundStopPending={false}
            onOpenBackgroundWork={onOpenBackground}
            onStopBackgroundWork={onStopBackground}
            onSendGoalCommand={vi.fn()}
          />
        </div>
      </div>,
    );

    const capsuleEl = view.container.querySelector('[data-testid="floating-capsule"]')!;
    const bannersEl = view.container.querySelector('[data-testid="composer-banners"]')!;
    expect(capsuleEl.textContent).toContain("Waiting · Audit composer UX +1");
    expect(capsuleEl.textContent).toContain("1/1");
    expect(capsuleEl.textContent).toContain("1 queued");
    expect(bannersEl.textContent).toBe("");

    const stopButtons = view.container.querySelectorAll<HTMLButtonElement>(
      'button[aria-label="Stop background work"]',
    );
    expect(stopButtons).toHaveLength(1);

    const openBackgroundBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Waiting on 1 subagent and 1 monitor: Audit composer UX, Watching pull request #42"]',
    );
    expect(openBackgroundBtn).not.toBeNull();
    await act(async () => openBackgroundBtn!.click());
    expect(onOpenBackground).toHaveBeenCalledOnce();

    const agentsBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="1 of 1 agents working"]',
    );
    expect(agentsBtn).not.toBeNull();
    await act(async () => agentsBtn!.click());
    expect(onOpenAgents).toHaveBeenCalledOnce();

    const queueBtn = view.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Open queue, 1 messages"]',
    );
    expect(queueBtn).not.toBeNull();
    await act(async () => queueBtn!.click());
    expect(onOpenQueue).toHaveBeenCalledOnce();

    await act(async () => stopButtons[0]!.click());
    expect(onStopBackground).toHaveBeenCalledOnce();

    // Narrow width fallback: when segments leave too little room for the label,
    // move background work to the card while keeping exactly one Stop total.
    const narrowPlacement = resolveComposerBackgroundPlacement({
      baseStatus: null,
      suppressed: false,
      pendingBackgroundTasks: parentShell.pendingBackgroundTasks,
      pullRequests: [watchedPr],
      activeThreadBusy: false,
      canOperateThread: true,
      stopping: false,
      availableWidth: 260,
      showScrollToEnd: true,
      agents,
      queuedCount: 1,
      devicePreviewCount: 1,
      browserTabCount: 1,
      onOpenBackgroundWork: onOpenBackground,
      onStopBackgroundWork: onStopBackground,
    });
    expect(narrowPlacement.floatingStatus).toBeNull();
    expect(narrowPlacement.cardBackgroundTasks).toHaveLength(2);

    await view.rerender(
      <div data-testid="composer-status-surface">
        <div data-testid="floating-capsule">
          <FloatingWorkingControl
            colorScheme="light"
            status={narrowPlacement.floatingStatus}
            devicePreview={{ count: 1, onPress: vi.fn() }}
            browserPreview={{ count: 1, onPress: vi.fn() }}
            showScrollToEnd
            onScrollToEnd={vi.fn()}
            agents={agents}
            onOpenAgents={onOpenAgents}
            queuedCount={1}
            onOpenQueue={onOpenQueue}
          />
        </div>
        <div data-testid="composer-banners">
          <ComposerStatusBanners
            tasks={null}
            goal={null}
            activeThreadBusy={false}
            canOperateThread
            pendingBackgroundTasks={narrowPlacement.cardBackgroundTasks}
            backgroundStopPending={false}
            onOpenBackgroundWork={onOpenBackground}
            onStopBackgroundWork={onStopBackground}
            onSendGoalCommand={vi.fn()}
          />
        </div>
      </div>,
    );

    const narrowStopButtons = view.container.querySelectorAll<HTMLButtonElement>(
      'button[aria-label="Stop background work"]',
    );
    expect(narrowStopButtons).toHaveLength(1);
    expect(view.container.querySelector('[data-testid="floating-capsule"]')?.textContent).not.toContain(
      "Stop",
    );
    expect(view.container.querySelector('[data-testid="composer-banners"]')?.textContent).toContain(
      "Waiting on 1 subagent and 1 monitor",
    );
  });

  it("keeps tasks and goal banners separate while folding watched PR checks/reviews into the capsule", async () => {
    const reviewPr = Schema.decodeUnknownSync(ThreadPullRequestLink)({
      host: "github.com",
      repository: "acme/goat",
      number: 99,
      url: "https://github.com/acme/goat/pull/99",
      source: "manual",
      linkedAt: AT1,
      snapshot: {
        state: "open",
        title: "Review PR",
        headBranch: "feat/review-pr",
        baseBranch: "goat2",
        isDraft: false,
        updatedAt: AT1,
        syncedAt: AT1,
        checksState: "passing",
        reviewDecision: "review-required",
      },
      stack: null,
      watch: {
        startedAt: AT1,
        headSha: "def5678",
        failedChecks: [],
        passed: true,
        remarksThrough: AT1,
        remarkIds: [],
        conflicting: false,
        wakes: 0,
        checksPending: false,
      },
    });

    const placement = resolveComposerBackgroundPlacement({
      baseStatus: null,
      suppressed: false,
      pendingBackgroundTasks: [],
      pullRequests: [reviewPr],
      activeThreadBusy: false,
      canOperateThread: true,
      stopping: false,
      availableWidth: 390,
      showScrollToEnd: false,
      agents: null,
      queuedCount: 0,
      devicePreviewCount: 1,
      browserTabCount: 0,
      onOpenBackgroundWork: vi.fn(),
      onStopBackgroundWork: vi.fn(),
    });

    expect(placement.floatingStatus).toMatchObject({
      kind: "background",
      label: "Waiting · PR #99 review",
      icon: "eye",
    });
    expect(placement.cardBackgroundTasks).toEqual([]);

    const goal: OrchestrationV2ProviderGoal = {
      objective: "Land single status capsule",
      status: "active",
    };

    await using view = await renderIntoDom(
      <div>
        <FloatingWorkingControl
          colorScheme="light"
          status={placement.floatingStatus}
          devicePreview={{ count: 1, onPress: vi.fn() }}
          browserPreview={null}
          showScrollToEnd={false}
          onScrollToEnd={vi.fn()}
          agents={null}
          onOpenAgents={vi.fn()}
          queuedCount={0}
          onOpenQueue={vi.fn()}
        />
        <ComposerStatusBanners
          tasks={{
            runId: RunId.make("run-1"),
            explanation: null,
            countLabel: "1/2 tasks",
            currentStep: "Verify single capsule",
            completedSteps: 1,
            totalSteps: 2,
            live: true,
            steps: [
              { id: "s1", text: "Fold background status", status: "completed" },
              { id: "s2", text: "Verify single capsule", status: "running" },
            ],
          }}
          goal={goal}
          activeThreadBusy={false}
          canOperateThread
          pendingBackgroundTasks={placement.cardBackgroundTasks}
          backgroundStopPending={false}
          onOpenBackgroundWork={vi.fn()}
          onStopBackgroundWork={vi.fn()}
          onSendGoalCommand={vi.fn()}
        />
      </div>,
    );

    expect(view.container.textContent).toContain("Waiting · PR #99 review");
    expect(view.container.textContent).toContain("1/2 tasks");
    expect(view.container.textContent).toContain("Goal set");
    expect(
      view.container.querySelectorAll('button[aria-label="Stop background work"]'),
    ).toHaveLength(1);
  });

  it("collapses expanded tasks and hides the tasks drawer when hasBlockingTopDrawer is true", async () => {
    const tasks = {
      runId: RunId.make("run-1"),
      explanation: null,
      countLabel: "1/2 tasks",
      currentStep: "Inspect changes",
      completedSteps: 1,
      totalSteps: 2,
      live: true,
      steps: [
        { id: "s1", text: "Read files", status: "completed" as const },
        { id: "s2", text: "Inspect changes", status: "running" as const },
      ],
    };

    const makeBanner = (hasBlockingTopDrawer: boolean) => (
      <ComposerStatusBanners
        tasks={tasks}
        goal={null}
        activeThreadBusy={true}
        canOperateThread={true}
        hasBlockingTopDrawer={hasBlockingTopDrawer}
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
      />
    );

    await using view = await renderIntoDom(makeBanner(false));
    const toggle = view.container.querySelector<HTMLButtonElement>("button");
    expect(toggle?.getAttribute("aria-expanded")).toBe("false");
    await act(async () => {
      toggle?.click();
    });
    expect(view.container.querySelector("button")?.getAttribute("aria-expanded")).toBe("true");
    expect(view.container.textContent).toContain("Read files");

    await view.rerender(makeBanner(true));
    expect(view.container.textContent).not.toContain("Read files");
    expect(view.container.textContent).not.toContain("1/2 tasks");

    await view.rerender(makeBanner(false));
    expect(view.container.querySelector("button")?.getAttribute("aria-expanded")).toBe("false");
  });

  it("renders host-projected startHold, Stopping..., and unresponsive Force stop in FloatingWorkingControl from GOAT 2 state", async () => {
    const baseLines = [
      line(1, {
        type: "thread.created",
        kind: "human",
        title: "Mobile hold & stop",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5.4" },
          runtimeMode: "full-access",
          cwd: "/workspace",
        },
        followUpMode: "steer",
      }),
      line(2, {
        type: "run.started",
        runId: "run-mob-1",
        inputIds: [],
        generation: 1,
        engineRef: null,
      }),
    ];
    const baseState = applyThreadEvents(emptyThreadState("mob-1"), "mob-1", baseLines);

    const heldProj = projectGoat2Thread(baseState, {
      liveCard: makeCard("mob-1", {
        status: "running",
        activeRunId: "run-mob-1",
        startHold: {
          runId: "run-mob-1",
          reason: "unowned_turn",
          nativeTurnId: "native-5",
        },
      }),
    });
    const hold = presentRunStartHold(heldProj.runs);
    expect(hold).not.toBeNull();

    await using heldView = await renderIntoDom(
      <FloatingWorkingControl
        colorScheme="light"
        status={{
          kind: "held",
          label: hold!.title,
          accessibilityLabel: `${hold!.title}. ${hold!.description}`,
          onPress: vi.fn(),
        }}
        devicePreview={null}
        browserPreview={null}
        showScrollToEnd={false}
        onScrollToEnd={vi.fn()}
        agents={null}
        onOpenAgents={vi.fn()}
        queuedCount={0}
        onOpenQueue={vi.fn()}
      />,
    );
    expect(heldView.container.textContent).toContain("Waiting for another Codex turn");

    const stoppingProj = projectGoat2Thread(baseState, {
      liveCard: makeCard("mob-1", {
        status: "running",
        activeRunId: "run-mob-1",
        runStop: {
          runId: "run-mob-1",
          requestedAt: AT1,
          background: false,
        },
      }),
    });
    const stopping = presentRunStop(stoppingProj);
    expect(stopping?.state).toBe("stopping");

    await using stoppingView = await renderIntoDom(
      <FloatingWorkingControl
        colorScheme="light"
        status={{
          kind: "stop",
          unresponsive: false,
          label: "Stopping…",
          action: null,
        }}
        devicePreview={null}
        browserPreview={null}
        showScrollToEnd={false}
        onScrollToEnd={vi.fn()}
        agents={null}
        onOpenAgents={vi.fn()}
        queuedCount={0}
        onOpenQueue={vi.fn()}
      />,
    );
    expect(stoppingView.container.textContent).toContain("Stopping…");

    const unresponsiveProj = projectGoat2Thread(baseState, {
      liveCard: makeCard("mob-1", {
        status: "running",
        activeRunId: "run-mob-1",
        runStop: {
          runId: "run-mob-1",
          requestedAt: AT1,
          unresponsiveAt: AT2,
          background: false,
        },
      }),
    });
    const unresponsive = presentRunStop(unresponsiveProj);
    expect(unresponsive?.state).toBe("unresponsive");

    const onForceStop = vi.fn();
    await using unresponsiveView = await renderIntoDom(
      <FloatingWorkingControl
        colorScheme="light"
        status={{
          kind: "stop",
          unresponsive: true,
          label: "Not responding to Stop",
          action: {
            label: "Force stop",
            accessibilityLabel: "Force stop the agent",
            disabled: false,
            onPress: onForceStop,
          },
        }}
        devicePreview={null}
        browserPreview={null}
        showScrollToEnd={false}
        onScrollToEnd={vi.fn()}
        agents={null}
        onOpenAgents={vi.fn()}
        queuedCount={0}
        onOpenQueue={vi.fn()}
      />,
    );
    expect(unresponsiveView.container.textContent).toContain("Not responding to Stop");
    const forceBtn = unresponsiveView.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Force stop the agent"]',
    );
    expect(forceBtn).not.toBeNull();
    await act(async () => forceBtn!.click());
    expect(onForceStop).toHaveBeenCalledOnce();
  });

  it("renders 1-click Pause, Resume, and Clear actions wired to onGoalControl without chat injection", async () => {
    const onGoalControl = vi.fn();
    const onSendGoalCommand = vi.fn();

    await using activeView = await renderIntoDom(
      <ComposerStatusBanners
        tasks={null}
        goal={{ objective: "Ship 1-click goal control", status: "active" }}
        activeThreadBusy={true}
        canOperateThread={true}
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
        onGoalControl={onGoalControl}
        onSendGoalCommand={onSendGoalCommand}
      />,
    );
    const pauseBtn = activeView.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Pause goal"]',
    );
    const clearBtnActive = activeView.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Clear goal"]',
    );
    expect(pauseBtn).not.toBeNull();
    expect(clearBtnActive).not.toBeNull();
    expect(
      activeView.container.querySelector<HTMLButtonElement>('button[aria-label="Resume goal"]'),
    ).toBeNull();

    await act(async () => pauseBtn!.click());
    expect(onGoalControl).toHaveBeenCalledWith("pause", "Failed to pause goal.");
    expect(onSendGoalCommand).not.toHaveBeenCalled();

    await using pausedView = await renderIntoDom(
      <ComposerStatusBanners
        tasks={null}
        goal={{ objective: "Ship 1-click goal control", status: "paused" }}
        activeThreadBusy={false}
        canOperateThread={true}
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
        onGoalControl={onGoalControl}
        onSendGoalCommand={onSendGoalCommand}
      />,
    );
    expect(
      pausedView.container.querySelector<HTMLButtonElement>('button[aria-label="Pause goal"]'),
    ).toBeNull();
    const resumeBtn = pausedView.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Resume goal"]',
    );
    const clearBtnPaused = pausedView.container.querySelector<HTMLButtonElement>(
      'button[aria-label="Clear goal"]',
    );
    expect(resumeBtn).not.toBeNull();
    expect(clearBtnPaused).not.toBeNull();

    await act(async () => {
      resumeBtn!.click();
      clearBtnPaused!.click();
    });
    expect(onGoalControl).toHaveBeenCalledWith("resume", "Failed to resume goal.");
    expect(onGoalControl).toHaveBeenCalledWith("clear", "Failed to clear goal.");
    expect(onSendGoalCommand).not.toHaveBeenCalled();
  });

  it("draws persistence status beside the goal with the infinity symbol and its run controls", async () => {
    const pause = vi.fn();
    const stop = vi.fn();
    const banners = (persistence: Parameters<typeof ComposerStatusBanners>[0]["persistence"], goal: OrchestrationV2ProviderGoal | null) => (
      <ComposerStatusBanners
        tasks={null}
        goal={goal}
        activeThreadBusy={true}
        canOperateThread={true}
        pendingBackgroundTasks={[]}
        backgroundStopPending={false}
        onOpenBackgroundWork={vi.fn()}
        onStopBackgroundWork={vi.fn()}
        onGoalControl={vi.fn()}
        persistence={persistence}
      />
    );
    await using view = await renderIntoDom(banners({
      title: "Persistence mode",
      state: "Running",
      paused: false,
      actions: [
        { key: "pause", label: "Pause", onPress: pause },
        { key: "stop", label: "Stop", onPress: stop },
      ],
    }, { objective: "Ship the release", status: "active" }));
    const text = view.container.textContent ?? "";
    // Goal first, then persistence: one stack in the composer dock, no second pill elsewhere.
    expect(text.indexOf("Ship the release")).toBeGreaterThanOrEqual(0);
    expect(text.indexOf("Persistence mode")).toBeGreaterThan(text.indexOf("Ship the release"));
    expect(view.container.querySelectorAll('[data-symbol="infinity"]')).toHaveLength(1);
    expect(view.container.querySelector('[aria-label="Persistence mode · Running"]')).not.toBeNull();
    // Metro resolves 1rem to 14 logical pixels. min-h-11 would only be 38.5.
    for (const label of ["Pause", "Stop"]) {
      const target = view.container.querySelector('button[aria-label="' + label + '"]');
      expect(target?.classList.contains("min-h-[48px]")).toBe(true);
      expect(target?.classList.contains("min-w-[48px]")).toBe(true);
      expect(target?.className).not.toMatch(/-my-/);
    }
    await act(async () => {
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Pause"]')!.click();
      view.container.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!.click();
    });
    expect(pause).toHaveBeenCalledOnce();
    expect(stop).toHaveBeenCalledOnce();

    // Persistence alone still mounts the stack and a paused thread shows the pause glyph; with it off nothing is drawn.
    await using alone = await renderIntoDom(banners({
      title: "Persistence mode",
      state: "Resuming…",
      paused: true,
      actions: [{ key: "resume", label: "Resume" }],
    }, null));
    expect(alone.container.querySelector('[aria-label="Persistence mode · Resuming…"]')).not.toBeNull();
    expect(alone.container.querySelector('[data-symbol="pause"]')).not.toBeNull();
    expect(alone.container.querySelector('[data-symbol="infinity"]')).toBeNull();
    // The pending action keeps its place, disabled.
    expect(alone.container.querySelector<HTMLButtonElement>('button[aria-label="Resume"]')?.disabled).toBe(true);
    await using off = await renderIntoDom(banners(null, null));
    expect(off.container.textContent).toBe("");
  });
});
