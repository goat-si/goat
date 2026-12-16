import { describe, expect, it } from "@effect/vitest";
import {
  ChatAttachmentId,
  CheckpointId,
  CommandId,
  ComposerContextId,
  EnvironmentId,
  MessageId,
  OrchestrationV2DispatchCommandError,
  OrchestrationV2GetThreadProjectionError,
  OrchestrationV2ThreadForkError,
  OrchestrationV2ThreadLaunchError,
  ProjectId,
  ProviderInstanceId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2Command,
  type OrchestrationV2ThreadForkInput,
  type OrchestrationV2ThreadLaunchInput,
} from "@goat2/contracts";
import { appCapabilityContextRecord } from "@goat2/shared/turnCapabilities";
import type { ProviderCapabilities, ServerProviderEntry, TurnItem } from "@goat2/contracts-rs";
import { Effect, Fiber, Stream } from "effect";
import { isTransportConnectionErrorMessage } from "../errors/transport.ts";
import { isRpcClientError } from "../rpc/client.ts";
import {
  dispatchGoat2Command,
  forkGoat2Thread,
  getGoat2TurnItem,
  handoffGoat2Worktree,
  isGoat2SendOutcomeUnknown,
  launchGoat2Thread,
  controlGoat2Goal,
  stopGoat2HeldTurn,
} from "./commandMethod.ts";
import { subscribeGoat2ProviderUpdates } from "./providersConfig.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { recordGoat2ThreadCardMeta, recordGoat2ThreadSeq } from "./threadRegistry.ts";
import { Goat2ResultUnknownError, makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type DispatchMessageCommand = Extract<OrchestrationV2Command, { type: "message.dispatch" }>;

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
const scoped = <A, E>(
  fn: (host: ReturnType<typeof makeHostDouble>, wire: Wire) => Effect.Effect<A, E>,
  host = makeHostDouble(),
) =>
  Effect.scoped(
    Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      return yield* fn(host, wire);
    }),
  );

const tid = (id = "thread-1") => ThreadId.make(id);
const cid = (id = "cmd-1") => CommandId.make(id);
const rid = (id = "run-1") => RunId.make(id);
const reqId = (id = "req-1") => RuntimeRequestId.make(id);
const created = { createdBy: "user", creationSource: "mobile" } as const;

function makeDispatchMessage(
  overrides: {
    commandId?: CommandId;
    threadId?: ThreadId;
    text?: string;
    attachments?: DispatchMessageCommand["attachments"];
    context?: DispatchMessageCommand["context"];
    deliveryIntent?: NonNullable<DispatchMessageCommand["deliveryIntent"]>;
    dispatchMode?: DispatchMessageCommand["dispatchMode"];
  } = {},
): DispatchMessageCommand {
  return {
    ...created,
    type: "message.dispatch",
    commandId: overrides.commandId ?? cid(),
    threadId: overrides.threadId ?? tid(),
    messageId: MessageId.make("msg-1"),
    text: overrides.text ?? "hello world",
    attachments: overrides.attachments ?? [],
    ...(overrides.context !== undefined ? { context: overrides.context } : {}),
    dispatchMode: overrides.dispatchMode ?? { type: "start_immediately" },
    ...(overrides.deliveryIntent !== undefined ? { deliveryIntent: overrides.deliveryIntent } : {}),
  };
}

function makeTurnItem(body: Record<string, unknown>): TurnItem {
  return {
    id: "item-1",
    threadId: "thread-1",
    runId: "run-1",
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal: 1,
    status: "completed",
    title: "Run tests",
    startedAt: "2026-12-01T10:00:00.000Z",
    completedAt: "2026-12-01T10:00:01.000Z",
    updatedAt: "2026-12-01T10:00:01.000Z",
    ...body,
  } as unknown as TurnItem;
}

