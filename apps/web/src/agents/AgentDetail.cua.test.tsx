// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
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

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  setV1Navigator(() => {});
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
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

describe("AgentDetailDockedComposer Computer Use strip and settings wiring (C-P1-1 / C-P0-1)", () => {
  it("keeps ThreadComputerUseStrip unmounted during ordinary acting and forwards machine on remote intervention return-to-bot", async () => {
    const remoteMachine: MachineRef = { nodeId: "peer-mini", name: "Mac Mini" };
    const card = {
      id: "child-1",
      title: "Worker",
      updatedAt: "2026-12-06T12:00:00Z",
      archivedAt: null,
      parent: { threadId: "parent-1" },
      status: "running",
      activeRunId: "run-1",
      machine: remoteMachine,
    } as unknown as ThreadCard;
    const viewKey = threadKey("child-1", remoteMachine);
    const actingCursor: AgentCursorSnapshot = {
      identity: {
        environmentId: "peer-mini",
        runId: "run-1",
        turnId: "turn-1",
        targetId: "desktop:Safari",
        generation: 1,
        sequence: 1,
      },
      phase: "acting",
      point: { fx: 0.5, fy: 0.5 },
      label: "Scout",
    };

    const actingClient = buildFakeClient({ card, cursor: actingCursor });
    const agent = {
      key: "agent-child-1",
      runId: "run-1",
      itemId: null,
      origin: "app_owned",
      canOpenDetail: true,
      childThreadId: "child-1",
      viewThreadId: viewKey,
      parentThreadId: "parent-1",
      lifecycle: "running",
      title: "Scout",
      task: "Check Safari",
      summary: null,
      model: null,
      effort: null,
      createdAt: null,
      updatedAt: null,
    } as unknown as AgentEntry;

    const loadDetail = vi.fn(async (): Promise<AgentDetailData> => ({
      kind: "available",
      activity: null,
      finalResponse: null,
    }));
    const onOpenSettings = vi.fn();

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <HostProvider value={{ client: actingClient.client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={agent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
            onOpenComputerUseSettings={onOpenSettings}
          />
        </HostProvider>,
      );
    });

    // BD-219: ordinary desktop acting does not mount/flicker the thread CUA strip.
    expect(container.querySelector("[data-cua-thread-strip]")).toBeNull();
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).toBeNull();

    // Intervention state (yielded cursor + open handoff) mounts the strip and forwards remote machine + scoped viewKey.
    const yieldedCursor: AgentCursorSnapshot = {
      ...actingCursor,
      identity: { ...actingCursor.identity, sequence: 2 },
      phase: "yielded",
    };
    const yieldedClient = buildFakeClient({
      card,
      cursor: yieldedCursor,
      openHandoffRequest: true,
    });
    await act(async () => {
      root?.render(
        <HostProvider value={{ client: yieldedClient.client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={agent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
            onOpenComputerUseSettings={onOpenSettings}
          />
        </HostProvider>,
      );
    });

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

    const card = {
      id: "child-perm",
      title: "Worker",
      updatedAt: "2026-12-06T12:00:00Z",
      archivedAt: null,
      parent: { threadId: "parent-1" },
      status: "needs_you",
      activeRunId: "run-2",
    } as unknown as ThreadCard;

    const { client } = buildFakeClient({ card, openPermissionRequest: true });
    const agent = {
      key: "agent-child-perm",
      runId: "run-2",
      itemId: null,
      origin: "app_owned",
      canOpenDetail: true,
      childThreadId: "child-perm",
      viewThreadId: "child-perm",
      parentThreadId: "parent-1",
      lifecycle: "running",
      title: "Scout",
      task: "Open Notes",
      summary: null,
      model: null,
      effort: null,
      createdAt: null,
      updatedAt: null,
    } as unknown as AgentEntry;

    const loadDetail = vi.fn(async (): Promise<AgentDetailData> => ({
      kind: "available",
      activity: null,
      finalResponse: null,
    }));

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={agent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
          />
        </HostProvider>,
      );
    });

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
    const remoteCard = {
      id: "child-remote-2",
      title: "Worker",
      updatedAt: "2026-12-06T12:00:00Z",
      archivedAt: null,
      parent: { threadId: "parent-1" },
      status: "running",
      activeRunId: "run-9",
      machine: remoteMachine,
    } as unknown as ThreadCard;
    const viewKey = threadKey("child-remote-2", remoteMachine);
    const actingCursor: AgentCursorSnapshot = {
      identity: {
        environmentId: "peer-studio",
        runId: "run-9",
        turnId: "turn-1",
        targetId: "desktop:Terminal",
        generation: 1,
        sequence: 1,
      },
      phase: "acting",
      point: { fx: 0.4, fy: 0.4 },
      label: "Scout",
    };

    // Local gateway is emergency-stopped, but this remote thread must NOT show local stopped state.
    const remoteActing = buildFakeClient({
      card: remoteCard,
      cursor: actingCursor,
      emergencyStopped: true,
    });
    const remoteAgent = {
      key: "agent-child-remote-2",
      runId: "run-9",
      itemId: null,
      origin: "app_owned",
      canOpenDetail: true,
      childThreadId: "child-remote-2",
      viewThreadId: viewKey,
      parentThreadId: "parent-1",
      lifecycle: "running",
      title: "Scout",
      task: "Run script",
      summary: null,
      model: null,
      effort: null,
      createdAt: null,
      updatedAt: null,
    } as unknown as AgentEntry;

    const loadDetail = vi.fn(async (): Promise<AgentDetailData> => ({
      kind: "available",
      activity: null,
      finalResponse: null,
    }));

    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => {
      root?.render(
        <HostProvider value={{ client: remoteActing.client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={remoteAgent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
          />
        </HostProvider>,
      );
    });

    // Local emergency stop did not bleed into the remote strip, and ordinary acting stays unmounted (BD-219).
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).toBeNull();
    expect(container.querySelector("[data-cua-thread-strip]")).toBeNull();

    // Even when a remote intervention mounts the strip, local emergencyStopped must NOT override it with "stopped".
    const remoteYielded = buildFakeClient({
      card: remoteCard,
      cursor: {
        ...actingCursor,
        identity: { ...actingCursor.identity, sequence: 2 },
        phase: "yielded",
      },
      emergencyStopped: true,
    });
    await act(async () => {
      root?.render(
        <HostProvider value={{ client: remoteYielded.client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={remoteAgent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
          />
        </HostProvider>,
      );
    });
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).toBeNull();
    expect(container.querySelector('[data-cua-status-pill="user_controlling"]')).not.toBeNull();

    // By contrast, a local child thread inherits local gateway emergencyStopped and resumes locally.
    const localCard = {
      id: "child-local-2",
      title: "Worker",
      updatedAt: "2026-12-06T12:00:00Z",
      archivedAt: null,
      parent: { threadId: "parent-1" },
      status: "running",
      activeRunId: "run-10",
    } as unknown as ThreadCard;
    const localStopped = buildFakeClient({
      card: localCard,
      emergencyStopped: true,
    });
    const localAgent = {
      ...remoteAgent,
      key: "agent-child-local-2",
      runId: "run-10",
      childThreadId: "child-local-2",
      viewThreadId: "child-local-2",
    } as unknown as AgentEntry;
    await act(async () => {
      root?.render(
        <HostProvider value={{ client: localStopped.client, now: () => new Date(), desktop: false, build: null }}>
          <AgentDetail
            agent={localAgent}
            visible
            loadDetail={loadDetail}
            onBack={() => {}}
            onOpenThread={() => {}}
            sendMessage={async () => {}}
          />
        </HostProvider>,
      );
    });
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
