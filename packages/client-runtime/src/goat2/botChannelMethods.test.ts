import { expect, it } from "@effect/vitest";
import { vi } from "vite-plus/test";
import {
  AuthOrchestrationOperateScope,
  CHANNEL_GATEWAY_WS_METHODS,
  ChannelIngestResult,
  ChannelListBotThreadsResult,
  ChannelListTasksResult,
  EnvironmentId,
  ThreadId,
  sessionGrantsScope,
  type ChannelIngestInput,
} from "@goat2/contracts";
import type { BotProfile as Goat2BotProfile, ThreadCard } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { createGoatBotSendQueue } from "../goatBot/sendQueue.ts";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { listGoat2BotThreads } from "./botChannelMethods.ts";
import { isGoat2PhoneLocalOnlyRpcMethod } from "./phonePolicy.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { createGoat2ShellCursorStore, subscribeGoat2Shell } from "./shellMethod.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const target = new Goat2PenConnectionTarget({
  environmentId: EnvironmentId.make("machine"),
  label: "Machine",
  connectionId: "pen",
  nodeId: "node",
  noisePub: "key",
  relays: [],
  phoneKeyRef: "ref",
});
const prepared = {
  environmentId: target.environmentId,
  label: target.label,
  target,
  httpBaseUrl: "http://pen.invalid",
  socketUrl: "ws://pen.invalid/ws",
  httpAuthorization: null,
};

const MAIN: Goat2BotProfile = {
  botId: "main",
  name: "GOAT Bot",
  purpose: "Coordinate",
  face: { shape: "circle", color: "#2563EB", goat: true },
  role: "main",
  sessionThreadId: "t-bot-main",
  defaultModelSelection: { instanceId: "codex", model: "gpt-5" },
};
const OPS: Goat2BotProfile = {
  ...MAIN,
  botId: "bot-ops",
  name: "Ops",
  role: "member",
  face: { shape: "star", color: "#10B981", goat: false },
  sessionThreadId: "t-bot-ops",
  chatTabs: [{ threadId: "t-open" }, { threadId: "t-closed", closedAt: "2026-12-02T01:02:03.000Z" }],
};

it("routes open bot tabs and refuses closed tabs", async () => {
  const host = sendHost();
  const result = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
    const ingest = session.client[CHANNEL_GATEWAY_WS_METHODS.ingest];
    const open = yield* ingest(ingestInput("t-open", "tab-open"));
    const closed = yield* Effect.flip(ingest(ingestInput("t-closed", "tab-closed")));
    return { open, closed };
  })));
  expect(result.open.conversationId).toBe("t-open");
  expect(result.closed).toMatchObject({ reason: "not_found" });
  expect(host.sent.filter((frame) => frame.type === "send_input")).toEqual([
    expect.objectContaining({ threadId: "t-open", clientRequestId: "tab-open" }),
  ]);
  inputIds.delete("tab-open");
});

const card = (id: string, extra: Partial<ThreadCard> = {}): ThreadCard => ({
  id,
  kind: "standard",
  title: id,
  projectId: null,
  botId: null,
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  engineRef: null,
  status: "idle",
  needsYou: null,
  latestAnswerExcerpt: "",
  children: { running: 0, total: 0 },
  followUpMode: "queue",
  archivedAt: null,
  updatedAt: "2026-12-05T01:00:00.000Z",
  epoch: "ep-1",
  appliedSeq: 1,
  cardSeq: 3,
  ...extra,
});

const CARDS: ReadonlyArray<ThreadCard> = [
  card("t-bot-main", { kind: "bot", botId: "main" }),
  card("t-bot-ops", { kind: "bot", botId: "bot-ops" }),
  card("t-fix", {
    title: "Fix the build",
    parent: { threadId: "t-bot-main", byItemId: "i-1" },
    status: "running",
    activeRunId: "run-1",
    lastActivityAt: "2026-12-05T03:00:00.000Z",
    botWorkKind: "coding",
  }),
  card("t-report", {
    title: "Weekly report",
    parent: { threadId: "t-bot-ops", byItemId: "i-2" },
    latestRunOutcome: "completed",
    latestRunCompletedAt: "2026-12-05T02:00:00.000Z",
    lastActivityAt: "2026-12-05T02:00:00.000Z",
    botWorkKind: "general",
  }),
  card("t-old", { parent: { threadId: "t-bot-main", byItemId: "i-3" }, archivedAt: "2026-12-04T00:00:00.000Z" }),
  card("t-person", { title: "A person's thread" }),
  card("t-studio", {
    title: "Render on studio",
    machine: { nodeId: "studio", name: "Studio" },
    launchedBy: {
      kind: "launch",
      via: "delegate_task",
      threadId: "t-bot-main",
      environmentId: "node",
      environmentLabel: "Machine",
      threadTitle: "GOAT Bot",
    },
    status: "running",
    activeRunId: "run-9",
    lastActivityAt: "2026-12-05T04:00:00.000Z",
  }),
];

