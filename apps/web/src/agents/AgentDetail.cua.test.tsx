// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentCursorSnapshot, MachineRef } from "@goat2/contracts-rs";
import { INITIAL_COMPUTER_USE_STATE, type HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { threadKey } from "../host/threadIdentity.ts";
import type { CommandResult, ThreadCard } from "../host/wire.ts";
import { setGoat2Navigator } from "../v1/seam/npm/tanstack-react-router";
import { AgentDetail, type AgentDetailData } from "./AgentDetail.tsx";
import type { AgentEntry } from "./model.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./AgentTranscript", () => ({
  AgentTranscript: () => <div data-testid="agent-transcript" />,
}));

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  setGoat2Navigator(() => {});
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
}) {
  const key = threadKey(options.card.id, options.card.machine);
  const stopComputerUse = vi.fn().mockResolvedValue({ ok: true, value: {} } as CommandResult);
  const resumeComputerUse = vi.fn().mockResolvedValue({ ok: true, value: {} } as CommandResult);
  const command = vi.fn().mockResolvedValue({ ok: true, value: {} } as CommandResult);
  const clearThreadAgentCursor = vi.fn();

  const lines = options.openPermissionRequest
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
    : [];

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
  it("renders ThreadComputerUseStrip for active desktop CUA on a remote child thread and forwards machine on stop", async () => {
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
    const cursor: AgentCursorSnapshot = {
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

    const { client, stopComputerUse, command } = buildFakeClient({ card, cursor });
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
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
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

    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();
    const escStopBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-hint=""]');
    expect(escStopBtn).not.toBeNull();

    await act(async () => {
      escStopBtn?.click();
    });

    expect(stopComputerUse).not.toHaveBeenCalled();
    expect(command).toHaveBeenCalledWith({
      type: "stop_computer_use",
      reason: "Stopped computer use (Esc)",
      machine: remoteMachine,
    });
  });

  it("navigates to /settings/computer-use via default handler when permission_needed is open in AgentDetail", async () => {
    const navCalls: Array<{ readonly to?: string }> = [];
    setGoat2Navigator((opts) => navCalls.push(opts));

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
    expect(navCalls).toEqual([{ to: "/settings/computer-use" }]);
  });

  it("never bleeds local gateway emergencyStopped onto a remote child thread and tracks remote stop/resume optimistically (R4B-P1-2)", async () => {
    const remoteMachine: MachineRef = { nodeId: "peer-studio", name: "Mac Studio" };
    const card = {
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
    const cursor: AgentCursorSnapshot = {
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
    const { client, command, resumeComputerUse } = buildFakeClient({
      card,
      cursor,
      emergencyStopped: true,
    });
    const agent = {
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

    // Local emergency stop did not bleed into the remote strip.
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).toBeNull();
    expect(container.querySelector('[data-cua-status-pill="agent_controlling"]')).not.toBeNull();

    // Stopping the remote thread optimistically transitions the strip to stopped + Resume.
    const stopBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-hint=""]');
    expect(stopBtn).not.toBeNull();
    await act(async () => {
      stopBtn?.click();
      await Promise.resolve();
    });
    expect(command).toHaveBeenCalledWith({
      type: "stop_computer_use",
      reason: "Stopped computer use (Esc)",
      machine: remoteMachine,
    });
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).not.toBeNull();

    // Resuming sends resume_computer_use to remoteMachine and clears the optimistic stopped state.
    const resumeBtn = container.querySelector<HTMLButtonElement>('button[data-cua-esc-resume=""]');
    expect(resumeBtn).not.toBeNull();
    await act(async () => {
      resumeBtn?.click();
      await Promise.resolve();
    });
    expect(resumeComputerUse).not.toHaveBeenCalled();
    expect(command).toHaveBeenCalledWith({
      type: "resume_computer_use",
      machine: remoteMachine,
    });
    expect(container.querySelector('[data-cua-status-pill="stopped"]')).toBeNull();
  });
});
