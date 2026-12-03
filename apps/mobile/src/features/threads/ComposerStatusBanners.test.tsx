import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../../../../../packages/v1/client-runtime/src/goat2/threadProjection";
import { projectShellSnapshot } from "../../../../../packages/v1/client-runtime/src/goat2/shellProjection";
import { presentThreadShell } from "@goat/client-runtime/state/shell";
import {
  deriveThreadTurnSubagents,
  resolveSubagentPillSegment,
} from "@goat/client-runtime/state/thread-subagents";
import { childThreadInputsTitle } from "@goat/client-runtime/state/threads";
import {
  EnvironmentId,
  NodeId,
  PlanId,
  RunId,
  ThreadId,
  type OrchestrationV2ProviderGoal,
  type OrchestrationV2ThreadProjection,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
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
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean; disabled?: boolean };
    disabled?: boolean;
    children?: ReactNode;
    onPress?: () => void;
  }) => (
    <button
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
import { goalFloatingStatus } from "./floating-working-status";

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
      'button[aria-label="Open agents, 1 of 2 agents working"]',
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
});