describe("GOAT 2 command methods", () => {
  it("returns the host identity for a side chat and sends its prompt to that thread", async () => {
    const host = makeHostDouble({ command: (frame) => frame.type === "start_thread"
      ? { type: "command_result", ok: true, value: { threadId: "host-side" } }
      : { type: "command_result", ok: true } });
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      const createdSide = yield* dispatchGoat2Command(wire, {
        ...created, type: "thread.create", commandId: cid("create-side"), threadId: tid("client-uuid"),
        projectId: ProjectId.make("project"), title: "Side chat: Parent",
        modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
        runtimeMode: "full-access", interactionMode: "default", branch: null, worktreePath: null,
        sideChatOf: tid("parent"),
      });
      expect(createdSide).toMatchObject({ threadId: "host-side" });
      yield* dispatchGoat2Command(wire, makeDispatchMessage({
        threadId: createdSide.threadId!, text: "question", commandId: cid("send-side"),
      }));
      return host.sent;
    }), host));
    expect(result).toEqual([
      expect.objectContaining({ type: "start_thread", sideChatOf: "parent" }),
      expect.objectContaining({ type: "send_input", threadId: "host-side", text: "question" }),
    ]);
  });

  it("refuses a side-chat creation reply without a host thread id", async () => {
    const result = await run(scoped((_host, wire) => Effect.flip(dispatchGoat2Command(wire, {
      ...created, type: "thread.create", commandId: cid("missing-side"), threadId: tid("client-uuid"),
      projectId: ProjectId.make("project"), title: "Side chat: Parent",
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      runtimeMode: "full-access", interactionMode: "default", branch: null, worktreePath: null,
      sideChatOf: tid("parent"),
    }))));
    expect(result).toMatchObject({ message: "Host did not return a created threadId" });
  });

  it("uses each thread card's default mode for phone start while preserving explicit queue and steer", async () => {
    const sent = await run(scoped((host, wire) => Effect.gen(function* () {
      for (const [threadId, followUpMode] of [["human", "steer"], ["worker", "steer"], ["bot", "followup"], ["collect", "collect"]] as const) {
        const card = { threadId, appliedSeq: 1, cwd: "/repo", projectId: null, followUpMode };
        recordGoat2ThreadCardMeta(wire, card);
        yield* dispatchGoat2Command(wire, makeDispatchMessage({ threadId: tid(threadId), commandId: cid(threadId) }));
      }
      yield* dispatchGoat2Command(wire, makeDispatchMessage({ threadId: tid("human"), commandId: cid("queue"), dispatchMode: { type: "queue_after_active" } }));
      yield* dispatchGoat2Command(wire, makeDispatchMessage({ threadId: tid("bot"), commandId: cid("steer"), deliveryIntent: "steer" }));
      return host.sent;
    })));
    expect(sent.map((f) => f.type === "send_input" ? [f.clientRequestId, f.mode] : null)).toEqual([
      ["human", "steer"], ["worker", "steer"], ["bot", "followup"], ["collect", "collect"], ["queue", "followup"], ["steer", "steer"],
    ]);
  });

  it("does not retry a refused default steer as a followup", async () => {
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: false, error: { code: "conflict", reason: "steer_refused", message: "Steer refused", retryable: false } }) });
    const result = await run(scoped((h, wire) => Effect.gen(function* () {
      recordGoat2ThreadCardMeta(wire, { threadId: "human", cwd: "/repo", projectId: null, appliedSeq: 1, followUpMode: "steer" });
      const error = yield* Effect.flip(dispatchGoat2Command(wire, makeDispatchMessage({ threadId: tid("human") })));
      return { error, sent: h.sent };
    }), host));
    expect(result.error).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(result.sent).toEqual([expect.objectContaining({ type: "send_input", mode: "steer" })]);
  });

  it("refuses fork, merge back and side chat that name a remote thread before sending", async () => {
    const remoteId = tid("goat2-remote:peer-1:thread-1");
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      const fork = yield* Effect.flip(dispatchGoat2Command(wire, { ...created, type: "thread.fork", commandId: cid("remote-fork"), sourceThreadId: remoteId, targetThreadId: tid("new"), sourcePoint: { type: "latest_stable" } } as Parameters<typeof dispatchGoat2Command>[1]));
      const merge = yield* Effect.flip(dispatchGoat2Command(wire, { type: "thread.merge_back", commandId: cid("remote-merge"), sourceThreadId: remoteId, targetThreadId: tid("local"), sourcePoint: { type: "latest_stable" } } as Parameters<typeof dispatchGoat2Command>[1]));
      return { fork, merge, sent: host.sent };
    })));
    expect(String((result.fork as Error).message)).toContain("unavailable on a remote thread");
    expect(String((result.merge as Error).message)).toContain("same machine");
    expect(result.sent).toEqual([]);
  });

  it("refuses an answer with attached files instead of resolving it with the text alone", async () => {
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      const error = yield* Effect.flip(dispatchGoat2Command(wire, {
        type: "runtime-request.respond",
        threadId: tid("t-1"),
        commandId: cid("answer-with-file"),
        requestId: reqId("r-q"),
        answers: { q1: "see the screenshot" },
        attachmentsByQuestionId: {
          q1: [{ type: "image", id: "upload-1", name: "shot.png", mimeType: "image/png", sizeBytes: 10 }],
        },
      } as Parameters<typeof dispatchGoat2Command>[1]));
      return { error, sent: host.sent };
    })));
    expect(result.error).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(String((result.error as Error).message)).toContain("send the file as a normal message in this thread");
    expect(result.sent).toEqual([]);
  });

  it("routes remote send, stop and answers, and rejects unsupported remote actions", async () => {
    const remoteId = tid("goat2-remote:peer-1:thread-1");
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* dispatchGoat2Command(wire, makeDispatchMessage({ threadId: remoteId, commandId: cid("remote-send") }));
      yield* dispatchGoat2Command(wire, { type: "thread.stop", threadId: remoteId, commandId: cid("remote-stop") });
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: remoteId, commandId: cid("remote-approve"), requestId: reqId(), decision: "acceptForSession" });
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: remoteId, commandId: cid("remote-answer"), requestId: reqId(), answers: { q: "yes" } });
      // No host_status.remoteDeleteArchive yet: archive and delete stay on the phone with an update message.
      const unsupported = yield* Effect.flip(dispatchGoat2Command(wire, { type: "thread.archive", threadId: remoteId, commandId: cid("remote-archive") }));
      const unsupportedOther = yield* Effect.flip(dispatchGoat2Command(wire, { type: "thread.rename", threadId: remoteId, commandId: cid("remote-rename"), title: "x" } as never));
      return { sent: host.sent, unsupported, unsupportedOther };
    })));
    expect(result.sent).toMatchObject([
      { type: "send_input", threadId: "thread-1", machine: { nodeId: "peer-1" } },
      { type: "stop_thread", threadId: "thread-1", machine: { nodeId: "peer-1" } },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, outcome: "acceptForSession" },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, outcome: "answered" },
    ]);
    expect(result.unsupported).toMatchObject({ detail: "unsupported", message: "Update the GOAT 2 this phone is paired with to archive or delete threads on other machines." });
    expect(result.unsupportedOther).toMatchObject({ detail: "unsupported" });
  });

  it("routes same-id local and Pen inbox responses, including resend and dismissal", async () => {
    const remoteId = tid("goat2-remote:peer-1:thread-1");
    const sent = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: tid("thread-1"), commandId: cid("local"), requestId: reqId("same"), decision: "accept" });
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: remoteId, commandId: cid("approval"), requestId: reqId("same"), decision: "accept" });
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: remoteId, commandId: cid("question"), requestId: reqId("question"), answers: { q: "yes" } });
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: remoteId, commandId: cid("resend"), requestId: reqId("resend:run"), answers: { "goat2:resend": "resend" } });
      yield* dispatchGoat2Command(wire, { type: "runtime-request.respond", threadId: remoteId, commandId: cid("drop"), requestId: reqId("resend:run"), answers: { "goat2:resend": "dropped" } });
      yield* dispatchGoat2Command(wire, { type: "thread.user-input.dismiss", threadId: remoteId, commandId: cid("dismiss"), requestId: reqId("question") });
      return host.sent;
    })));
    expect(sent).toMatchObject([
      { type: "resolve_request", threadId: "thread-1", requestId: "same", outcome: "accept" },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, requestId: "same", outcome: "accept" },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, requestId: "question", outcome: "answered", answers: { q: "yes" } },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, requestId: "resend:run", outcome: "resend" },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, requestId: "resend:run", outcome: "dropped" },
      { type: "resolve_request", threadId: "thread-1", machine: { nodeId: "peer-1" }, requestId: "question", outcome: "cancel" },
    ]);
    expect(sent[0]).not.toHaveProperty("machine");
  });

  it("routes remote archive, unarchive and delete to the thread's machine once the host forwards them", async () => {
    const remoteId = tid("goat2-remote:peer-1:thread-1");
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", subId: "sub-hs", remoteDeleteArchive: true } as never);
      yield* dispatchGoat2Command(wire, { type: "thread.archive", threadId: remoteId, commandId: cid("remote-archive") });
      yield* dispatchGoat2Command(wire, { type: "thread.unarchive", threadId: remoteId, commandId: cid("remote-unarchive") });
      yield* dispatchGoat2Command(wire, { type: "thread.delete", threadId: remoteId, commandId: cid("remote-delete") });
      // A host_status without the flag (an older host after a reconnect) refuses again, sending nothing.
      host.push({ type: "host_status", subId: "sub-hs" } as never);
      const refused = yield* Effect.flip(dispatchGoat2Command(wire, { type: "thread.delete", threadId: remoteId, commandId: cid("remote-delete-2") }));
      return { sent: host.sent, refused };
    })));
    expect(result.sent).toMatchObject([
      { type: "archive_thread", threadId: "thread-1", archived: true, machine: { nodeId: "peer-1" } },
      { type: "archive_thread", threadId: "thread-1", archived: false, machine: { nodeId: "peer-1" } },
      { type: "delete_thread", threadId: "thread-1", machine: { nodeId: "peer-1" } },
    ]);
    expect(result.sent).toHaveLength(3);
    expect(result.refused).toMatchObject({ detail: "unsupported" });
  });

  it("sends a remote message with its attachments to the paired host, naming the thread's machine", async () => {
    // The attachments are draft uploads on the paired host, which carries their bytes to the thread's machine before the
    // send (crates/goat2-host-core/src/mcp/remote_attachments.rs).
    const remoteId = tid("goat2-remote:peer-1:thread-1");
    const attachments = [{ type: "image" as const, id: ChatAttachmentId.make("att_img"), name: "shot.png", mimeType: "image/png", sizeBytes: 128 }];
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* dispatchGoat2Command(wire, makeDispatchMessage({ threadId: remoteId, commandId: cid("remote-send-file"), attachments }));
      return { sent: host.sent };
    })));
    expect(result.sent).toMatchObject([
      { type: "send_input", threadId: "thread-1", machine: { nodeId: "peer-1" }, attachments: [{ type: "image", id: "att_img", name: "shot.png", mimeType: "image/png", sizeBytes: 128 }] },
    ]);
  });

  it("maps message.dispatch modes, deliveryIntent overrides, attachments, and defer_start workspaceStrategy", async () => {
    const result = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          const r1 = yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({ commandId: cid("c-start"), dispatchMode: { type: "start_immediately" } }),
          );
          const r2 = yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({
              commandId: cid("c-queue"),
              dispatchMode: { type: "queue_after_active", behindRunId: rid() },
            }),
          );
          yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({ commandId: cid("c-steer"), dispatchMode: { type: "steer_active", targetRunId: rid() } }),
          );
          yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({
              commandId: cid("c-restart"),
              dispatchMode: { type: "restart_active", targetRunId: rid() },
            }),
          );
          yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({
              commandId: cid("c-intent-steer"),
              dispatchMode: { type: "start_immediately" },
              deliveryIntent: "steer",
            }),
          );
          yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({
              commandId: cid("c-defer"),
              deliveryIntent: "restart",
              dispatchMode: {
                type: "defer_start",
                workspaceStrategy: { type: "worktree", baseRef: "main", branch: "feat/mobile", startFromOrigin: true },
              },
              attachments: [
                { type: "image", id: ChatAttachmentId.make("att_img"), name: "shot.png", mimeType: "image/png", sizeBytes: 128 },
                {
                  type: "file",
                  id: ChatAttachmentId.make("att_file"),
                  name: "notes.txt",
                  mimeType: "text/plain",
                  sizeBytes: 64,
                  source: { _tag: "pasted-text" },
                },
              ],
            }),
          );
          return { r1, r2, sent: host.sent };
        }),
      ),
    );

    expect(result.r2.sequence).toBeGreaterThan(result.r1.sequence);
    expect(result.sent.map((f) => (f.type === "send_input" ? [f.clientRequestId, f.mode] : null))).toEqual([
      ["c-start", "followup"],
      ["c-queue", "followup"],
      ["c-steer", "steer"],
      ["c-restart", "interrupt"],
      ["c-intent-steer", "steer"],
      ["c-defer", "interrupt"],
    ]);
    expect(result.sent[0] && "attachments" in result.sent[0]).toBe(false);
    expect(result.sent[5]).toMatchObject({
      type: "send_input",
      clientRequestId: "c-defer",
      mode: "interrupt",
      workspaceStrategy: { type: "worktree", baseRef: "main", branch: "feat/mobile", startFromOrigin: true },
      attachments: [
        { type: "image", id: "att_img", name: "shot.png", mimeType: "image/png", sizeBytes: 128 },
        { type: "file", id: "att_file", name: "notes.txt", mimeType: "text/plain", sizeBytes: 64 },
      ],
    });
  });

  it("refuses unknown attachment types without sending a frame and preserves clientRequestId across explicit resends", async () => {
    const unknownAtt = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          const err = yield* Effect.flip(
            dispatchGoat2Command(
              wire,
              makeDispatchMessage({
                attachments: [
                  { type: "audio", id: ChatAttachmentId.make("att_audio"), name: "clip.wav", mimeType: "audio/wav", sizeBytes: 512 },
                ],
              }),
            ),
          );
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(unknownAtt.err).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(unknownAtt.sent).toHaveLength(0);

    const resent = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          const cmd = makeDispatchMessage({ commandId: cid("same-cmd-id") });
          yield* dispatchGoat2Command(wire, cmd);
          yield* dispatchGoat2Command(wire, cmd);
          return host.sent;
        }),
      ),
    );
    expect(resent).toHaveLength(2);
    const [first, second] = resent;
    if (first?.type !== "send_input" || second?.type !== "send_input") throw new Error("expected send_input");
    expect(first.clientRequestId).toBe("same-cmd-id");
    expect(second.clientRequestId).toBe("same-cmd-id");
    expect(first.reqId).not.toBe(second.reqId);
  });

  it("fails closed on mid-flight disconnect and unknown_outcome without auto-resending", async () => {
    const disconnect = await run(
      scoped(
        (host, wire) =>
          Effect.gen(function* () {
            yield* wire.hello;
            const fiber = yield* Effect.forkChild(
              Effect.flip(dispatchGoat2Command(wire, makeDispatchMessage({ commandId: cid("inflight") }))),
            );
            yield* Effect.yieldNow;
            host.drop(1006, "network dropped");
            return { err: yield* Fiber.join(fiber), sent: host.sent };
          }),
        makeHostDouble({ command: () => undefined }),
      ),
    );
    expect(disconnect.sent).toHaveLength(1);
    expect(disconnect.err).toBeInstanceOf(Goat2ResultUnknownError);
    expect(isGoat2SendOutcomeUnknown(disconnect.err)).toBe(true);
    expect(isRpcClientError(disconnect.err)).toBe(false);
    expect(isTransportConnectionErrorMessage(disconnect.err instanceof Error ? disconnect.err.message : null)).toBe(false);

    const unknownOutcome = await run(
      scoped(
        (host, wire) =>
          Effect.gen(function* () {
            const err = yield* Effect.flip(
              dispatchGoat2Command(wire, makeDispatchMessage({ commandId: cid("unknown-ack") })),
            );
            return { err, sent: host.sent };
          }),
        makeHostDouble({
          command: () => ({
            type: "command_result",
            ok: false,
            error: { code: "unknown_outcome", reason: "engine_ack_lost", message: "Lost ack", retryable: false },
          }),
        }),
      ),
    );
    expect(unknownOutcome.sent).toHaveLength(1);
    expect(unknownOutcome.err).toBeInstanceOf(Goat2ResultUnknownError);
    expect(isGoat2SendOutcomeUnknown(unknownOutcome.err)).toBe(true);
    expect(isRpcClientError(unknownOutcome.err)).toBe(false);
    expect(unknownOutcome.err).toMatchObject({ code: 0, reason: "engine_ack_lost" });

    const rejected = await run(
      scoped(
        (_host, wire) =>
          Effect.flip(dispatchGoat2Command(wire, makeDispatchMessage({ commandId: cid("archived-cmd") }))),
        makeHostDouble({
          command: () => ({
            type: "command_result",
            ok: false,
            error: { code: "failed_precondition", reason: "thread_archived", message: "Thread is archived", retryable: false },
          }),
        }),
      ),
    );
    expect(rejected).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(rejected).toMatchObject({ commandId: "archived-cmd", detail: "thread_archived", message: "Thread is archived" });
  });

  it("maps stop, interrupt, archive, unarchive, runtime-request.respond, and user-input.dismiss", async () => {
    const result = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* dispatchGoat2Command(wire, { type: "thread.stop", commandId: cid("c-stop"), threadId: tid("t-1") });
          yield* dispatchGoat2Command(wire, {
            type: "run.interrupt",
            commandId: cid("c-int"),
            threadId: tid("t-2"),
            runId: rid("r-1"),
          });
          yield* dispatchGoat2Command(wire, { type: "thread.archive", commandId: cid("c-arch"), threadId: tid("t-3") });
          yield* dispatchGoat2Command(wire, { type: "thread.unarchive", commandId: cid("c-unarch"), threadId: tid("t-3") });
          yield* dispatchGoat2Command(wire, {
            type: "runtime-request.respond",
            commandId: cid("c-approve"),
            threadId: tid("t-1"),
            requestId: reqId("r-approve"),
            decision: "acceptForSession",
            feedback: "looks good",
          });
          yield* dispatchGoat2Command(wire, {
            type: "runtime-request.respond",
            commandId: cid("c-answer"),
            threadId: tid("t-1"),
            requestId: reqId("r-answer"),
            answers: { q1: "yes", q2: ["a", "b"] },
            feedback: "extra note",
          });
          yield* dispatchGoat2Command(wire, {
            type: "thread.user-input.dismiss",
            commandId: cid("c-dismiss"),
            threadId: tid("t-1"),
            requestId: reqId("r-dismiss"),
          });
          const missingPayload = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "runtime-request.respond",
              commandId: cid("c-empty"),
              threadId: tid("t-1"),
              requestId: reqId("r-empty"),
            }),
          );
          return { sent: host.sent, missingPayload };
        }),
      ),
    );
    expect(result.sent).toMatchObject([
      { type: "stop_thread", clientRequestId: "c-stop", threadId: "t-1" },
      { type: "stop_thread", clientRequestId: "c-int", threadId: "t-2" },
      { type: "archive_thread", clientRequestId: "c-arch", threadId: "t-3", archived: true },
      { type: "archive_thread", clientRequestId: "c-unarch", threadId: "t-3", archived: false },
      { type: "resolve_request", clientRequestId: "c-approve", requestId: "r-approve", outcome: "acceptForSession", text: "looks good" },
      { type: "resolve_request", clientRequestId: "c-answer", requestId: "r-answer", outcome: "answered", answers: { q1: "yes", q2: ["a", "b"] }, text: "extra note" },
      { type: "resolve_request", clientRequestId: "c-dismiss", requestId: "r-dismiss", outcome: "cancel" },
    ]);
    expect(result.missingPayload).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(result.sent).toHaveLength(7);
  });

  it("maps thread.fork and forkGoat2Thread, refuses checkpoint/sideChat, and maps refusal reasons", async () => {
    const okHost = makeHostDouble({
      command: (frame) =>
        frame.type === "fork_thread"
          ? { type: "command_result", ok: true, value: { threadId: "host-assigned-thread" } }
          : { type: "command_result", ok: true },
    });
    const ok = await run(
      scoped(
        (host, wire) =>
          Effect.gen(function* () {
            yield* dispatchGoat2Command(wire, {
              ...created,
              type: "thread.fork",
              commandId: cid("c-fork-cmd"),
              sourceThreadId: tid("src-1"),
              targetThreadId: tid("ignored"),
              sourcePoint: { type: "latest_stable" },
              title: "Forked Title",
            });
            const sideChatErr = yield* Effect.flip(
              dispatchGoat2Command(wire, {
                ...created,
                type: "thread.fork",
                commandId: cid("c-fork-side"),
                sourceThreadId: tid("src-1"),
                targetThreadId: tid("t-side"),
                sourcePoint: { type: "latest_stable" },
                sideChat: true,
              }),
            );
            const checkpointCmdErr = yield* Effect.flip(
              dispatchGoat2Command(wire, {
                ...created,
                type: "thread.fork",
                commandId: cid("c-fork-cp"),
                sourceThreadId: tid("src-1"),
                targetThreadId: tid("t-cp"),
                sourcePoint: { type: "checkpoint", checkpointId: CheckpointId.make("cp-1") },
              }),
            );
            const forkInput: OrchestrationV2ThreadForkInput = {
              commandId: cid("c-fork-rpc"),
              sourceThreadId: tid("src-2"),
              targetThreadId: tid("placeholder"),
              sourcePoint: { type: "run", runId: rid("run-42") },
              title: "Worktree Fork",
              workspace: { type: "worktree", includeUncommitted: false },
            };
            const forkRes = yield* forkGoat2Thread(wire, forkInput);
            const forkCurrent = yield* forkGoat2Thread(wire, {
              commandId: cid("c-fork-current"),
              sourceThreadId: tid("src-2"),
              targetThreadId: tid("placeholder-2"),
              sourcePoint: { type: "latest_stable" },
              workspace: { type: "current" },
            });
            yield* forkGoat2Thread(wire, {
              commandId: cid("c-fork-wt"),
              sourceThreadId: tid("src-2"),
              targetThreadId: tid("placeholder-3"),
              sourcePoint: { type: "latest_stable" },
              workspace: { type: "worktree" },
            });
            const checkpointRpcErr = yield* Effect.flip(
              forkGoat2Thread(wire, {
                commandId: cid("c-fork-rpc-cp"),
                sourceThreadId: tid("src-2"),
                targetThreadId: tid("placeholder-4"),
                sourcePoint: { type: "checkpoint", checkpointId: CheckpointId.make("cp-2") },
                workspace: { type: "current" },
              }),
            );
            return { sent: host.sent, sideChatErr, checkpointCmdErr, forkRes, forkCurrent, checkpointRpcErr };
          }),
        okHost,
      ),
    );

    expect(ok.sideChatErr).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(ok.checkpointCmdErr).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(ok.checkpointRpcErr).toBeInstanceOf(OrchestrationV2ThreadForkError);
    expect(ok.checkpointRpcErr).toMatchObject({ reason: "unsupported" });
    expect(ok.forkRes.targetThreadId).toBe("host-assigned-thread");
    expect(ok.forkCurrent.sequence).toBeGreaterThan(ok.forkRes.sequence);
    expect(ok.sent).toHaveLength(4);
    expect(ok.sent[0]).toMatchObject({ type: "fork_thread", threadId: "src-1", title: "Forked Title" });
    expect("runId" in (ok.sent[0] ?? {})).toBe(false);
    expect(ok.sent[1]).toMatchObject({
      type: "fork_thread",
      threadId: "src-2",
      runId: "run-42",
      title: "Worktree Fork",
      worktree: { includeUncommitted: false },
    });
    expect("worktree" in (ok.sent[2] ?? {})).toBe(false);
    expect(ok.sent[3]).toMatchObject({ type: "fork_thread", threadId: "src-2", worktree: {} });

    const missingId = await run(
      scoped(
        (_h, wire) =>
          Effect.flip(
            forkGoat2Thread(wire, {
              commandId: cid("c-no-id"),
              sourceThreadId: tid("src-err"),
              targetThreadId: tid("dst-err"),
              sourcePoint: { type: "latest_stable" },
              workspace: { type: "current" },
            }),
          ),
        makeHostDouble({ command: () => ({ type: "command_result", ok: true }) }),
      ),
    );
    expect(missingId).toBeInstanceOf(OrchestrationV2ThreadForkError);
    expect(missingId).toMatchObject({ reason: "fork_failed" });

    for (const [code, reason, expected] of [
      ["failed_precondition", "not_git_repository", "not_git_repository"],
      ["failed_precondition", "side_chat_forbidden", "side_chat"],
      ["unavailable", "not_available", "unsupported"],
      ["internal", "unexpected", "fork_failed"],
    ] as const) {
      const err = await run(
        scoped(
          (_h, wire) =>
            Effect.flip(
              forkGoat2Thread(wire, {
                commandId: cid(`c-ref-${reason}`),
                sourceThreadId: tid("src-err"),
                targetThreadId: tid("dst-err"),
                sourcePoint: { type: "latest_stable" },
                workspace: { type: "current" },
              }),
            ),
          makeHostDouble({
            command: () => ({
              type: "command_result",
              ok: false,
              error: { code, reason, message: reason, retryable: false },
            }),
          }),
        ),
      );
      expect(err).toBeInstanceOf(OrchestrationV2ThreadForkError);
      expect(err).toMatchObject({ reason: expected });
    }
  });

  it("handles getGoat2TurnItem projection, item not_found, unknown body, empty value, and thread_not_found", async () => {
    const commandItem = makeTurnItem({ type: "command_execution", input: "pnpm test", output: "ok\n", exitCode: 0 });
    const unknownItem = makeTurnItem({ type: "future_goat2_only_item", payload: { hello: true } });
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "get_turn_item") return { type: "command_result", ok: true };
        if (frame.itemId === "item-ok") return { type: "command_result", ok: true, value: { turnItem: commandItem } };
        if (frame.itemId === "item-unknown") return { type: "command_result", ok: true, value: { turnItem: unknownItem } };
        if (frame.itemId === "item-empty") return { type: "command_result", ok: true };
        if (frame.itemId === "item-missing") {
          return {
            type: "command_result",
            ok: false,
            error: { code: "not_found", reason: "item_not_found", message: "No item", retryable: false },
          };
        }
        return {
          type: "command_result",
          ok: false,
          error: { code: "not_found", reason: "thread_not_found", message: "No thread", retryable: false },
        };
      },
    });
    const outcome = await run(
      scoped(
        (_h, wire) =>
          Effect.gen(function* () {
            const ok = yield* getGoat2TurnItem(wire, { threadId: tid("thread-1"), itemId: TurnItemId.make("item-ok") });
            const unknown = yield* getGoat2TurnItem(wire, { threadId: tid("thread-1"), itemId: TurnItemId.make("item-unknown") });
            const empty = yield* getGoat2TurnItem(wire, { threadId: tid("thread-1"), itemId: TurnItemId.make("item-empty") });
            const missing = yield* getGoat2TurnItem(wire, { threadId: tid("thread-1"), itemId: TurnItemId.make("item-missing") });
            const threadErr = yield* Effect.flip(
              getGoat2TurnItem(wire, { threadId: tid("thread-missing"), itemId: TurnItemId.make("item-other") }),
            );
            return { ok, unknown, empty, missing, threadErr };
          }),
        host,
      ),
    );
    expect(outcome.ok.item).toMatchObject({ type: "command_execution", input: "pnpm test", output: "ok\n", exitCode: 0 });
    expect(outcome.unknown).toEqual({ item: null });
    expect(outcome.empty).toEqual({ item: null });
    expect(outcome.missing).toEqual({ item: null });
    expect(outcome.threadErr).toBeInstanceOf(OrchestrationV2GetThreadProjectionError);
    expect(outcome.threadErr).toMatchObject({ threadId: "thread-missing", message: "No thread" });
  });

  it("refuses unmapped dispatchCommand variants explicitly without sending any frame", async () => {
    const { err, sent } = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          const err = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "thread.guest-share.close",
              commandId: cid("c-share"),
              threadId: tid("t-1"),
            }),
          );
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(err).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect(err).toMatchObject({
      commandId: "c-share",
      commandType: "thread.guest-share.close",
      message: 'Command "thread.guest-share.close" is not supported by this host',
    });
    expect(sent).toHaveLength(0);
  });

  it("maps in-thread GOAT 2 decision sentinel answers to resolve_request outcome decided with optionId", async () => {
    const { GOAT2_DECISION_QUESTION_ID } = await import("./threadProjection.ts");
    const { sent, blankErr } = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* dispatchGoat2Command(wire, {
            type: "runtime-request.respond",
            commandId: cid("c-dec-opt"),
            threadId: tid("t-dec"),
            requestId: RuntimeRequestId.make("req-dec-1"),
            answers: { [GOAT2_DECISION_QUESTION_ID]: "opt_canary" },
            feedback: "Ship 10% first",
          });
          const blankErr = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "runtime-request.respond",
              commandId: cid("c-dec-blank"),
              threadId: tid("t-dec"),
              requestId: RuntimeRequestId.make("req-dec-1"),
              answers: { [GOAT2_DECISION_QUESTION_ID]: "   " },
            }),
          );
          return { sent: host.sent, blankErr };
        }),
      ),
    );
    expect(sent).toEqual([
      expect.objectContaining({
        type: "resolve_request",
        clientRequestId: "c-dec-opt",
        threadId: "t-dec",
        requestId: "req-dec-1",
        outcome: "decided",
        optionId: "opt_canary",
        text: "Ship 10% first",
      }),
    ]);
    expect(blankErr).toBeInstanceOf(OrchestrationV2DispatchCommandError);
  });

  it("decodes scoped reused TurnItemIds into runId + itemId for get_turn_item", async () => {
    const { encodeScopedTurnItemId } = await import("./threadProjection.ts");
    const scopedId = TurnItemId.make(encodeScopedTurnItemId("run-2", "shared-item"));
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "get_turn_item") return { type: "command_result", ok: true };
        return {
          type: "command_result",
          ok: true,
          value: {
            turnItem: {
              id: frame.itemId,
              threadId: frame.threadId,
              runId: frame.runId ?? null,
              providerThreadId: null,
              providerTurnId: null,
              nativeItemRef: null,
              parentItemId: null,
              ordinal: 2,
              status: "completed",
              title: "Run 2 command",
              startedAt: "2026-11-01T00:00:00.000Z",
              completedAt: "2026-11-01T00:00:01.000Z",
              updatedAt: "2026-11-01T00:00:01.000Z",
              type: "command_execution",
              input: "echo run2",
              output: "run2\n",
              exitCode: 0,
            },
          },
        };
      },
    });
    const { res, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.map(getGoat2TurnItem(wire, { threadId: tid("t-1"), itemId: scopedId }), (res) => ({
            res,
            sent: h.sent,
          })),
        host,
      ),
    );
    expect(sent).toEqual([
      expect.objectContaining({
        type: "get_turn_item",
        threadId: "t-1",
        itemId: "shared-item",
        runId: "run-2",
      }),
    ]);
    expect(res.item).toMatchObject({
      id: scopedId,
      runId: "run-2",
      type: "command_execution",
      output: "run2\n",
    });
  });

  it("sends both persistenceMode values alongside ordinary effort on model changes", async () => {
    const sent = await run(scoped((host, wire) => Effect.gen(function* () {
      for (const value of [true, false]) {
        yield* dispatchGoat2Command(wire, {
          type: "thread.model-selection.set", commandId: cid(String(value)), threadId: tid(),
          modelSelection: {
            instanceId: ProviderInstanceId.make("local"), model: "model",
            options: [{ id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value }],
          },
        });
      }
      return host.sent;
    })));
    expect(sent).toMatchObject([true, false].map((value) => ({
      type: "change_thread", threadId: "thread-1",
      modelSelection: { options: [{ id: "reasoningEffort", value: "high" }, { id: "persistenceMode", value }] },
    })));
  });

  it("maps thread.create to start_thread for real and synthetic folder projects", async () => {
    const { sent } = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* dispatchGoat2Command(wire, {
            ...created,
            type: "thread.create",
            commandId: cid("c-create-real"),
            threadId: tid("t-client"),
            projectId: ProjectId.make("proj-1"),
            title: "Ship Wave B1",
            modelSelection: {
              instanceId: ProviderInstanceId.make("codex"),
              model: "gpt-5",
              options: [{ id: "reasoningEffort", value: "high" }],
            },
            runtimeMode: "full-access",
            interactionMode: "default",
            branch: "main",
            worktreePath: null,
            initialMessage: {
              messageId: MessageId.make("m-1"),
              text: "Hello host",
              attachments: [
                {
                  type: "image",
                  id: ChatAttachmentId.make("att-1"),
                  name: "shot.png",
                  mimeType: "image/png",
                  sizeBytes: 512,
                },
              ],
              workspaceStrategy: { type: "worktree", baseRef: "origin/main", branch: "feat/b1", startFromOrigin: true },
            },
          });
          yield* dispatchGoat2Command(wire, {
            ...created,
            type: "thread.create",
            commandId: cid("c-create-folder"),
            threadId: tid("t-folder"),
            projectId: ProjectId.make("goat2-folder:/Users/jun/repo"),
            title: "Folder Thread",
            modelSelection: {
              instanceId: ProviderInstanceId.make("claude"),
              model: "claude-sonnet-4-5",
            },
            runtimeMode: "approval-required",
            interactionMode: "default",
            branch: null,
            worktreePath: null,
          });
          return { sent: host.sent };
        }),
      ),
    );
    expect(sent).toEqual([
      expect.objectContaining({
        type: "start_thread",
        clientRequestId: "c-create-real",
        kind: "user",
        title: "Ship Wave B1",
        projectId: "proj-1",
        modelSelection: {
          instanceId: "codex",
          model: "gpt-5",
          options: [{ id: "reasoningEffort", value: "high" }],
        },
        runtimeMode: "full-access",
        text: "Hello host",
        attachments: [
          { type: "image", id: "att-1", name: "shot.png", mimeType: "image/png", sizeBytes: 512 },
        ],
        workspaceStrategy: { type: "worktree", baseRef: "origin/main", branch: "feat/b1", startFromOrigin: true },
      }),
      expect.objectContaining({
        type: "start_thread",
        clientRequestId: "c-create-folder",
        kind: "user",
        title: "Folder Thread",
        cwd: "/Users/jun/repo",
        runtimeMode: "approval-required",
      }),
    ]);
    expect(sent[1]).not.toHaveProperty("projectId");
  });

  it("launches a thread via start_thread and returns host threadId and initial projection", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type !== "start_thread") return { type: "command_result", ok: true };
        return {
          type: "command_result",
          ok: true,
          value: { threadId: "t-host-42", deduped: false },
        };
      },
    });
    const input: OrchestrationV2ThreadLaunchInput = {
      commandId: cid("c-launch-1"),
      creationSource: "mobile",
      projectId: ProjectId.make("proj-1"),
      title: "Launch From Phone",
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "existing_worktree", worktreePath: "/repo/wt-1", branch: "feat/x" },
      initialMessage: {
        messageId: MessageId.make("m-init"),
        text: "Start working",
        attachments: [],
      },
    };
    const { res, sent } = await run(
      scoped(
        (h, wire) =>
          Effect.map(launchGoat2Thread(wire, input), (res) => ({ res, sent: h.sent })),
        host,
      ),
    );
    expect(sent).toEqual([
      expect.objectContaining({
        type: "start_thread",
        clientRequestId: "c-launch-1",
        kind: "user",
        projectId: "proj-1",
        cwd: "/repo/wt-1",
        title: "Launch From Phone",
        text: "Start working",
        workspaceStrategy: { type: "existing_worktree", worktreePath: "/repo/wt-1", branch: "feat/x" },
      }),
    ]);
    expect(res.threadId).toBe("t-host-42");
    expect(res.resumed).toBe(false);
    expect(res.projection.thread.id).toBe("t-host-42");
    expect(res.projection.thread.projectId).toBe("proj-1");
    expect(res.projection.thread.title).toBe("Launch From Phone");
    expect(res.projection.thread.branch).toBe("feat/x");
    expect(res.projection.thread.worktreePath).toBe("/repo/wt-1");
  });

  it("maps launchGoat2Thread refusals to OrchestrationV2ThreadLaunchError and preserves unknown outcome", async () => {
    const refusedHost = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: { code: "not_found", reason: "project_not_found", message: "Project missing", retryable: false },
      }),
    });
    const baseInput: OrchestrationV2ThreadLaunchInput = {
      commandId: cid("c-launch-err"),
      projectId: ProjectId.make("proj-missing"),
      title: "Broken",
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      runtimeMode: "full-access",
      interactionMode: "default",
      workspaceStrategy: { type: "root" },
    };
    const refused = await run(scoped((_h, wire) => Effect.flip(launchGoat2Thread(wire, baseInput)), refusedHost));
    expect(refused).toBeInstanceOf(OrchestrationV2ThreadLaunchError);
    expect((refused as OrchestrationV2ThreadLaunchError).message).toBe("Project missing");

    const dropHost = makeHostDouble({
      command: () => undefined,
      onSend: (frame, { drop }) => {
        if (frame.type === "start_thread") drop(1006, "dropped mid-launch");
      },
    });
    const unknown = await run(scoped((_h, wire) => Effect.flip(launchGoat2Thread(wire, baseInput)), dropHost));
    expect(isGoat2SendOutcomeUnknown(unknown)).toBe(true);
    expect(unknown).toBeInstanceOf(Goat2ResultUnknownError);
  });

  it("refuses reuseExistingThread without sending frames", async () => {
    const result = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          const reuseErr = yield* Effect.flip(
            launchGoat2Thread(wire, {
              commandId: cid("c-launch-reuse"),
              projectId: ProjectId.make("proj-1"),
              title: "Reuse Attempt",
              reuseExistingThread: true,
              modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
              runtimeMode: "full-access",
              interactionMode: "default",
              workspaceStrategy: { type: "root" },
            }),
          );
          return { reuseErr, sent: host.sent };
        }),
      ),
    );
    expect(result.sent).toHaveLength(0);
    expect(result.reuseErr).toBeInstanceOf(OrchestrationV2ThreadLaunchError);
    expect((result.reuseErr as OrchestrationV2ThreadLaunchError).message).toContain(
      "Reusing an existing thread during launch is not supported by this host",
    );
  });

  it("forwards interactionMode on start_thread and thread.interaction-mode.set on change_thread", async () => {
    // Plan is sent only for a provider whose host entry advertises ServerProviderEntry.planMode.supported.
    const planProvider: ServerProviderEntry = {
      instanceId: "codex", driver: "codex", enabled: true, planMode: { supported: true },
      capabilities: {} as ProviderCapabilities,
      probe: { installed: true, version: "1", status: "ready", auth: { status: "authenticated" }, models: [], checkedAt: "2026-12-01T12:00:00Z" },
    };
    const startHost = makeHostDouble({
      subscriptions: { subscribe_providers: [{ type: "providers", providers: [planProvider] }] },
      command: (frame) => ({
        type: "command_result",
        ok: true,
        ...(frame.type === "start_thread" ? { value: { threadId: "thr_plan_launched" } } : {}),
      }),
    });
    const result = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* Stream.runHead(subscribeGoat2ProviderUpdates(wire));
          recordGoat2ThreadCardMeta(wire, { threadId: "t-1", appliedSeq: 1, cwd: "/repo", projectId: null, providerInstanceId: "codex" });
          yield* launchGoat2Thread(wire, {
            commandId: cid("c-launch-plan"),
            projectId: ProjectId.make("proj-1"),
            title: "Plan Launch",
            modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
            runtimeMode: "full-access",
            interactionMode: "plan",
            workspaceStrategy: { type: "root" },
          });
          yield* dispatchGoat2Command(wire, {
            ...created,
            type: "thread.create",
            commandId: cid("c-create-plan"),
            threadId: tid("t-plan"),
            projectId: ProjectId.make("proj-1"),
            title: "Plan Create",
            modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
            runtimeMode: "full-access",
            interactionMode: "plan",
            branch: null,
            worktreePath: null,
          });
          yield* dispatchGoat2Command(wire, {
            ...created,
            type: "thread.interaction-mode.set",
            commandId: cid("c-set-plan"),
            threadId: tid("t-1"),
            interactionMode: "plan",
          });
          return { sent: host.sent.filter((frame) => "clientRequestId" in frame) };
        }),
        startHost,
      ),
    );

    expect(result.sent[0]).toMatchObject({
      type: "start_thread",
      title: "Plan Launch",
      interactionMode: "plan",
    });
    expect(result.sent[1]).toMatchObject({
      type: "start_thread",
      title: "Plan Create",
      interactionMode: "plan",
    });
    expect(result.sent[2]).toMatchObject({
      type: "change_thread",
      threadId: "t-1",
      interactionMode: "plan",
    });
  });

  it("maps structured contextRecords and legacy-serializes unmapped records on send_input and start_thread", async () => {
    const envId = EnvironmentId.make("env-1");
    const threadCtxId = ComposerContextId.make("ctx-thread-1");
    const appRecord = appCapabilityContextRecord({ id: "com.apple.Safari", name: "Safari" });
    const appCtxId = appRecord.contextId;
    const tabCtxId = ComposerContextId.make("ctx-tab-1");
    const prCtxId = ComposerContextId.make("ctx-pr-42");

    const mixedContext = {
      version: 1 as const,
      records: [
        {
          version: 1 as const,
          kind: "thread" as const,
          contextId: threadCtxId,
          label: "Fix auth",
          environmentId: envId,
          threadId: ThreadId.make("thr_ref_1"),
          title: "Fix auth",
        },
        appRecord,
        {
          version: 1 as const,
          kind: "preview-tab" as const,
          contextId: tabCtxId,
          label: "Docs",
          environmentId: envId,
          browserInstanceId: "browser-1",
          tabId: "tab-9",
          title: "Docs",
          url: "https://example.com/docs",
        },
        {
          version: 1 as const,
          kind: "review-comment" as const,
          contextId: prCtxId,
          label: "#42",
          sectionId: "pull-request:42",
          sectionTitle: "PR #42",
          filePath: "PR #42",
          startIndex: 0,
          endIndex: 0,
          rangeLabel: "Fix mobile composer",
          text: "PR #42 body",
          diff: "",
        },
      ],
    };

    const inlineText =
      `Check [Fix auth](goat-context://v1/thread/${threadCtxId}) ` +
      `[Safari](goat-context://v1/capability/${appCtxId}) ` +
      `[Docs](goat-context://v1/preview-tab/${tabCtxId}) ` +
      `and [#42](goat-context://v1/review-comment/${prCtxId})`;

    const ctxHost = makeHostDouble({
      command: (frame) => ({
        type: "command_result",
        ok: true,
        ...(frame.type === "start_thread" ? { value: { threadId: "thr_ctx_launched" } } : {}),
      }),
    });
    const result = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({
              commandId: cid("c-ctx-send"),
              text: inlineText,
              context: mixedContext,
            }),
          );
          yield* launchGoat2Thread(wire, {
            commandId: cid("c-ctx-launch"),
            projectId: ProjectId.make("proj-1"),
            title: "With Context",
            modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
            runtimeMode: "full-access",
            interactionMode: "default",
            workspaceStrategy: { type: "root" },
            initialMessage: {
              messageId: MessageId.make("m-ctx"),
              text: "Look at [Fix auth](goat-context://v1/thread/ctx-thread-1)",
              attachments: [],
              context: {
                version: 1,
                records: [mixedContext.records[0]!],
              },
            },
          });
          return { sent: host.sent };
        }),
        ctxHost,
      ),
    );

    const sendFrame = result.sent[0];
    expect(sendFrame?.type).toBe("send_input");
    if (sendFrame?.type === "send_input") {
      expect(sendFrame.contextRecords).toEqual([
        { kind: "thread", mentionId: "ctx-thread-1", threadId: "thr_ref_1", title: "Fix auth" },
        { kind: "app", mentionId: appCtxId, appBundleId: "com.apple.Safari", name: "Safari" },
        {
          kind: "tab",
          mentionId: "ctx-tab-1",
          tabId: "tab-9",
          title: "Docs",
          url: "https://example.com/docs",
          environmentId: "env-1",
          browserInstanceId: "browser-1",
        },
      ]);
      expect(sendFrame.text).not.toContain("goat-context://v1/");
      expect(sendFrame.text).toContain("[Thread: Fix auth](thread:thr_ref_1)");
      expect(sendFrame.text).toContain("[@Safari](app:com.apple.Safari)");
      expect(sendFrame.text).toContain("PR #42 body");
    }

    const launchFrame = result.sent[1];
    expect(launchFrame?.type).toBe("start_thread");
    if (launchFrame?.type === "start_thread") {
      expect(launchFrame.contextRecords).toEqual([
        { kind: "thread", mentionId: "ctx-thread-1", threadId: "thr_ref_1", title: "Fix auth" },
      ]);
      expect(launchFrame.text).toContain("[Thread: Fix auth](thread:thr_ref_1)");
      expect(launchFrame.text).not.toContain("goat-context://v1/");
      expect("interactionMode" in launchFrame).toBe(false);
    }
  });

  it("gates remote thread.visit on host_status.remoteMarkRead and routes mark_read with machine + observed seq", async () => {
    const remoteId = ThreadId.make("goat2-remote:cc-02:thr-remote-1");

    // 1. Before host_status arrives (unknown): fail closed, send nothing.
    const unknownResult = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          const err = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "thread.visit",
              commandId: cid("visit-unknown"),
              threadId: remoteId,
              visitedAt: "2026-12-03T12:00:00.000Z",
            }),
          );
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(unknownResult.err).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect((unknownResult.err as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");
    expect(unknownResult.sent).toEqual([]);

    // 2. Host sends host_status without remoteMarkRead: fail closed, send nothing.
    const unsupportedResult = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* wire.hello;
          host.push({ type: "host_status", subId: "sub-hs" });
          const err = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "thread.visit",
              commandId: cid("visit-unsupported"),
              threadId: remoteId,
              visitedAt: "2026-12-03T12:00:00.000Z",
            }),
          );
          return { err, sent: host.sent };
        }),
      ),
    );
    expect(unsupportedResult.err).toBeInstanceOf(OrchestrationV2DispatchCommandError);
    expect((unsupportedResult.err as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");
    expect(unsupportedResult.sent).toEqual([]);

    // 3. Host sends host_status with remoteMarkRead: true:
    //    - without an observed positive seq -> fail closed, send nothing (never MAX_SAFE_INTEGER);
    //    - with an observed seq -> decodes remote ID and sends machine + exact observed seq;
    //    - subsequent host_status without remoteMarkRead reverts to fail-closed.
    const supportedResult = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* wire.hello;
          host.push({ type: "host_status", subId: "sub-hs", remoteMarkRead: true });
          const missingSeqErr = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "thread.visit",
              commandId: cid("visit-no-seq"),
              threadId: remoteId,
              visitedAt: "2026-12-03T12:00:00.000Z",
            }),
          );
          recordGoat2ThreadSeq(wire, remoteId, 17);
          yield* dispatchGoat2Command(wire, {
            type: "thread.visit",
            commandId: cid("visit-supported"),
            threadId: remoteId,
            visitedAt: "2026-12-03T12:00:00.000Z",
          });
          // Subsequent host_status without remoteMarkRead reverts to fail-closed.
          host.push({ type: "host_status", subId: "sub-hs" });
          const revokedErr = yield* Effect.flip(
            dispatchGoat2Command(wire, {
              type: "thread.visit",
              commandId: cid("visit-revoked"),
              threadId: remoteId,
              visitedAt: "2026-12-03T12:01:00.000Z",
            }),
          );
          return { sent: host.sent, missingSeqErr, revokedErr };
        }),
      ),
    );
    expect((supportedResult.missingSeqErr as OrchestrationV2DispatchCommandError).detail).toBe(
      "unsupported",
    );
    expect(supportedResult.sent).toEqual([
      expect.objectContaining({
        type: "mark_read",
        threadId: "thr-remote-1",
        machine: { nodeId: "cc-02", name: "cc-02" },
        seq: 17,
      }),
    ]);
    expect((supportedResult.revokedErr as OrchestrationV2DispatchCommandError).detail).toBe(
      "unsupported",
    );
  });

  it("falls back cleanly from whitespace-only mention titles/names and preserves remote host machine names", async () => {
    const envId = EnvironmentId.make("env-1");
    const remoteThreadCtxId = ComposerContextId.make("ctx-remote-thread");
    const appRecord = {
      ...appCapabilityContextRecord({ id: "com.apple.Safari", name: "   " }),
      label: "Safari Browser",
    };
    const result = await run(
      scoped((host, wire) =>
        Effect.gen(function* () {
          yield* dispatchGoat2Command(
            wire,
            makeDispatchMessage({
              commandId: cid("c-ctx-fallback"),
              text:
                `See [Fallback Thread](goat-context://v1/thread/${remoteThreadCtxId}) ` +
                `and [Safari Browser](goat-context://v1/capability/${appRecord.contextId})`,
              context: {
                version: 1,
                records: [
                  {
                    version: 1,
                    kind: "thread",
                    contextId: remoteThreadCtxId,
                    label: "Fallback Thread",
                    environmentId: envId,
                    threadId: ThreadId.make("goat2-remote:cc-02:thr_remote_9"),
                    title: "   ",
                    host: "Mac Studio",
                  },
                  appRecord,
                ],
              },
            }),
          );
          return host.sent[0];
        }),
      ),
    );

    expect(result?.type).toBe("send_input");
    if (result?.type === "send_input") {
      expect(result.contextRecords).toEqual([
        {
          kind: "thread",
          mentionId: "ctx-remote-thread",
          threadId: "thr_remote_9",
          title: "Fallback Thread",
          machine: { nodeId: "cc-02", name: "Mac Studio" },
        },
        {
          kind: "app",
          mentionId: appRecord.contextId,
          appBundleId: "com.apple.Safari",
          name: "Safari Browser",
        },
      ]);
      expect(result.text).toContain("[Thread: Fallback Thread](thread:Mac%20Studio:thr_remote_9)");
      expect(result.text).toContain("[@Safari Browser](app:com.apple.Safari)");
    }
  });
});

