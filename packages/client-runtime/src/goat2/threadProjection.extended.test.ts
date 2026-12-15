import { OrchestrationV2ThreadProjection } from "@goat2/contracts";
import type { LogLine, ProviderCapabilities, ThreadCard } from "@goat2/contracts-rs";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";
import { threadSupportsProviderHandoff } from "../state/threadWorkflows.ts";
import { projectThreadShell } from "./shellProjection.ts";
import {
  applyThreadEvent,
  emptyThreadState,
  projectGoat2Thread,
} from "./threadProjection.ts";

const AT = "2026-12-01T12:00:00.000Z";
const AT2 = "2026-12-01T12:01:00.000Z";

function feed(threadId: string, lines: ReadonlyArray<LogLine>) {
  let state = emptyThreadState(threadId);
  for (const line of lines) {
    state = applyThreadEvent(state, { type: "thread_event", subId: "sub-1", threadId, line });
  }
  return state;
}

const FULL_HANDOFF_CAPS = {
  sessions: {
    supportsMultipleProviderThreadsPerSession: false,
    supportsModelSwitchInSession: true,
    supportsProviderSwitchingViaHandoff: true,
    supportsRuntimeModeSwitchInSession: true,
    pendingRequestsSurviveRestart: true,
  },
} as unknown as ProviderCapabilities;