type HostCommand = NonNullable<NonNullable<Parameters<typeof makeHostDouble>[0]>["command"]>;
const NOT_FOUND = {
  type: "command_result",
  ok: false,
  error: { code: "not_found", reason: "thread_not_found", message: "no thread", retryable: false },
} as const;

const cardsHost = (cards: ReadonlyArray<ThreadCard>, command?: HostCommand) =>
  makeHostDouble({
    ...(command ? { command } : {}),
    subscriptions: {
      subscribe_cards: (frame) => [
        { type: "bot_changed", bot: MAIN },
        { type: "bot_changed", bot: OPS },
        ...cards
          .filter((c) => frame.includeRemote === true || c.machine === undefined)
          .map((c) => ({ type: "card_changed" as const, card: c })),
        { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 3 } },
      ],
      subscribe_projects: [{ type: "projects", projects: [] }],
      subscribe_inbox: [{ type: "inbox", items: [] }],
    },
  });

const ingestInput = (threadId: string, key: string, text = "hello"): ChannelIngestInput => ({
  kind: "goat",
  connectionId: "goat",
  conversationKey: threadId,
  externalMessageId: key,
  idempotencyKey: key,
  actor: {},
  replyAddress: { kind: "goat", environmentId: EnvironmentId.make("machine"), threadId: threadId as never },
  text,
  attachments: [],
  receivedAt: "2026-12-05T05:00:00.000Z",
  intent: "message",
});

const inputIds = new Map<string, string>();
const sendHost = () =>
  cardsHost(CARDS, (frame) => {
    if (frame.type !== "send_input") return { type: "command_result", ok: true };
    if (frame.threadId === "t-missing") return NOT_FOUND;
    const inputId = inputIds.get(frame.clientRequestId) ?? `in-${inputIds.size + 1}`;
    inputIds.set(frame.clientRequestId, inputId);
    return { type: "command_result", ok: true, value: { threadId: frame.threadId, inputId } };
  });

it("channel.ingest sends a GOAT Bot message as send_input on the bot's session thread", async () => {
  const host = sendHost();
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const ingest = session.client[CHANNEL_GATEWAY_WS_METHODS.ingest];
        const main = yield* ingest(ingestInput("t-bot-main", "client-1", "하이하이"));
        const member = yield* ingest({
          ...ingestInput("t-bot-ops", "client-2", "with a file"),
          attachments: [
            { type: "file", id: "att-1", name: "notes.txt", mimeType: "text/plain", sizeBytes: 12 },
          ],
        });
        const again = yield* ingest(ingestInput("t-bot-main", "client-1", "하이하이"));
        if (session.sessionState === undefined) throw new Error("the GOAT 2 session reports its scopes");
        const state = yield* session.sessionState;
        return { main, member, again, state };
      }),
    ),
  );
  const decode = Schema.decodeUnknownSync(ChannelIngestResult);
  expect(decode(result.main)).toMatchObject({ inputId: "in-1", state: "accepted", duplicate: false, taskIds: [] });
  expect(result.member.inputId).toBe("in-2");
  // A resend under the same idempotency key is the host's first receipt, not a second message.
  expect(result.again.inputId).toBe("in-1");
  const sends = host.sent.filter((frame) => frame.type === "send_input");
  expect(sends).toEqual([
    expect.objectContaining({ threadId: "t-bot-main", clientRequestId: "client-1", text: "하이하이", mode: "followup" }),
    expect.objectContaining({
      threadId: "t-bot-ops",
      clientRequestId: "client-2",
      attachments: [{ type: "file", id: "att-1", name: "notes.txt", mimeType: "text/plain", sizeBytes: 12 }],
    }),
    expect.objectContaining({ threadId: "t-bot-main", clientRequestId: "client-1" }),
  ]);
  // channel.ingest needs orchestration:operate, which the phone session grants.
  expect(sessionGrantsScope(result.state, AuthOrchestrationOperateScope)).toBe(true);
});