describe("remote thread commands at the wire (REMOTE_THREAD_OPS)", () => {
  it("gates owner merge and memory receipts and refuses a foreign merge target", async () => {
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      const source = tid("goat2-remote:peer-1:fork");
      const merge = { type: "thread.merge_back", commandId: cid("merge"), createdBy: "user", creationSource: "mobile", sourceThreadId: source,
        targetThreadId: tid("goat2-remote:peer-1:origin"), sourcePoint: { type: "latest_stable" } } as const;
      const receipt = { type: "memory_turn_receipt", threadId: source, turnId: "turn" } as const;
      const outdated = yield* Effect.flip(dispatchGoat2Command(wire, merge));
      const readDenied = yield* Effect.flip(wire.command(receipt));
      const previous = host.sent.filter(f => f.type === "merge_back" || f.type === "memory_turn_receipt");
      host.push({ type: "host_status", remoteMergeAndReceipts: true });
      const wrong = yield* Effect.flip(dispatchGoat2Command(wire, { ...merge, targetThreadId: tid("goat2-remote:peer-2:origin") }));
      yield* dispatchGoat2Command(wire, merge);
      yield* wire.command(receipt);
      return { outdated, readDenied, wrong, previous, sent: host.sent.filter(f => f.type === "merge_back" || f.type === "memory_turn_receipt") };
    })));
    expect(String(result.outdated)).toContain("Update GOAT 2");
    expect(result.readDenied).toMatchObject({ reason: "remote_unsupported" });
    expect(String(result.wrong)).toContain("same machine");
    expect(result.previous).toEqual([]);
    expect(result.sent).toMatchObject([
      { type: "merge_back", threadId: "fork", targetThreadId: "origin", machine: { nodeId: "peer-1" } },
      { type: "memory_turn_receipt", threadId: "fork", turnId: "turn", machine: { nodeId: "peer-1" } },
    ]);
  });

  it("gates remote worktree removal and preserves identity and flags", async () => {
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      const frame = { type: "remove_worktree", threadId: "goat2-remote:peer-1:thread-1", force: true, deleteBranch: true, deleteUnsavedBranch: false } as const;
      const refused = yield* Effect.flip(wire.command(frame));
      const before = host.sent.filter(f => f.type === "remove_worktree");
      host.push({ type: "host_status", remoteRemoveWorktree: true });
      yield* wire.command(frame);
      yield* wire.command({ type: "remove_worktree", path: "/local/worktree", force: false });
      return { refused, before, sent: host.sent.filter(f => f.type === "remove_worktree"), flag: wire.remoteRemoveWorktree() };
    })));
    expect(result.refused).toMatchObject({ reason: "remote_unsupported", message: expect.stringContaining("Update GOAT 2") });
    expect(result.before).toEqual([]);
    expect(result.flag).toBe(true);
    expect(result.sent).toMatchObject([
      { type: "remove_worktree", threadId: "thread-1", machine: { nodeId: "peer-1" }, force: true, deleteBranch: true, deleteUnsavedBranch: false },
      { type: "remove_worktree", path: "/local/worktree", force: false },
    ]);
    expect(result.sent[0]).not.toHaveProperty("path");
    expect(result.sent[1]).not.toHaveProperty("machine");
  });
  it("gates all remote workspace frames on host status and forwards them without the panel capability", async () => {
    const remoteId = "goat2-remote:peer-1:thread-1";
    const frames = [
      { type: "get_thread_workspace_status", threadId: remoteId },
      { type: "restore_thread_workspace", threadId: remoteId, mode: "restore" },
      { type: "change_thread_workspace", threadId: remoteId, workspaceStrategy: { type: "root" } },
      { type: "handoff_worktree", threadId: remoteId, branch: "topic" },
    ] as const;
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      const refused = [];
      for (const body of frames) refused.push(yield* Effect.flip(wire.command(body)));
      const before = host.sent.filter(f => frames.some(body => body.type === f.type));
      host.push({ type: "host_status", remoteThreadWorkspace: true, remotePanels: false });
      for (const body of frames) yield* wire.command(body);
      return { refused, before, sent: host.sent, flag: wire.remoteThreadWorkspace() };
    })));
    expect(result.before).toEqual([]);
    for (const error of result.refused) expect(error).toMatchObject({ reason: "remote_unsupported", message: expect.stringContaining("peer-1") });
    expect(result.flag).toBe(true);
    for (const body of frames) expect(result.sent.find(f => f.type === body.type)).toMatchObject({ type: body.type, threadId: "thread-1", machine: { nodeId: "peer-1" } });
  });

  it("dispatches a guarded remote workspace change only with workspace forwarding", async () => {
    const remoteId = ThreadId.make("goat2-remote:peer-1:thread-1");
    const input = { type: "thread.metadata.update", commandId: cid("move"), threadId: remoteId, branch: "topic", worktreePath: "/remote/topic", expectedWorktreePath: null, expectedBranch: "main" } as Parameters<typeof dispatchGoat2Command>[1];
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      const refused = yield* Effect.flip(dispatchGoat2Command(wire, input));
      const before = host.sent.filter(f => f.type === "change_thread_workspace");
      host.push({ type: "host_status", remoteThreadWorkspace: true, remotePanels: false });
      yield* dispatchGoat2Command(wire, input);
      yield* handoffGoat2Worktree(wire, { threadId: remoteId, branch: "handoff" });
      return { refused, before, sent: host.sent };
    })));
    expect(result.before).toEqual([]);
    expect((result.refused as OrchestrationV2DispatchCommandError).message).toContain("peer-1");
    expect(result.sent.find(f => f.type === "change_thread_workspace")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" }, workspaceStrategy: { type: "existing_worktree", worktreePath: "/remote/topic", branch: "topic" }, expectedWorktreePath: null, expectedBranch: "main" });
    expect(result.sent.find(f => f.type === "handoff_worktree")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" }, branch: "handoff" });
  });
  it("forwards PR read frames to the owning machine", async () => {
    const sent = await run(scoped((host, wire) => Effect.gen(function* () {
      for (const type of ["pull_request_timeline", "pull_request_diff", "pull_request_diff_file_contents", "pull_request_linked_threads"]) {
        const extra = type === "pull_request_diff_file_contents" ? { changeType: "change", oldPath: "a", newPath: "a" } : {};
        yield* wire.command({ type, cwd: "/repo", threadId: "goat2-remote:peer-1:thread-1", pullRequest: { host: "github.com", repository: "a/b", number: 1 }, ...extra } as Parameters<typeof wire.command>[0]);
      }
      return host.sent;
    })));
    for (const type of ["pull_request_timeline", "pull_request_diff", "pull_request_diff_file_contents", "pull_request_linked_threads"]) {
      expect(sent.find((frame) => frame.type === type)).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" } });
    }
  });
  it("sends a forwarded frame with the thread's own id and machine, whatever method built it", async () => {
    const remoteId = "goat2-remote:peer-1:thread-1";
    const sent = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remotePanels: true });
      yield* wire.command({ type: "terminal_list", threadId: remoteId } as Parameters<typeof wire.command>[0]);
      return host.sent;
    })));
    expect(sent.find((f) => f.type === "terminal_list")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" } });
  });

  it("refuses a secret answer for a remote thread before it reaches the paired host", async () => {
    const remoteId = "goat2-remote:peer-1:thread-1";
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      const refused = yield* Effect.flip(wire.command({ type: "answer_secret_request", threadId: remoteId, requestId: "req-1" } as unknown as Parameters<typeof wire.command>[0]));
      return { sent: host.sent, refused };
    })));
    expect(result.sent.some((f) => f.type === "answer_secret_request")).toBe(false);
    expect(result.refused).toMatchObject({ reason: "remote_unsupported", message: "Answering a secret request of a thread on peer-1 isn't available from here yet." });
  });
});


