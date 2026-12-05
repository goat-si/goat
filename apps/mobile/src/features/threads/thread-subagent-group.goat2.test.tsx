import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
} from "../../../../../packages/v1/client-runtime/src/goat2/threadProjection";
import { act } from "react";

type LogLine = Parameters<typeof applyThreadEvents>[2][number];
type ThreadCard = NonNullable<
  NonNullable<Parameters<typeof projectGoat2Thread>[1]>["childCards"]
>[number];
import { expect, it, vi } from "vite-plus/test";
import { buildThreadFeed } from "../../lib/threadActivity";
import {
  createNativeMemoryHarness,
  nativeEnv,
  renderNative,
} from "../../testing/memoryNativeHarness";

import { Atom } from "effect/reactivity";
import type { OrchestrationV2ThreadProjection } from "@goat/contracts";

const { openInspectorCalls, interruptTurnMarker, interruptTurnRun } = vi.hoisted(() => ({
  openInspectorCalls: [] as Array<{ parent: unknown; target: unknown }>,
  interruptTurnMarker: { label: "interruptTurn" },
  interruptTurnRun: vi.fn(async () => ({ _tag: "Success" as const, value: { sequence: 1 } })),
}));
const threadDetailAtom = Atom.make<{ readonly projection: OrchestrationV2ThreadProjection } | null>(null);
const serverConfigAtom = Atom.make(null);
const stopWorkflowPermissionAtom = Atom.make(true);
let lastConfirm: { title: string; onConfirm: () => void } | null = null;

vi.mock("../../state/server", () => ({
  serverEnvironment: {
    configValueAtom: () => serverConfigAtom,
  },
}));
vi.mock("../../components/ui/Dialog", () => ({
  confirm: (opts: { title: string; onConfirm: () => void }) => {
    lastConfirm = opts;
  },
  alert: vi.fn(),
}));
vi.mock("../../components/ui/IconButton", () => ({
  IconButton: (props: { accessibilityLabel?: string; onPress?: () => void }) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress} />
  ),
}));
vi.mock("../../state/orchestration", () => ({
  orchestrationEnvironment: {
    stopWorkflow: {
      permissionAtom: () => stopWorkflowPermissionAtom,
      run: vi.fn(),
    },
  },
}));
vi.mock("../../state/use-atom-command", () => ({
  useAtomCommand: (cmd: unknown) => (cmd === interruptTurnMarker ? interruptTurnRun : vi.fn()),
}));

vi.mock("../../state/threads", () => ({
  environmentThreadDetails: {
    threadAtom: () => threadDetailAtom,
    quietThreadAtom: () => threadDetailAtom,
  },
  threadEnvironment: {
    interruptTurn: interruptTurnMarker,
  },
}));
vi.mock("../../lib/useThreadContextHosts", () => ({
  useThreadContextHosts: () => ({ resolve: () => undefined }),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span>icon:{props.name}</span>,
}));
vi.mock("../../components/ProviderIcon", () => ({
  ProviderIcon: (props: { provider: string }) => <span>provider:{props.provider}</span>,
  ProviderInstanceIcon: () => <span>instance</span>,
}));
vi.mock("./SubagentStatusDot", () => ({
  SubagentStatusDot: (props: { tone: string }) => <span>dot:{props.tone}</span>,
  SUBAGENT_TONE_TEXT_CLASS: {
    working: "text-working",
    completed: "text-completed",
    failed: "text-failed",
    stopped: "text-stopped",
  },
}));
vi.mock("./thread-inspector-navigation", () => ({
  useOpenThreadInspector: () => (parent: unknown, target: unknown) => {
    openInspectorCalls.push({ parent, target });
    return true;
  },
}));
vi.mock("./use-visible-second-clock", () => ({
  useVisibleSecondClock: () => Date.parse("2026-12-01T10:00:15.000Z"),
}));

import { SubagentStopButton } from "./SubagentStopButton";
import { ThreadSubagentGroup } from "./thread-subagent-group";

const AT1 = "2026-12-01T10:00:00.000Z";
const AT2 = "2026-12-01T10:00:05.000Z";
const AT3 = "2026-12-01T10:00:10.000Z";

const line = <T extends LogLine["type"]>(
  seq: number,
  body: Extract<LogLine, { type: T }>,
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? AT1 });

const childCard = (id: string, overrides: Partial<ThreadCard>): ThreadCard => ({
  id,
  kind: "worker",
  title: id,
  projectId: "proj-1",
  botId: null,
  parent: { threadId: "parent-1", byItemId: `mcp:run-1:thread.start:${id}` },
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
  updatedAt: AT2,
  epoch: "ep-1",
  appliedSeq: 1,
  cardSeq: 1,
  ...overrides,
});