// A host that routes a message addressed to another bot the way goat2-host-core bot_target.rs does.
const routingHost = () =>
  cardsHost(CARDS, (frame) => {
    if (frame.type !== "send_input") return { type: "command_result", ok: true };
    const record = (frame.contextRecords ?? []).find((r) => r.kind === "bot");
    if (record !== undefined && record.kind === "bot" && record.botId === "ghost") {
      return {
        type: "command_result",
        ok: false,
        error: {
          code: "not_found",
          reason: "bot_target_unavailable",
          message: 'Bot "ghost" is not available. Reachable bots: GOAT Bot, Ops.',
          retryable: false,
        },
      };
    }
    const threadId = record !== undefined && record.kind === "bot" && record.botId === "bot-ops" ? "t-bot-ops" : frame.threadId;
    return { type: "command_result", ok: true, value: { threadId, inputId: `in-${frame.clientRequestId}` } };
  });

it("channel.ingest addresses a message to another bot with a bot record and answers with the chat it landed in", async () => {
  const host = routingHost();
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const ingest = session.client[CHANNEL_GATEWAY_WS_METHODS.ingest];
        const routed = yield* ingest({ ...ingestInput("t-bot-main", "to-ops", "요약해줘"), targetBotId: "bot-ops" as never });
        const plain = yield* ingest(ingestInput("t-bot-main", "plain"));
        const ghost = yield* Effect.flip(
          ingest({ ...ingestInput("t-bot-main", "to-ghost"), targetBotId: "ghost" as never }),
        );
        const withTask = yield* Effect.flip(
          ingest({ ...ingestInput("t-bot-main", "to-task"), targetBotId: "bot-ops" as never, taskId: "t-fix" as never }),
        );
        return { routed, plain, ghost, withTask };
      }),
    ),
  );
  expect(result.routed).toMatchObject({ inputId: "in-to-ops", conversationId: "t-bot-ops", bindingId: "goat2-bot:bot-ops" });
  expect(result.plain).toMatchObject({ conversationId: "t-bot-main", bindingId: "goat2-bot:main" });
  // An unavailable bot fails visibly with the host's words; it is never delivered to the current bot.
  expect(result.ghost).toMatchObject({
    reason: "not_found",
    deliverableProblem: 'Bot "ghost" is not available. Reachable bots: GOAT Bot, Ops.',
  });
  expect((result.withTask as { reason?: string }).reason).toBe("invalid_input");
  const sends = host.sent.filter((frame) => frame.type === "send_input");
  expect(sends).toEqual([
    expect.objectContaining({
      threadId: "t-bot-main",
      text: "요약해줘",
      contextRecords: [{ kind: "bot", mentionId: "bot-target", botId: "bot-ops", name: "Ops" }],
    }),
    expect.not.objectContaining({ contextRecords: expect.anything() }),
    expect.objectContaining({ contextRecords: [{ kind: "bot", mentionId: "bot-target", botId: "ghost" }] }),
  ]);
});

it("channel.ingest refuses a thread that is no bot, another machine and non-GOAT input without sending", async () => {
  const host = sendHost();
  const reasons = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const ingest = session.client[CHANNEL_GATEWAY_WS_METHODS.ingest];
        const notBot = yield* Effect.flip(ingest(ingestInput("t-person", "k-1")));
        const elsewhere = yield* Effect.flip(
          ingest({
            ...ingestInput("t-bot-main", "k-2"),
            replyAddress: { kind: "goat", environmentId: EnvironmentId.make("other"), threadId: "t-bot-main" as never },
          }),
        );
        const report = yield* Effect.flip(ingest({ ...ingestInput("t-bot-main", "k-3"), intent: "report" }));
        // GOAT 2 has no ledger tasks or questions: input tied to one would lose that context.
        const taskScoped = yield* Effect.flip(
          ingest({ ...ingestInput("t-bot-main", "k-4"), taskId: "t-fix" as never }),
        );
        const answer = yield* Effect.flip(
          ingest({
            ...ingestInput("t-bot-main", "k-5"),
            intent: "answer",
            taskId: "t-fix" as never,
            questionId: "q-1" as never,
          }),
        );
        return [notBot, elsewhere, report, taskScoped, answer].map(
          (error) => (error as { reason?: string }).reason,
        );
      }),
    ),
  );
  expect(reasons).toEqual(["not_found", "not_found", "invalid_input", "invalid_input", "invalid_input"]);
  expect(host.sent.filter((frame) => frame.type === "send_input")).toEqual([]);
});

