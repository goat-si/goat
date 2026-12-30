// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi, beforeAll } from "vitest";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import type { AgentCursorSnapshot, MachineRef } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { INITIAL_COMPUTER_USE_STATE } from "@goat2/client";
import { HostProvider } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import type { CommandResult, ThreadCard } from "../host/wire.ts";
import { setV1Navigator } from "../surfaces.ts";
import { AgentDetail, type AgentDetailData } from "./AgentDetail.tsx";
import type { AgentEntry } from "./model.ts";

// Loaded ahead, as the idle page does (markdownPrewarm.ts).
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((part) => part.preload())); });

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./AgentTranscript", () => ({
  AgentTranscript: () => <div data-testid="agent-transcript" />,
}));

let cleanup: (() => void) | null = null;

afterEach(() => {
  setV1Navigator(() => {});
  cleanup?.();
  cleanup = null;
  vi.restoreAllMocks();
});

function buildFakeClient(options: {
  readonly card: ThreadCard;
  readonly cursor?: AgentCursorSnapshot | null;
  readonly emergencyStopped?: boolean;
  readonly openPermissionRequest?: boolean;
  readonly openHandoffRequest?: boolean;
}) {
  const key = threadKey(options.card.id, options.card.machine);
  const stopComputerUse = vi.fn().mockResolvedValue({ ok: true, value: {} } as CommandResult);
  const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true, value: {} } as CommandResult);
  const command = vi.fn().mockResolvedValue({ ok: true, value: {} } as CommandResult);
  const clearThreadAgentCursor = vi.fn();

  const lines = [
    ...(options.openPermissionRequest
      ? [
          {
            seq: 1,
            at: "2026-12-06T12:00:00Z",
            type: "request.opened",
            requestId: "req-cu-perm-1",
            runId: "run-2",
            itemId: null,
            kind: "computer_use_permission",
            summary: "Screen Recording permission missing",
          },
        ]
      : []),
    ...(options.openHandoffRequest
      ? [
          {
            seq: 2,
            at: "2026-12-06T12:00:01Z",
            type: "request.opened",
            requestId: "req-cu-handoff-1",
            runId: "run-1",
            itemId: null,
            kind: "handoff",
            summary: "User took control of desktop",
          },
        ]
      : []),
  ];

  const snapshot = {
    connection: "open",
    everConnected: true,
    disconnectCount: 0,
    intentionallyClosed: false,
    demo: null,
    outbox: [],
    computerUseState: {
      ...INITIAL_COMPUTER_USE_STATE,
      emergencyStopped: options.emergencyStopped === true,
    },
    state: {
      cardsSubId: null,
      cardsCaughtUp: true,
      cardCursor: null,
      cards: { [key]: options.card },
      bots: {},
      threads: {
        [key]: {
          threadId: options.card.id,
          subId: "sub-1",
          caughtUp: true,
          cursor: null,
          lines,
          hasOlder: false,
          pageReqId: null,
          streaming: {},
          streamKinds: {},
          running: {},
          resetCount: 0,
          usage: null,
          checkpointFold: null,
        },
      },
      toolOutput: {},
    },
  };

  const client = {
    subscribe: () => () => {},
    getSnapshot: () => snapshot,
    watchThread: () => () => {},
    watchHostStatus: () => () => {},
    watchForgeCapability: () => () => {},
    watchPermissionsCapability: () => () => {},
    holdMachineInterest: () => () => {},
    decisionFreeText: () => false,
    subscribeThreadAgentCursor: () => () => {},
    getThreadDesktopAgentCursor: (targetKey: string) => (targetKey === key ? (options.cursor ?? null) : null),
    clearThreadAgentCursor,
    stopComputerUse,
    resumeComputerUse,
    command,
    setDocumentHidden: () => {},
  } as unknown as HostClient;

  return { client, key, stopComputerUse, resumeComputerUse, command, clearThreadAgentCursor };
}

function childAgent(id: string, runId: string, task: string, status: ThreadCard["status"], machine?: MachineRef) {
  const card = {
    id,
    title: "Worker",
    updatedAt: "2026-12-06T12:00:00Z",
    archivedAt: null,
    parent: { threadId: "parent-1" },
    status,
    activeRunId: runId,
    ...(machine ? { machine } : {}),
  } as unknown as ThreadCard;
  const agent = {
    key: `agent-${id}`,
    runId,
    itemId: null,
    origin: "app_owned",
    canOpenDetail: true,
    childThreadId: id,
    viewThreadId: machine ? threadKey(id, machine) : id,
    parentThreadId: "parent-1",
    lifecycle: "running",
    title: "Scout",
    task,
    summary: null,
    model: null,
    effort: null,
    createdAt: null,
    updatedAt: null,
  } as unknown as AgentEntry;
  return { card, agent };
}

function desktopCursor(
  environmentId: string,
  runId: string,
  targetId: string,
  point: NonNullable<AgentCursorSnapshot["point"]>,
): AgentCursorSnapshot {
  return {
    identity: { environmentId, runId, turnId: "turn-1", targetId, generation: 1, sequence: 1 },
    phase: "acting",
    point,
    label: "Scout",
  };
}

function yielded(cursor: AgentCursorSnapshot): AgentCursorSnapshot {
  return { ...cursor, identity: { ...cursor.identity, sequence: 2 }, phase: "yielded" };
}