it("groups 2+ GOAT 2 child tasks (task.create & thread.start) into one expandable ThreadSubagentGroup and opens a child thread on tap", async () => {
  openInspectorCalls.length = 0;

  const lines: LogLine[] = [
    line(1, {
      type: "thread.created",
      kind: "human",
      title: "Parent",
      projectId: "proj-1",
      botId: null,
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5.4" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      followUpMode: "steer",
      v: 1,
      seq: 1,
      at: AT1,
    }),
    line(2, {
      type: "run.started",
      runId: "run-1",
      generation: 1,
      engineRef: null,
      inputIds: [],
      v: 1,
      seq: 2,
      at: AT1,
    }),
    line(3, {
      type: "item.completed",
      runId: "run-1",
      engineLocator: null,
      item: {
        id: "call-1",
        threadId: "parent-1",
        runId: "run-1",
        providerThreadId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: 0,
        status: "completed",
        title: "task.create",
        startedAt: AT1,
        completedAt: AT1,
        updatedAt: AT1,
        type: "dynamic_tool",
        toolName: "mcp__goat__goat_call",
        input: { path: "task.create", args: { task: "Inspect API" } },
        output: { status: "ok", value: { taskId: "child-1", childThreadId: "child-1" } },
      },
      v: 1,
      seq: 3,
      at: AT1,
    }),
    line(4, {
      type: "child.started",
      childThreadId: "child-1",
      task: "Inspect API",
      byItemId: "mcp:run-1:thread.start:c1",
      v: 1,
      seq: 4,
      at: AT1,
    }),
    line(5, {
      type: "item.completed",
      runId: "run-1",
      engineLocator: null,
      item: {
        id: "call-2",
        threadId: "parent-1",
        runId: "run-1",
        providerThreadId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: 1,
        status: "completed",
        title: "thread.start",
        startedAt: AT2,
        completedAt: AT2,
        updatedAt: AT2,
        type: "dynamic_tool",
        toolName: "mcp__goat__goat_call",
        input: { path: "thread.start", args: { task: "Audit CSS" } },
        output: { status: "ok", value: { started: { childThreadId: "child-2" } } },
      },
      v: 1,
      seq: 5,
      at: AT2,
    }),
    line(6, {
      type: "child.started",
      childThreadId: "child-2",
      task: "Audit CSS",
      byItemId: "mcp:run-1:thread.start:c2",
      v: 1,
      seq: 6,
      at: AT2,
    }),
    line(7, {
      type: "child.reported",
      childThreadId: "child-1",
      childRunId: "c-run-1",
      status: "completed",
      summary: "API looks clean.",
      childCursor: { epoch: "ep-1", seq: 3 },
      v: 1,
      seq: 7,
      at: AT3,
    }),
  ];

  const projection = projectGoat2Thread(
    applyThreadEvents(emptyThreadState("parent-1"), "parent-1", lines),
    {
      childCards: [
        childCard("child-1", {
          title: "Inspect API",
          status: "idle",
          latestRunOutcome: "completed",
          updatedAt: AT3,
        }),
        childCard("child-2", {
          title: "Audit CSS",
          status: "running",
          activeRunId: "c-run-2",
          activeRunStartedAt: AT2,
          updatedAt: AT3,
        }),
      ],
    },
  );

  const feed = buildThreadFeed(projection.visibleTurnItems);
  const subagentGroups = feed.filter(
    (entry) =>
      entry.type === "activity-group" &&
      entry.activities[0]?.projectedItem.item.type === "subagent",
  );
  // Both child tasks must be collapsed into ONE grouped activity-group of 2 subagents,
  // with redundant task.create / thread.start dynamic_tool calls hidden.
  expect(subagentGroups).toHaveLength(1);
  const group = subagentGroups[0]!;
  expect(group.type).toBe("activity-group");
  if (group.type !== "activity-group") return;
  expect(group.activities).toHaveLength(2);

  const h = createNativeMemoryHarness();
  h.registry.set(threadDetailAtom, { projection });
  let expanded = false;
  const view = renderNative(
    h,
    <ThreadSubagentGroup
      activities={group.activities}
      environmentId={nativeEnv}
      anchorKey={group.id}
      expandedRows={{}}
      iconSubtleColor="#888"
      onToggleRow={() => {
        expanded = !expanded;
      }}
    />,
  );
  try {
    await view.render();
    expect(view.container.textContent).toContain("2 subagents");
    expect(view.container.textContent).toContain("1 working · 1 done");

    const toggle = view.container.querySelector("button") as HTMLButtonElement | null;
    expect(toggle).not.toBeNull();
    toggle?.click();
    expect(expanded).toBe(true);

    await view.rerender(
      <ThreadSubagentGroup
        activities={group.activities}
        environmentId={nativeEnv}
        anchorKey={group.id}
        expandedRows={{ [group.id]: true }}
        iconSubtleColor="#888"
        onToggleRow={() => {}}
      />,
    );
    expect(view.container.textContent).toContain("Inspect API");
    expect(view.container.textContent).toContain("Audit CSS");

    // 1 header toggle button + 2 child thread link buttons.
    const buttons = view.container.querySelectorAll("button");
    expect(buttons.length).toBe(3);
    (buttons[1] as HTMLButtonElement).click();
    (buttons[2] as HTMLButtonElement).click();
    expect(openInspectorCalls).toEqual([
      {
        parent: { environmentId: nativeEnv, threadId: "parent-1" },
        target: { type: "thread", environmentId: nativeEnv, threadId: "child-1" },
      },
      {
        parent: { environmentId: nativeEnv, threadId: "parent-1" },
        target: { type: "thread", environmentId: nativeEnv, threadId: "child-2" },
      },
    ]);

    // Active child projected by GOAT 2 exposes SubagentStopButton and triggers interruptTurn on confirm.
    const activeSubagent = projection.subagents.find((s) => s.id === "child-2");
    expect(activeSubagent).toBeDefined();
    lastConfirm = null;
    interruptTurnRun.mockClear();
    await view.rerender(
      <SubagentStopButton environmentId={nativeEnv} subagent={activeSubagent!} />,
    );
    const stopBtn = view.container.querySelector(
      'button[aria-label="Stop agent Audit CSS"]',
    ) as HTMLButtonElement | null;
    expect(stopBtn).not.toBeNull();
    await act(async () => {
      stopBtn?.click();
      expect(lastConfirm?.title).toBe("Stop agent?");
      lastConfirm?.onConfirm();
    });
    expect(interruptTurnRun).toHaveBeenCalledWith({
      environmentId: nativeEnv,
      input: { threadId: "parent-1", subagentId: "child-2" },
    });
  } finally {
    await view.unmount();
    h.dispose();
  }
});