it("hides what a GOAT 2 host does not serve on a paired phone: task views, snoozes and task-scoped input", () => {
  for (const method of [
    CHANNEL_GATEWAY_WS_METHODS.updateTaskView,
    CHANNEL_GATEWAY_WS_METHODS.snoozeBotTask,
    CHANNEL_GATEWAY_WS_METHODS.unsnoozeBotTask,
  ])
    expect(isGoat2PhoneLocalOnlyRpcMethod(method), method).toBe(true);
  const ingest = CHANNEL_GATEWAY_WS_METHODS.ingest;
  expect(isGoat2PhoneLocalOnlyRpcMethod(ingest)).toBe(false);
  expect(isGoat2PhoneLocalOnlyRpcMethod(ingest, ingestInput("t-bot-main", "k"))).toBe(false);
  expect(isGoat2PhoneLocalOnlyRpcMethod(ingest, { taskId: "t-fix" })).toBe(true);
  expect(isGoat2PhoneLocalOnlyRpcMethod(ingest, { ...ingestInput("t-bot-main", "k"), intent: "answer" })).toBe(true);
  expect(isGoat2PhoneLocalOnlyRpcMethod(CHANNEL_GATEWAY_WS_METHODS.listTasks)).toBe(false);
});

it("channel.listTasks fails rather than answering a partial list when the cards read is refused or never catches up", async () => {
  const partial = (refuse: boolean) =>
    makeHostDouble({
      subscriptions: {
        subscribe_cards: (frame) =>
          frame.includeRemote === true
            ? refuse
              ? [{ type: "error", code: "not_available", message: "cards refused" }]
              : CARDS.map((c) => ({ type: "card_changed" as const, card: c }))
            : [
                { type: "bot_changed", bot: MAIN },
                { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 3 } },
              ],
      },
    });
  const errors = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const reasons: Array<string | undefined> = [];
        for (const refuse of [true, false]) {
          const session = yield* makeGoat2RpcSession(prepared, partial(refuse).socket, { recordIdentity: false });
          const error = yield* Effect.flip(session.client[CHANNEL_GATEWAY_WS_METHODS.listTasks]({}));
          reasons.push((error as { reason?: string }).reason);
        }
        return reasons;
      }),
    ),
  );
  expect(errors).toEqual(["delivery_failed", "delivery_failed"]);
}, 15_000);

it("channel.ingest maps a host refusal onto the channel error", async () => {
  const bots = [{ ...MAIN, sessionThreadId: "t-missing" }];
  const host = makeHostDouble({
    command: () => NOT_FOUND,
    subscriptions: {
      subscribe_cards: [
        ...bots.map((bot) => ({ type: "bot_changed" as const, bot })),
        { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 1 } },
      ],
    },
  });
  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        return yield* Effect.flip(session.client[CHANNEL_GATEWAY_WS_METHODS.ingest](ingestInput("t-missing", "k-9")));
      }),
    ),
  );
  expect(error).toMatchObject({ _tag: "ChannelGatewayError", reason: "not_found" });
});

it("channel.ingest carries closed host refusal categories into the retry queue", async () => {
  for (const [reason, category] of [
    ["brain_fenced", "preparing"],
    ["provider_unavailable", "provider"],
    ["other_refusal", "rejected"],
  ] as const) {
    const host = cardsHost(CARDS, (frame) => frame.type === "send_input"
      ? { type: "command_result", ok: false, error: { code: "unavailable", reason, message: "private detail", retryable: true } }
      : { type: "command_result", ok: true });
    const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
      return yield* Effect.flip(session.client[CHANNEL_GATEWAY_WS_METHODS.ingest](ingestInput("t-bot-main", `k-${reason}`)));
    })));
    expect(error).toMatchObject({ reason: "delivery_failed", sendFailureCategory: category });
    const queue = createGoatBotSendQueue({
      send: async () => { throw error; }, canDispatch: () => true,
      onChange: () => {}, makeKey: () => "key",
    });
    queue.submit("hello", { environmentId: EnvironmentId.make("machine"), threadId: ThreadId.make("t-bot-main") });
    await vi.waitFor(() => expect(queue.pendingInputs()[0]).toMatchObject({ state: "failed", failureReason: category }));
    expect(JSON.stringify(queue.pendingInputs())).not.toContain("private detail");
    queue.dispose();
  }
});