function detailView(settings: { onOpenComputerUseSettings?: () => void } = {}) {
  const loadDetail = vi.fn(async (): Promise<AgentDetailData> => ({
    kind: "available",
    activity: null,
    finalResponse: null,
  }));
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  const render = (client: HostClient, agent: AgentEntry) =>
    act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={agent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
            {...settings}
          />
        </HostProvider>,
      );
    });
  return { container, render };
}

describe("AgentDetailDockedComposer Computer Use strip and settings wiring (C-P1-1 / C-P0-1)", () => {
  it("keeps ThreadComputerUseStrip unmounted during ordinary acting and forwards machine on remote intervention return-to-bot", async () => {
    const remoteMachine: MachineRef = { nodeId: "peer-mini", name: "Mac Mini" };
    const { card, agent } = childAgent("child-1", "run-1", "Check Safari", "running", remoteMachine);
    const viewKey = threadKey("child-1", remoteMachine);
    const actingCursor = desktopCursor("peer-mini", "run-1", "desktop:Safari", { fx: 0.5, fy: 0.5 });
    const actingClient = buildFakeClient({ card, cursor: actingCursor });
    const { container, render } = detailView({ onOpenComputerUseSettings: vi.fn() });
    await render(actingClient.client, agent);

    // BD-219: ordinary desktop acting does not mount/flicker the thread CUA strip.
    expect(container.querySelector("[data-cua-thread-strip]")).toBeNull();
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).toBeNull();

    // Intervention state (yielded cursor + open handoff) mounts the strip and forwards remote machine + scoped viewKey.
    const yieldedClient = buildFakeClient({ card, cursor: yielded(actingCursor), openHandoffRequest: true });
    await render(yieldedClient.client, agent);

    expect(container.querySelector('[data-cua-thread-strip="user_controlling"]')).not.toBeNull();
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();
    const returnBtn = container.querySelector<HTMLButtonElement>('button[data-cua-return-to-bot=""]');
    expect(returnBtn).not.toBeNull();

    await act(async () => {
      returnBtn?.click();
      await Promise.resolve();
    });

    expect(yieldedClient.stopComputerUse).not.toHaveBeenCalled();
    expect(yieldedClient.command).toHaveBeenCalledWith({
      type: "resolve_request",
      threadId: "child-1",
      requestId: "req-cu-handoff-1",
      outcome: "accept",
      machine: remoteMachine,
    });
    expect(yieldedClient.clearThreadAgentCursor).toHaveBeenCalledWith(viewKey);
    expect(yieldedClient.clearThreadAgentCursor).not.toHaveBeenCalledWith("child-1");
  });

  it("navigates to /settings/computer-use via default handler when permission_needed is open in AgentDetail", async () => {
    const navCalls: Array<{ readonly pathname: string; readonly hash: string; readonly search: Readonly<Record<string, unknown>> }> = [];
    setV1Navigator((to) => navCalls.push(to));

    const { card, agent } = childAgent("child-perm", "run-2", "Open Notes", "needs_you");
    const { client } = buildFakeClient({ card, openPermissionRequest: true });
    const { container, render } = detailView();
    await render(client, agent);

    expect(container.querySelector('[data-cua-status-pill="permission_needed"]')).not.toBeNull();
    const openSettingsBtn = container.querySelector<HTMLButtonElement>('button[data-cua-permission-action="open_settings"]');
    expect(openSettingsBtn).not.toBeNull();
    await act(async () => {
      openSettingsBtn?.click();
    });
    expect(navCalls).toEqual([{ pathname: "/settings/computer-use", hash: "", search: {} }]);
  });

  it("never bleeds local gateway emergencyStopped onto a remote child thread while keeping local stopped strip active (R4B-P1-2)", async () => {
    const remoteMachine: MachineRef = { nodeId: "peer-studio", name: "Mac Studio" };
    const remote = childAgent("child-remote-2", "run-9", "Run script", "running", remoteMachine);
    const actingCursor = desktopCursor("peer-studio", "run-9", "desktop:Terminal", { fx: 0.4, fy: 0.4 });

    // Local gateway is emergency-stopped, but this remote thread must NOT show local stopped state.
    const remoteActing = buildFakeClient({
      card: remote.card,
      cursor: actingCursor,
      emergencyStopped: true,
    });
    const { container, render } = detailView();
    await render(remoteActing.client, remote.agent);

    // Local emergency stop did not bleed into the remote strip, and ordinary acting stays unmounted (BD-219).
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).toBeNull();
    expect(container.querySelector("[data-cua-thread-strip]")).toBeNull();

    // Even when a remote intervention mounts the strip, local emergencyStopped must NOT override it with "stopped".
    const remoteYielded = buildFakeClient({
      card: remote.card,
      cursor: yielded(actingCursor),
      emergencyStopped: true,
    });
    await render(remoteYielded.client, remote.agent);
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).toBeNull();
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();

    // By contrast, a local child thread inherits local gateway emergencyStopped and resumes locally.
    const local = childAgent("child-local-2", "run-10", "Run script", "running");
    const localStopped = buildFakeClient({ card: local.card, emergencyStopped: true });
    await render(localStopped.client, local.agent);
    expect(container.querySelector('[data-cua-thread-strip="stopped"]')).not.toBeNull();
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).not.toBeNull();
    const resumeBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-resume=""]');
    expect(resumeBtn).not.toBeNull();
    await act(async () => {
      resumeBtn?.click();
      await Promise.resolve();
    });
    expect(localStopped.resumeComputerUse).toHaveBeenCalledTimes(1);
    expect(localStopped.command).not.toHaveBeenCalled();
  });
});
