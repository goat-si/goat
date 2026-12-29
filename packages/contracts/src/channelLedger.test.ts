import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { ChannelTask, ChannelTaskEvent } from "./index.ts";

const decodeTaskEvent = Schema.decodeUnknownSync(ChannelTaskEvent);
const decodeTask = Schema.decodeUnknownSync(ChannelTask);
const { notesChangeInputId: _added, ...olderTaskFields } = ChannelTask.fields;
const decodeOlderTask = Schema.decodeUnknownSync(Schema.Struct(olderTaskFields));

const task = {
  taskId: "task-1",
  conversationId: "conv-1",
  originBindingId: "binding-1",
  originAddress: {
    kind: "slack",
    connectionId: "slack-1",
    teamId: "T1",
    channelId: "C1",
    rootTs: "1760000000.000100",
  },
  originInputId: "input-1",
  requester: {
    ownerId: "owner",
    principalId: "owner",
    displayName: "Jun",
    originKind: "slack",
    externalActorId: "U123",
    runtimeModeCeiling: "approval-required",
    grantedScopes: ["orchestration:read"],
  },
  title: "Re-verify the Opus 5.5 call",
  instruction: "Run the call again and report the latency.",
  status: "running",
  version: 3,
  generation: 1,
  worker: { environmentId: "env-1", threadId: "worker-thread", runId: "run-1", generation: 1 },
  openQuestions: [],
  createdAt: "2026-10-12T00:00:00.000Z",
  updatedAt: "2026-10-12T00:00:05.000Z",
};

describe("channel ledger wire compatibility and authority", () => {
  it("reads old ledger rows and lets older peers decode additive task fields", () => {
    const {
      requiredDeliverables: _required,
      completionReport: _report,
      ...fields
    } = ChannelTask.fields;
    const old = Schema.decodeUnknownSync(Schema.Struct(fields));
    const added = {
      completionReport: "present",
      requiredDeliverables: [{ id: "build", criterion: "Build passes", attempt: 1 }],
    };
    expect(decodeTask(task)).toEqual(task);
    expect(decodeTask({ ...task, ...added })).toMatchObject(added);
    expect(old({ ...task, ...added })).toEqual(task);
    expect(decodeOlderTask({ ...task, notesChangeInputId: "input-2" })).not.toHaveProperty(
      "notesChangeInputId",
    );
  });

  it("rejects invalid memoryGrantCeiling and enforces event discriminant payload matching", () => {
    const target = {
      environmentId: "env-1",
      projectId: "project-1",
      modelSelection: { instanceId: "codex", model: "gpt-6.1-sol" },
      runtimeMode: "approval-required",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
    };
    expect(decodeTask({ ...task, target }).target).not.toHaveProperty("memoryGrantCeiling");
    expect(() =>
      decodeTask({ ...task, target: { ...target, memoryGrantCeiling: "write" } }),
    ).toThrow();
    expect(() =>
      decodeTask({ ...task, target: { ...target, remote: { host: "mac-studio" } } }),
    ).toThrow();

    const base = {
      eventId: "event-1",
      sequence: 7,
      taskId: "task-1",
      taskVersion: 4,
      occurredAt: "2026-10-12T00:00:06.000Z",
      actor: "agent",
    };
    expect(() =>
      decodeTaskEvent({ ...base, type: "task.completed", payload: { worker: task.worker } }),
    ).toThrow();
    expect(() => decodeTaskEvent({ ...base, type: "task.deleted", payload: {} })).toThrow();
  });
});