describe("remote thread commands forwarded by a host with remoteThreadCommands", () => {
  it("settles a remote thread on its machine only when the paired host forwards thread commands", async () => {
    const remoteId = ThreadId.make("goat2-remote:peer-1:thread-1");
    const settle = { type: "thread.settle", commandId: cid("settle-remote"), threadId: remoteId } as Parameters<typeof dispatchGoat2Command>[1];
    const older = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", subId: "sub-hs" });
      const err = yield* Effect.flip(dispatchGoat2Command(wire, settle));
      return { err, sent: host.sent };
    })));
    expect(older.sent.some((f) => f.type === "settle_thread")).toBe(false);
    expect((older.err as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");
    const forwarding = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", subId: "sub-hs", remoteThreadCommands: true });
      yield* dispatchGoat2Command(wire, settle);
      return host.sent;
    })));
    expect(forwarding.find((f) => f.type === "settle_thread")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" } });
  });
});


describe("remote rename through a host with remoteThreadCommands", () => {
  it("renames a remote thread on its machine, and refuses a rename that also moves its worktree", async () => {
    const remoteId = ThreadId.make("goat2-remote:peer-1:thread-1");
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", subId: "sub-hs", remoteThreadCommands: true });
      yield* dispatchGoat2Command(wire, { type: "thread.metadata.update", commandId: cid("rename-remote"), threadId: remoteId, title: "New name" } as Parameters<typeof dispatchGoat2Command>[1]);
      const mixed = yield* Effect.flip(dispatchGoat2Command(wire, { type: "thread.metadata.update", commandId: cid("rename-move"), threadId: remoteId, title: "x", branch: "main" } as Parameters<typeof dispatchGoat2Command>[1]));
      return { sent: host.sent, mixed };
    })));
    expect(result.sent.filter((f) => f.type === "rename_thread")).toEqual([expect.objectContaining({ threadId: "thread-1", machine: expect.objectContaining({ nodeId: "peer-1" }), title: "New name" })]);
    expect(result.sent.some((f) => f.type === "change_thread_workspace")).toBe(false);
    expect((result.mixed as OrchestrationV2DispatchCommandError).detail).toBe("unsupported");
  });
});

