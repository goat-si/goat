import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";
import * as Effect from "effect/Effect";
import * as Deferred from "effect/Deferred";
import * as Queue from "effect/Queue";
import { RpcGroup, RpcSerialization, RpcServer } from "effect/rpc";
import { ChannelChildWork } from "./channelChildWork.ts";
import {
  BotRemoteWork,
  CHANNEL_BOT_ROW_PULL_REQUESTS,
  ChannelListBotThreadsInput,
  ChannelListBotThreadsResult,
} from "./channelGateway.ts";
import { BotId } from "./botProfile.ts";
import {
  EnvironmentId,
  IsoDateTime,
  NonNegativeInt,
  PositiveInt,
  ThreadId,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { ChannelTaskId } from "./channelCommon.ts";
import { ChannelTaskStatus } from "./channelLedger.ts";
import { ChannelRpcs } from "./channelRpc.ts";

const decodeRows = Schema.decodeUnknownSync(ChannelListBotThreadsResult);
const encodeRows = Schema.encodeSync(ChannelListBotThreadsResult);
const decodeChild = Schema.decodeUnknownSync(ChannelChildWork);
const encodeChild = Schema.encodeSync(ChannelChildWork);
const at = "2026-11-04T10:00:00.000Z";
const pullRequests = [
  { repository: "goat-si/goat", number: 42, state: "merged", watching: false },
];
const taskRow = {
  kind: "task",
  task: { taskId: "task-1", title: "Review", status: "completed", updatedAt: at },
  view: { taskId: "task-1", pinnedAt: null, doneAt: null, readThrough: null },
  lastActivityAt: at,
  unread: false,
  mainMessagesSinceQuiet: 0,
};
const ShippedTaskRow = Schema.Struct({
  kind: Schema.Literal("task"),
  view: Schema.Struct({
    taskId: ChannelTaskId,
    pinnedAt: Schema.NullOr(IsoDateTime),
    doneAt: Schema.NullOr(IsoDateTime),
    readThrough: Schema.NullOr(IsoDateTime),
  }),
  lastActivityAt: IsoDateTime,
  unread: Schema.Boolean,
  mainMessagesSinceQuiet: NonNegativeInt,
  worker: Schema.optional(Schema.Struct({ environmentId: EnvironmentId, threadId: ThreadId })),
  task: Schema.Struct({
    taskId: ChannelTaskId,
    title: TrimmedNonEmptyString,
    status: ChannelTaskStatus,
    updatedAt: IsoDateTime,
    completedAt: Schema.optional(IsoDateTime),
    generation: Schema.optional(PositiveInt),
  }),
});
const remote = {
  childWorkId: "child",
  taskId: "task-1",
  callerThreadId: "caller",
  host: "box",
  state: "bound",
  lastActivityAt: at,
};

describe("bot thread RPC security and wire compatibility", () => {
  it.effect("rejects a NUL query at the RPC boundary the same way as an invalid limit", () =>
    Effect.gen(function* () {
      const rpc = ChannelRpcs.requests.get("channel.searchBotTasks") as
        | Extract<RpcGroup.Rpcs<typeof ChannelRpcs>, { readonly _tag: "channel.searchBotTasks" }>
        | undefined;
      if (rpc === undefined) throw new Error("missing search RPC");
      const group = RpcGroup.make(rpc);
      const disconnects = yield* Queue.unbounded<number>();
      const replies = yield* Queue.unbounded<unknown>();
      const ready = yield* Deferred.make<Parameters<RpcServer.Protocol["Service"]["run"]>[0]>();
      let handled = 0;
      const protocol = RpcServer.Protocol.of({
        run: (receive) => Deferred.succeed(ready, receive).pipe(Effect.andThen(Effect.never)),
        disconnects,
        send: (_client, response) => Queue.offer(replies, response).pipe(Effect.asVoid),
        end: () => Effect.void,
        clientIds: Effect.succeed(new Set()),
        initialMessage: Effect.succeedNone,
        supportsAck: false,
        supportsTransferables: false,
        supportsSpanPropagation: false,
        supportsNotifications: false,
        codecFor: RpcSerialization.json.codecFor,
      });
      yield* RpcServer.make(group).pipe(
        Effect.provideService(RpcServer.Protocol, protocol),
        Effect.provide(
          group.toLayerHandler("channel.searchBotTasks", () =>
            Effect.sync(() => {
              handled++;
              return { tasks: [] };
            }),
          ),
        ),
        Effect.forkScoped,
      );
      const receive = yield* Deferred.await(ready);
      const send = (id: string, payload: unknown) =>
        receive(0, { _tag: "Request", id, tag: "channel.searchBotTasks", payload, headers: [] });
      yield* send("1", { botId: "main", query: "abc\0zzz" });
      const nul = yield* Queue.take(replies);
      yield* send("2", { botId: "main", query: "abc", limit: 51 });
      const limit = yield* Queue.take(replies);
      expect(handled).toBe(0);
      expect(nul).toMatchObject({ _tag: "Exit", exit: { _tag: "Failure" } });
      expect(limit).toMatchObject({ _tag: "Exit", exit: { _tag: "Failure" } });
      expect((nul as { exit: { cause: { _tag: string } } }).exit.cause._tag).toBe(
        (limit as { exit: { cause: { _tag: string } } }).exit.cause._tag,
      );
    }),
  );

  it("bounds history cursors and PR summaries while remaining compatible with older clients", () => {
    const decodeInput = Schema.decodeUnknownSync(ChannelListBotThreadsInput);
    expect(
      decodeInput({ history: { cursor: "v1." + "a".repeat(509) } }).history?.cursor,
    ).toHaveLength(512);
    expect(() => decodeInput({ history: { cursor: "v1." + "a".repeat(510) } })).toThrow();
    const decodeOlderInput = Schema.decodeUnknownSync(
      Schema.Struct({ botId: Schema.optionalKey(BotId) }),
    );
    expect(decodeOlderInput({ botId: "helper", history: { cursor: "v1.x" } })).toEqual({
      botId: "helper",
    });

    const decodeRemote = Schema.decodeUnknownSync(BotRemoteWork);
    expect(() =>
      decodeRemote({
        ...remote,
        pullRequests: Array.from(
          { length: CHANNEL_BOT_ROW_PULL_REQUESTS + 1 },
          () => pullRequests[0],
        ),
      }),
    ).toThrow();

    const shippedList = Schema.Struct({
      rows: Schema.Array(ShippedTaskRow),
      mainMessageCount: NonNegativeInt,
    });
    const newResult = decodeRows({
      rows: [{ ...taskRow, pullRequests, pullRequestsOmitted: 2, task: { ...taskRow.task, doneMeans: "Reviewed" } }],
      snoozed: [
        {
          ...taskRow,
          task: { ...taskRow.task, taskId: "snoozed-task" },
          view: { ...taskRow.view, taskId: "snoozed-task", snoozedUntil: at },
        },
      ],
      remoteWork: [remote],
      mainMessageCount: 5,
      readAt: "2026-11-04T09:00:00.000Z",
    });
    expect(Schema.decodeUnknownSync(shippedList)(encodeRows(newResult))).toEqual({
      rows: [taskRow],
      mainMessageCount: 5,
    });
  });

  it("reads legacy child work records without remote identity and round-trips bound ones", () => {
    const stored = {
      childWorkId: "cw-1",
      ownerId: "owner",
      taskId: "task-1",
      generation: 1,
      surface: "ssh_thread_launch",
      callerThreadId: "channel-worker:task-1",
      requestKey: "key",
      promptDigest: "digest",
      state: "bound",
      destination: { correlationId: "cw-corr", host: "box" },
      createdAt: at,
      updatedAt: at,
    };
    expect(decodeChild(stored).destination).toEqual({ correlationId: "cw-corr", host: "box" });
    const bound = {
      ...stored,
      destination: {
        ...stored.destination,
        threadId: "thread-1",
        environmentId: "env-box",
        workKind: "chore",
      },
    };
    expect(encodeChild(decodeChild(bound))).toEqual(bound);
  });
});