describe("extended thread and shell projections", () => {
  it("projects checkpoints, checkpointScopes, providerSessions, providerThreads, nativeThreadRef, and launchedBy", () => {
    const state = feed("t-1", [
      {
        v: 1,
        seq: 1,
        at: AT,
        type: "thread.created",
        kind: "user",
        title: "Launched work",
        projectId: "proj-1",
        botId: null,
        parent: null,
        launchedBy: {
          kind: "launch",
          threadId: "t-launcher",
          environmentId: "env-a",
          environmentLabel: "Dev Box",
          threadTitle: "Main",
          via: "thread_launch",
          workKind: "coding",
        },
        engineRef: { driver: "codex", id: "native-thread-99" },
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "queue",
      },
      {
        v: 1,
        seq: 2,
        at: AT,
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: { driver: "codex", id: "native-thread-99" },
        inputIds: ["in-1"],
      },
      {
        v: 1,
        seq: 3,
        at: AT2,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "cp-item-1",
          threadId: "t-1",
          runId: "run-1",
          providerThreadId: "native-thread-99",
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 1,
          status: "completed",
          title: null,
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "checkpoint",
          checkpointId: "cp-1",
          scopeId: "scope-main",
          files: [{ path: "src/index.ts", kind: "modified", additions: 4, deletions: 1 }],
        },
      },
      {
        v: 1,
        seq: 4,
        at: AT2,
        type: "run.finished",
        runId: "run-1",
        outcome: "completed",
      },
    ]);

    const withHandoff = projectGoat2Thread(state, {
      environmentId: "env-a",
      providerHandoff: true,
      providerCapabilities: FULL_HANDOFF_CAPS,
    });
    const withoutHandoff = projectGoat2Thread(state, {
      environmentId: "env-a",
      providerHandoff: false,
      providerCapabilities: FULL_HANDOFF_CAPS,
    });

    expect(withHandoff.thread.launchedBy).toMatchObject({
      kind: "launch",
      threadId: "t-launcher",
      via: "thread_launch",
      workKind: "coding",
    });
    expect(withHandoff.thread.createdBy).toBe("agent");
    expect(withHandoff.thread.creationSource).toBe("mcp");
    expect(withHandoff.thread.activeProviderThreadId).toBe("native-thread-99");
    expect(withHandoff.providerThreads).toHaveLength(1);
    expect(withHandoff.providerThreads[0]?.nativeThreadRef).toEqual({
      driver: "codex",
      nativeId: "native-thread-99",
      strength: "strong",
    });
    expect(withHandoff.providerSessions).toHaveLength(1);
    expect(threadSupportsProviderHandoff(withHandoff)).toBe(true);
    expect(threadSupportsProviderHandoff(withoutHandoff)).toBe(false);

    expect(withHandoff.checkpointScopes).toHaveLength(1);
    expect(withHandoff.checkpoints).toHaveLength(1);
    expect(withHandoff.checkpoints[0]).toMatchObject({
      id: "cp-1",
      scopeId: "scope-main",
      runId: "run-1",
      appRunOrdinal: 1,
      status: "ready",
    });
    expect(withHandoff.runs[0]?.checkpointId).toBe("cp-1");
  });

  it("projects secret and handoff requests into runtimeRequests and turnItems, plus shell launchedBy and userOnly pending requests", () => {
    const state = feed("t-2", [
      {
        v: 1,
        seq: 1,
        at: AT,
        type: "thread.created",
        kind: "user",
        title: "Interactive",
        projectId: "proj-1",
        botId: null,
        parent: null,
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "queue",
      },
      {
        v: 1,
        seq: 2,
        at: AT,
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: { driver: "codex", id: "native-thread-99" },
        inputIds: ["in-1"],
      },
      {
        v: 1,
        seq: 3,
        at: AT,
        type: "request.opened",
        requestId: "req-secret",
        runId: "run-1",
        itemId: null,
        kind: "secret",
        summary: "API token",
        context: "Needed for deploy",
        secret: { kind: "secret", label: "Deploy Token", reason: "Needed for deploy", delivery: "file" },
      },
      {
        v: 1,
        seq: 4,
        at: AT,
        type: "request.opened",
        requestId: "req-handoff",
        runId: "run-1",
        itemId: null,
        kind: "handoff",
        summary: "Finish SSO",
        context: "Complete sign-in",
        handoff: {
          target: { kind: "desktop", controlId: "ctrl-1" },
          title: "Complete SSO on desktop",
          location: "The desktop window",
        },
      },
      {
        v: 1,
        seq: 5,
        at: AT2,
        type: "request.resolved",
        requestId: "req-secret",
        outcome: "saved",
      },
    ]);

    const projection = projectGoat2Thread(state, { environmentId: "env-a" });
    expect(projection.runtimeRequests).toHaveLength(2);
    expect(projection.runtimeRequests.find((r) => r.id === "req-secret")?.status).toBe("resolved");
    expect(projection.runtimeRequests.find((r) => r.id === "req-handoff")?.status).toBe("pending");
    expect(projection.runs[0]?.status).toBe("waiting");

    const secretCard = projection.turnItems.find((i) => i.type === "secret_request");
    expect(secretCard).toMatchObject({
      type: "secret_request",
      label: "Deploy Token",
      delivery: "file",
      secretStatus: "saved",
    });
    const handoffCard = projection.turnItems.find((i) => i.type === "human_handoff");
    expect(handoffCard).toMatchObject({
      type: "human_handoff",
      handoff: {
        handoffId: "req-handoff",
        title: "Complete SSO on desktop",
        state: "pending",
      },
    });

    const card: ThreadCard = {
      id: "t-2",
      kind: "user",
      title: "Interactive",
      projectId: "proj-1",
      botId: null,
      parent: null,
      launchedBy: {
        kind: "launch",
        threadId: "t-launcher",
        environmentId: null,
        environmentLabel: null,
        threadTitle: "Launcher",
        via: "delegate_task",
      },
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      engineRef: { driver: "codex", id: "native-2" },
      status: "needs_you",
      needsYou: { kind: "handoff", summary: "Complete SSO on desktop" },
      latestAnswerExcerpt: "",
      children: { running: 0, total: 0 },
      followUpMode: "queue",
      archivedAt: null,
      updatedAt: AT2,
      epoch: "ep-1",
      appliedSeq: 5,
      cardSeq: 5,
    };
    const shell = projectThreadShell(card, new Map([[card.id, card]]), [
      {
        id: "decision:t-2:req-handoff",
        kind: "handoff",
        source: "pending_request",
        from: { threadId: "t-2" },
        title: "Finish SSO",
        context: "",
        options: [],
        recommended: null,
        humanRequired: true,
        counted: true,
        expiresAt: null,
        status: "open",
        answer: null,
        answeredBy: null,
        createdAt: AT,
        updatedAt: AT,
        dock: { threadId: "t-2", requestId: "req-handoff" },
      },
    ]);
    expect(shell).not.toBeNull();
    expect(shell?.launchedBy).toMatchObject({ threadId: "t-launcher", via: "delegate_task" });
    expect(shell?.createdBy).toBe("agent");
    expect(shell?.creationSource).toBe("mcp");
    expect(shell?.activeProviderThreadId).toBe("native-2");
    expect(shell?.pendingRuntimeRequest).toMatchObject({
      id: "req-handoff",
      kind: "permission",
      userOnly: true,
      handoff: { kind: "approval", title: "Complete SSO on desktop" },
    });
  });

  it("produces projections bit-for-bit identical to OrchestrationV2ThreadProjection schema decode across rich item types and overlaid outputs", () => {
    const baseState = feed("t-parity", [
      {
        v: 1,
        seq: 1,
        at: AT,
        type: "thread.created",
        kind: "bot",
        title: "Parity Bot",
        projectId: "proj-1",
        botId: "bot-main",
        parent: null,
        engineRef: { driver: "codex", id: "native-parity-1" },
        engine: {
          providerInstanceId: "codex",
          modelSelection: { instanceId: "codex", model: "gpt-5" },
          runtimeMode: "full-access",
          cwd: "/repo",
        },
        followUpMode: "followup",
      },
      {
        v: 1,
        seq: 2,
        at: AT,
        type: "input.accepted",
        inputId: "in-1",
        clientRequestId: "cr-1",
        mode: "followup",
        from: { kind: "user" },
        senderThreadId: "t-sender-1",
        text: "Run diagnostics",
        attachments: [
          { type: "image", id: "att-1", name: "shot.png", mimeType: "image/png", sizeBytes: 512 },
        ],
      },
      {
        v: 1,
        seq: 3,
        at: AT,
        type: "run.started",
        runId: "run-1",
        generation: 1,
        engineRef: { driver: "codex", id: "native-parity-1" },
        inputIds: ["in-1"],
      },
      {
        v: 1,
        seq: 4,
        at: AT,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "cmd-1",
          threadId: "t-parity",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 1,
          status: "completed",
          title: null,
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "command_execution",
          input: "echo hi",
          outputOmitted: true,
        },
      },
      {
        v: 1,
        seq: 5,
        at: AT,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "sc-1",
          threadId: "t-parity",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 2,
          status: "completed",
          title: "Capture screen",
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "screen_cell",
          action: "observe",
          cellStatus: "ok",
          durationMs: 42,
          images: [],
        },
      },
      {
        v: 1,
        seq: 6,
        at: AT,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "wp-1",
          threadId: "t-parity",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 3,
          status: "failed",
          title: null,
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "workspace_preparation",
          error: "worktree setup failed",
          reason: "setup_failed",
          canRetry: true,
          log: null,
        },
      },
      {
        v: 1,
        seq: 7,
        at: AT,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "msg-1",
          threadId: "t-parity",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 4,
          status: "completed",
          title: null,
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "assistant_message",
          messageId: "msg-1",
          text: "All checks done",
          streaming: false,
        },
      },
      {
        v: 1,
        seq: 8,
        at: AT,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "msg-1-dup",
          threadId: "t-parity",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 5,
          status: "completed",
          title: null,
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "assistant_message",
          messageId: "msg-1",
          text: "Duplicate messageId falls back to item.id",
          streaming: false,
        },
      },
      {
        v: 1,
        seq: 9,
        at: AT,
        type: "item.completed",
        runId: "run-1",
        engineLocator: null,
        item: {
          id: "fc-1",
          threadId: "t-parity",
          runId: "run-1",
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          ordinal: 6,
          status: "completed",
          title: null,
          startedAt: AT,
          completedAt: AT2,
          updatedAt: AT2,
          type: "file_change",
          fileName: "src/app.ts",
        },
      },
      {
        v: 1,
        seq: 10,
        at: AT2,
        type: "request.opened",
        requestId: "req-1",
        runId: "run-1",
        itemId: null,
        kind: "approval",
        summary: "Allow command",
        context: "npm test",
      },
      {
        v: 1,
        seq: 11,
        at: AT2,
        type: "child.started",
        childThreadId: "t-child-parity",
        byItemId: "run-1:tool-child",
        task: "Check logs",
      },
      {
        v: 1,
        seq: 12,
        at: AT2,
        type: "run.finished",
        runId: "run-1",
        outcome: "interrupted",
      },
      {
        v: 1,
        seq: 13,
        at: AT2,
        type: "session.cleared",
        reason: "user_clear",
      },
    ]);

    const stateWithOverlay = {
      ...baseState,
      toolOutput: {
        "cmd-1": { kind: "command_output" as const, text: "hi\n", finishedRunId: "run-1" },
        "fc-1": { kind: "file_change_output" as const, text: "@@ -1 +1 @@\n-a\n+b\n", finishedRunId: "run-1" },
      },
    };
    const projection = projectGoat2Thread(stateWithOverlay, { environmentId: "env-a" });
    const roundTripped = Schema.decodeUnknownSync(OrchestrationV2ThreadProjection)(projection);
    expect(projection).toEqual(roundTripped);
    const cmdItem = projection.turnItems.find((item) => item.id === "cmd-1");
    expect(cmdItem?.type).toBe("command_execution");
    expect(Object.hasOwn(cmdItem as object, "outputOmitted")).toBe(false);
    expect(projection.turnItems.find((item) => item.id === "fc-1")).toMatchObject({
      type: "file_change",
      diffStr: "@@ -1 +1 @@\n-a\n+b\n",
    });
    expect(projection.messages.map((m) => m.id)).toEqual(["in-1", "msg-1", "msg-1-dup"]);
    expect(projection.messages[0]?.senderThreadId).toBe("t-sender-1");
    expect(projection.turnItems.some((item) => item.id === "sc-1" && item.type === "dynamic_tool")).toBe(true);
    expect(projection.turnItems.some((item) => item.id === "wp-1" && item.type === "error")).toBe(true);
  });
});