describe("remote ops behind remoteSideChatFork, remoteMoreThreadCommands and remoteComputerUse", () => {
  const remoteId = "goat2-remote:peer-1:thread-1";
  // Each op names the host status flag that turns it on (REMOTE_THREAD_OPS since, shared with web).
  const ops = [
    { flag: "remoteSideChatFork", body: { type: "fork_thread", threadId: remoteId } },
    { flag: "remoteMoreThreadCommands", body: { type: "stop_held_turn", threadId: remoteId, nativeTurnId: "turn-1" } },
    { flag: "remoteMoreThreadCommands", body: { type: "goal_control", threadId: remoteId, action: "pause" } },
    { flag: "remoteMoreThreadCommands", body: { type: "reorder_pinned_thread", threadId: remoteId, orderKey: "a0" } },
    { flag: "remoteComputerUse", body: { type: "list_computer_use_apps", threadId: remoteId } },
    { flag: "remoteComputerUse", body: { type: "revoke_computer_use_app", threadId: remoteId, app: "com.apple.Safari" } },
    { flag: "remoteMergeAndReceipts", body: { type: "merge_back", threadId: remoteId, targetThreadId: "goat2-remote:peer-1:origin-1" } },
    { flag: "remoteRemoveWorktree", body: { type: "remove_worktree", threadId: remoteId } },
    { flag: "remoteMemory", body: { type: "memory_search", threadId: remoteId, query: "term" } },
    { flag: "remoteArtifacts", body: { type: "artifact_list", threadId: remoteId } },
    { flag: "remoteWorktreeScripts", body: { type: "approve_worktree_script", threadId: remoteId, expectedRunId: "run", expectedDigest: "ab" } },
  ] as const;
  const allFlags = { remoteSideChatFork: true, remoteMoreThreadCommands: true, remoteComputerUse: true, remoteMergeAndReceipts: true, remoteRemoveWorktree: true, remoteMemory: true, remoteArtifacts: true, remoteWorktreeScripts: true };

  it("keeps every remote capability flag from host_status and drops it when a later status omits it", async () => {
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      const before = [wire.remoteSideChatFork(), wire.remoteMoreThreadCommands(), wire.remoteComputerUse()];
      host.push({ type: "host_status", ...allFlags });
      const on = [wire.remoteSideChatFork(), wire.remoteMoreThreadCommands(), wire.remoteComputerUse()];
      host.push({ type: "host_status" });
      const off = [wire.remoteSideChatFork(), wire.remoteMoreThreadCommands(), wire.remoteComputerUse()];
      return { before, on, off };
    })));
    expect(result.before).toEqual([null, null, null]);
    expect(result.on).toEqual([true, true, true]);
    expect(result.off).toEqual([false, false, false]);
  });

  it("refuses each op on a host that omits its flag and forwards it to the thread's machine once the flag is set", async () => {
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      const refused = [];
      for (const op of ops) refused.push(yield* Effect.flip(wire.command(op.body as unknown as Parameters<typeof wire.command>[0])));
      const before = host.sent.filter((f) => ops.some((op) => op.body.type === f.type));
      host.push({ type: "host_status", ...allFlags });
      for (const op of ops) yield* wire.command(op.body as unknown as Parameters<typeof wire.command>[0]);
      return { refused, before, sent: host.sent };
    })));
    expect(result.before).toEqual([]);
    for (const error of result.refused) expect(error).toMatchObject({ reason: "remote_unsupported", message: expect.stringContaining("peer-1") });
    for (const op of ops) {
      expect(result.sent.find((f) => f.type === op.body.type)).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" } });
    }
  });

  it("forwards only the op whose own flag is set", async () => {
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remoteComputerUse: true });
      yield* wire.command({ type: "list_computer_use_apps", threadId: remoteId } as Parameters<typeof wire.command>[0]);
      const fork = yield* Effect.flip(wire.command({ type: "fork_thread", threadId: remoteId } as Parameters<typeof wire.command>[0]));
      return { fork, sent: host.sent.map((f) => f.type) };
    })));
    expect(result.sent).toContain("list_computer_use_apps");
    expect(result.sent).not.toContain("fork_thread");
    expect(result.fork).toMatchObject({ reason: "remote_unsupported", message: "Forking a thread on peer-1 isn't available from here yet." });
  });

  it("dispatches a remote pinned reorder only through a host with remoteMoreThreadCommands", async () => {
    const reorder = { type: "thread.pin.reorder", commandId: cid("reorder-remote"), threadId: ThreadId.make(remoteId), orderKey: "a1" } as Parameters<typeof dispatchGoat2Command>[1];
    const older = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remoteThreadCommands: true });
      const err = yield* Effect.flip(dispatchGoat2Command(wire, reorder));
      return { err, sent: host.sent };
    })));
    expect(older.sent.some((f) => f.type === "reorder_pinned_thread")).toBe(false);
    expect((older.err as OrchestrationV2DispatchCommandError).message).toBe("Reordering pinned a thread on peer-1 isn't available from here yet.");
    const newer = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remoteThreadCommands: true, remoteMoreThreadCommands: true });
      yield* dispatchGoat2Command(wire, reorder);
      return host.sent;
    })));
    expect(newer.find((f) => f.type === "reorder_pinned_thread")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" }, orderKey: "a1" });
  });

  it("stops a held turn and controls a goal on the thread's machine, and refuses both on an older host", async () => {
    const older = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remoteThreadCommands: true });
      const stop = yield* Effect.flip(stopGoat2HeldTurn(wire, { threadId: ThreadId.make(remoteId), nativeTurnId: "turn-1" } as Parameters<typeof stopGoat2HeldTurn>[1]));
      const goal = yield* Effect.flip(controlGoat2Goal(wire, { threadId: remoteId, action: "pause" }));
      return { stop, goal, sent: host.sent.map((f) => f.type) };
    })));
    expect(older.sent).not.toContain("stop_held_turn");
    expect(older.sent).not.toContain("goal_control");
    expect(older.stop).toMatchObject({ detail: "Stopping a held Codex turn of a thread on peer-1 isn't available from here yet." });
    expect(older.goal.message).toBe("Controlling the goal of a thread on peer-1 isn't available from here yet.");
    const newer = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status", remoteMoreThreadCommands: true });
      yield* stopGoat2HeldTurn(wire, { threadId: ThreadId.make(remoteId), nativeTurnId: "turn-1" } as Parameters<typeof stopGoat2HeldTurn>[1]);
      yield* controlGoat2Goal(wire, { threadId: remoteId, action: "pause" });
      return host.sent;
    })));
    expect(newer.find((f) => f.type === "stop_held_turn")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" }, nativeTurnId: "turn-1" });
    expect(newer.find((f) => f.type === "goal_control")).toMatchObject({ threadId: "thread-1", machine: { nodeId: "peer-1" }, action: "pause" });
  });

  it("forks a remote thread on its machine and answers the fork's machine-scoped id", async () => {
    const forkHost = makeHostDouble({ command: (frame) => frame.type === "fork_thread" ? { type: "command_result", ok: true, value: { threadId: "fork-9" } } : { type: "command_result", ok: true } });
    const input: OrchestrationV2ThreadForkInput = {
      commandId: cid("fork-remote"),
      sourceThreadId: tid(remoteId),
      targetThreadId: tid("placeholder"),
      sourcePoint: { type: "latest_stable" },
      workspace: { type: "current" },
    };
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      const refused = yield* Effect.flip(forkGoat2Thread(wire, input));
      host.push({ type: "host_status", remoteSideChatFork: true });
      const forked = yield* forkGoat2Thread(wire, input);
      return { refused, forked, sent: host.sent.filter((f) => f.type === "fork_thread") };
    }), forkHost));
    expect(result.refused).toMatchObject({ reason: "unsupported", message: "Forking a thread on peer-1 isn't available from here yet." });
    expect(result.sent).toEqual([expect.objectContaining({ threadId: "thread-1", machine: expect.objectContaining({ nodeId: "peer-1" }) })]);
    expect(result.forked.targetThreadId).toBe("goat2-remote:peer-1:fork-9");
  });

  it("creates a remote side chat only with remoteSideChatFork, sending only allowlisted fields and returning a machine-scoped threadId", async () => {
    const sideHost = makeHostDouble({
      command: (frame) =>
        frame.type === "start_thread"
          ? { type: "command_result", ok: true, value: { threadId: "side-7" } }
          : { type: "command_result", ok: true },
    });
    const baseCreate = {
      type: "thread.create" as const,
      commandId: cid("create-remote-side"),
      createdBy: "user" as const,
      creationSource: "mobile" as const,
      threadId: tid("client-placeholder"),
      projectId: ProjectId.make("goat2-folder:remote:peer-1:/repo"),
      title: "Side chat: Remote task",
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      runtimeMode: "full-access" as const,
      interactionMode: "default" as const,
      branch: "main",
      worktreePath: "/repo",
      sideChatOf: tid(remoteId),
    };
    const result = await run(scoped((host, wire) => Effect.gen(function* () {
      yield* wire.hello;
      host.push({ type: "host_status" });
      const refused = yield* Effect.flip(dispatchGoat2Command(wire, baseCreate));
      host.push({ type: "host_status", remoteSideChatFork: true });
      const withInitial = yield* Effect.flip(dispatchGoat2Command(wire, {
        ...baseCreate,
        commandId: cid("create-remote-side-initial"),
        initialMessage: { messageId: MessageId.make("m-1"), text: "hello", attachments: [] },
      }));
      const withPlan = yield* Effect.flip(dispatchGoat2Command(wire, {
        ...baseCreate,
        commandId: cid("create-remote-side-plan"),
        interactionMode: "plan",
      }));
      const created = yield* dispatchGoat2Command(wire, baseCreate);
      return {
        refused,
        withInitial,
        withPlan,
        created,
        sent: host.sent.filter((f) => f.type === "start_thread"),
      };
    }), sideHost));
    expect(result.refused).toMatchObject({ detail: "unsupported" });
    expect(result.withInitial).toMatchObject({ detail: "unsupported" });
    expect(result.withPlan).toMatchObject({ detail: "unsupported" });
    expect(result.created.threadId).toBe("goat2-remote:peer-1:side-7");
    expect(result.sent).toHaveLength(1);
    const frame = result.sent[0] as Record<string, unknown>;
    expect(frame).toMatchObject({
      type: "start_thread",
      kind: "user",
      title: "Side chat: Remote task",
      sideChatOf: "thread-1",
      machine: { nodeId: "peer-1" },
    });
    expect(Object.keys(frame).sort()).toEqual([
      "clientRequestId",
      "kind",
      "machine",
      "reqId",
      "sideChatOf",
      "title",
      "type",
    ]);
  });
});