it("distinguishes a disconnected Hub lookup from losing a send acknowledgement", async () => {
  const host = makeHostDouble({
    command: () => undefined,
    onSend: (frame, { drop }) => { if (frame.type === "list_bots") drop(1006, "private detail"); },
  });
  const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
    return yield* Effect.flip(session.client[CHANNEL_GATEWAY_WS_METHODS.ingest]({
      ...ingestInput("goat2-remote:hub:t-bot-main", "k-remote"),
      expectedPoolOwner: { nodeId: "hub", generation: "1", rosterRevision: "1", clusterId: "cluster" },
    }));
  })));
  expect(host.sent.some(frame => frame.type === "send_input")).toBe(false);
  expect(error).toMatchObject({ sendFailureCategory: "connection" });
});

it("channel.ingest maps a lost wire during send to an unconfirmed delivery", async () => {
  const host = makeHostDouble({
    onSend: (frame, { drop }) => { if (frame.type === "send_input") drop(1006, "private detail"); },
    subscriptions: { subscribe_cards: [
      { type: "bot_changed", bot: MAIN },
      { type: "cards_caught_up", cursor: { epoch: "ep-1", cardSeq: 1 } },
    ] },
  });
  const error = await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
    return yield* Effect.flip(session.client[CHANNEL_GATEWAY_WS_METHODS.ingest](ingestInput("t-bot-main", "k-lost")));
  })));
  expect(error).toMatchObject({ reason: "delivery_failed", deliveryOutcome: "unknown", sendFailureCategory: "unknown_delivery" });
});

it("channel.listTasks lists each bot's threads from the host's cards, filtered and paged", async () => {
  const host = cardsHost(CARDS);
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const list = session.client[CHANNEL_GATEWAY_WS_METHODS.listTasks];
        return {
          all: yield* list({}),
          main: yield* list({ botId: "main" as never }),
          running: yield* list({ status: ["received", "dispatching", "running", "waiting_input"] }),
          first: yield* list({ limit: 1 }),
          second: yield* list({ limit: 1, cursor: "1" }),
          config: yield* session.initialConfig,
        };
      }),
    ),
  );
  const decode = Schema.decodeUnknownSync(ChannelListTasksResult);
  expect(decode(result.all).tasks.map((task) => task.taskId)).toEqual([
    expect.stringContaining("t-studio"),
    "t-fix",
    "t-report",
  ]);
  expect(result.all.tasks[0]).toMatchObject({ title: "Render on studio", status: "running", host: "Studio" });
  expect(result.all.tasks[1]).toMatchObject({
    title: "Fix the build",
    status: "running",
    conversationId: "t-bot-main",
    worker: { environmentId: "machine", threadId: "t-fix" },
  });
  expect(result.all.tasks[2]).toMatchObject({
    status: "completed",
    conversationId: "t-bot-ops",
    completedAt: "2026-12-05T02:00:00.000Z",
  });
  expect(result.main.tasks.map((task) => task.title)).toEqual(["Render on studio", "Fix the build"]);
  expect(result.running.tasks.map((task) => task.status)).toEqual(["running", "running"]);
  expect(result.first.nextCursor).toBe("1");
  expect(result.second.tasks.map((task) => task.taskId)).toEqual(["t-fix"]);
  expect(result.config.environment.capabilities.goatBotTaskThreads).toBe(true);
});

it("channel.listTasks and channel.listBotThreads answer an empty list when the bot started nothing", async () => {
  const host = cardsHost([card("t-bot-main", { kind: "bot", botId: "main" }), card("t-person")]);
  const result = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        return {
          tasks: yield* session.client[CHANNEL_GATEWAY_WS_METHODS.listTasks]({ botId: "main" as never }),
          threads: yield* session.client[CHANNEL_GATEWAY_WS_METHODS.listBotThreads]({}),
        };
      }),
    ),
  );
  expect(result.tasks).toEqual({ tasks: [] });
  expect(result.threads).toEqual({ rows: [], mainMessageCount: 0 });
});