describe("folder project launch targets", () => {
  it.each([
    ["local No project", "goat2-folder:~", false, undefined],
    ["remote No project", "goat2-folder:~", true, undefined],
    ["remote folder", "goat2-folder:/srv/work", true, "/srv/work"],
    ["Windows folder", "goat2-folder:C:\\Users\\me\\proj", false, "C:\\Users\\me\\proj"],
  ])("maps %s", async (_name, projectId, remote, cwd) => {
    const host = makeHostDouble({ command: () => ({ type: "command_result", ok: true, value: { threadId: "created" } }) });
    const sent = await run(scoped((h, wire) => Effect.map(launchGoat2Thread(wire, {
      commandId: cid("folder-launch"), projectId: ProjectId.make(projectId),
      ...(remote ? { threadId: tid("goat2-remote:node:thread") } : {}),
      title: "New thread", modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5" },
      runtimeMode: "full-access", interactionMode: "default", workspaceStrategy: { type: "root" },
    }), () => h.sent), host));
    expect(sent[0]).not.toHaveProperty("projectId");
    if (cwd === undefined) expect(sent[0]).not.toHaveProperty("cwd");
    else expect(sent[0]).toHaveProperty("cwd", cwd);
    if (remote) expect(sent[0]).toMatchObject({ machine: { nodeId: "node" } });
  });
});