it("channel.listBotThreads reads a member's Home rows from the live shell's cards", async () => {
  const host = cardsHost(CARDS);
  const rows = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "node" });
        yield* wire.hello;
        const shell = yield* Queue.unbounded<unknown>();
        yield* subscribeGoat2Shell(wire, {}, { cursorStore: createGoat2ShellCursorStore(), cardUpdateBatchMs: 0 }).pipe(
          Stream.runForEach((item) => Queue.offer(shell, item)),
          Effect.forkScoped,
        );
        yield* Queue.take(shell);
        yield* Queue.take(shell);
        const before = host.sent.filter((frame) => frame.type === "subscribe_cards").length;
        const ops = yield* listGoat2BotThreads(wire, { botId: "bot-ops" as never });
        const main = yield* listGoat2BotThreads(wire, {});
        const after = host.sent.filter((frame) => frame.type === "subscribe_cards").length;
        return { ops, main, extraReads: after - before };
      }),
    ),
  );
  expect(Schema.decodeUnknownSync(ChannelListBotThreadsResult)(rows.ops).rows).toEqual([
    expect.objectContaining({
      kind: "task",
      task: expect.objectContaining({ taskId: "t-report", title: "Weekly report", status: "completed" }),
      view: { taskId: "t-report", pinnedAt: null, doneAt: null, readThrough: null },
    }),
    expect.objectContaining({ kind: "coding", taskId: "t-report", environmentId: "machine", threadId: "t-report", state: "completed" }),
  ]);
  // The host's botWorkKind: general work is a chore (GOAT 1's word), coding stays coding.
  expect(rows.ops.rows.find((row) => row.kind === "coding")).toMatchObject({ workKind: "chore" });
  expect(rows.main.rows.find((row) => row.kind === "coding")).toMatchObject({ workKind: "coding" });
  expect(rows.main.rows.filter((row) => row.kind === "task").map((row) => row.kind === "task" && row.task.title)).toEqual([
    "Fix the build",
  ]);
  // The live shell already holds the cards, so no extra cards read is made.
  expect(rows.extraReads).toBe(0);
});

it("channel.listBotThreads lists the work a bot's chat tab started (#4246)", async () => {
  const host = cardsHost([
    ...CARDS,
    card("t-open", { kind: "bot", botId: "bot-ops" }),
    card("t-tab-work", {
      title: "Tab work",
      parent: { threadId: "t-open", byItemId: "i-9" },
      lastActivityAt: "2026-12-05T05:00:00.000Z",
      botWorkKind: "general",
    }),
  ]);
  const ops = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "node" });
        yield* wire.hello;
        return yield* listGoat2BotThreads(wire, { botId: "bot-ops" as never });
      }),
    ),
  );
  const titles = Schema.decodeUnknownSync(ChannelListBotThreadsResult)(ops).rows.flatMap((row) =>
    row.kind === "task" ? [row.task.title] : [],
  );
  expect(titles).toEqual(["Tab work", "Weekly report"]);
});

it("channel.ingest preserves payload_too_large reason as non-retryable delivery_failed with deliverableProblem (#5823)", async () => {
  const host = cardsHost(CARDS, (frame) => {
    if (frame.type !== "send_input") return { type: "command_result", ok: true };
    return {
      type: "command_result",
      ok: false,
      error: {
        code: "invalid_request",
        reason: "payload_too_large",
        message: "message is larger than 64 KB",
        retryable: false,
      },
    };
  });
  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const ingest = session.client[CHANNEL_GATEWAY_WS_METHODS.ingest];
        return yield* Effect.flip(ingest(ingestInput("t-bot-main", "k-huge", "x".repeat(70_000))));
      }),
    ),
  );
  expect(error).toMatchObject({
    _tag: "ChannelGatewayError",
    reason: "delivery_failed",
    deliveryOutcome: "not_sent",
    deliverableProblem: "message is larger than 64 KB",
  });
});

it("channel.ingest also preserves resource_exhausted payload_too_large as delivery_failed with deliverableProblem (#5823)", async () => {
  const host = cardsHost(CARDS, (frame) => {
    if (frame.type !== "send_input") return { type: "command_result", ok: true };
    return {
      type: "command_result",
      ok: false,
      error: {
        code: "resource_exhausted",
        reason: "payload_too_large",
        message: "message is larger than 64 KB",
        retryable: false,
      },
    };
  });
  const error = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(prepared, host.socket, { recordIdentity: false });
        const ingest = session.client[CHANNEL_GATEWAY_WS_METHODS.ingest];
        return yield* Effect.flip(ingest(ingestInput("t-bot-main", "k-huge-2", "x".repeat(70_000))));
      }),
    ),
  );
  expect(error).toMatchObject({
    _tag: "ChannelGatewayError",
    reason: "delivery_failed",
    deliveryOutcome: "not_sent",
    deliverableProblem: "message is larger than 64 KB",
  });
});
