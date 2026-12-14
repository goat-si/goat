import { expect, it } from "vite-plus/test";
import { Effect, Schema, Stream } from "effect";
import { ChannelGetBotStatusInput, ChannelListBotsInput, EnvironmentId, ThreadId } from "@goat2/contracts";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { makeHostDouble } from "../../../../../packages/client-runtime/src/goat2/testing/hostDouble";
import { makeGoat2Wire } from "../../../../../packages/client-runtime/src/goat2/wire";
import { ingestGoat2BotMessage } from "../../../../../packages/client-runtime/src/goat2/botChannelMethods";
import { readGoat2ThreadPage, subscribeGoat2Thread } from "../../../../../packages/client-runtime/src/goat2/threadMethod";
import { emptyThreadState } from "../../../../../packages/client-runtime/src/goat2/threadProjection";
import { applyGoat2BotsSnapshot, getGoat2BotStatus, listGoat2Bots } from "../../../../../packages/client-runtime/src/goat2/botMethods";

it("carries the phone outbox fence all the way through channel.ingest to send_input", async () => {
  const host = makeHostDouble({
    command: () => ({
      type: "command_result",
      ok: true,
      value: { threadId: "t", inputId: "request" },
    }),
  });
  const expectedPoolOwner = {
    clusterId: "cluster",
    nodeId: "machine",
    generation: "9007199254740993",
    rosterRevision: "3",
  };
  const input = {
    ...goatBotIngestInput({
      bot: { environmentId: EnvironmentId.make("machine"), threadId: ThreadId.make("t") },
      text: "hello",
      clientMessageId: "request",
      receivedAt: "2026-12-14T00:00:00Z",
    }),
    expectedPoolOwner,
  };
  await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "machine" });
        yield* wire.hello;
        applyGoat2BotsSnapshot(wire, [
          {
            botId: "mapped",
            role: "main",
            name: "GOAT",
            purpose: "",
            sessionThreadId: "t",
            face: { shape: "circle", color: "gray", goat: true },
            defaultModelSelection: { instanceId: "codex", model: "test" },
          },
        ]);
        yield* ingestGoat2BotMessage(wire, input);
      }),
    ),
  );
  expect(host.sent.find((frame) => frame.type === "send_input")).toMatchObject({
    expectedPoolOwner,
    threadId: "t",
    clientRequestId: "request",
  });
});

const owner = { clusterId: "cluster", nodeId: "hub", generation: "9007199254740993", rosterRevision: "3" };
const machine = { nodeId: "hub", name: "hub" };
const main = {
  botId: "mapped", role: "main" as const, name: "Hub bot", purpose: "", sessionThreadId: "t",
  face: { shape: "circle", color: "gray", goat: true },
  defaultModelSelection: { instanceId: "codex", model: "test" },
};
const message = (threadId: string) => ({
  ...goatBotIngestInput({
    bot: { environmentId: EnvironmentId.make("machine"), threadId: ThreadId.make(threadId) },
    text: "hello", clientMessageId: "retry-key", receivedAt: "2026-12-14T00:00:00Z",
  }),
  expectedPoolOwner: owner,
});

it("lists, confirms, reads and sends on one secondary wire despite colliding local bots", async () => {
  let admissions = 0;
  const host = makeHostDouble({
    command: (frame) => {
      if (frame.type === "list_bots") return {
        type: "command_result", ok: true, value: { bots: [
          main, { ...main, botId: "member", role: "member", sessionThreadId: "m", chatTabs: [{ threadId: "tab" }] },
        ] },
      };
      admissions++;
      return { type: "command_result", ok: true, value: { threadId: "tab", inputId: "receipt" } };
    },
    subscriptions: {
      subscribe_thread: [
        { type: "thread_event", threadId: "t", machine, line: {
          type: "thread.created", kind: "bot", title: "Hub", projectId: null, botId: "mapped", parent: null,
          engine: { providerInstanceId: "codex", modelSelection: main.defaultModelSelection, runtimeMode: "full-access", cwd: "/" },
          followUpMode: "followup", v: 1, seq: 1, at: "2026-12-14T00:00:00Z",
        } },
        { type: "thread_caught_up", threadId: "t", machine, cursor: { epoch: "remote", seq: 1 } },
      ],
    },
    read: (frame) => frame.type === "read_page"
      ? { type: "page", reqId: frame.reqId, threadId: "t", machine, lines: [], hasMore: false }
      : undefined,
  });
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "machine" });
    applyGoat2BotsSnapshot(wire, [{ ...main, name: "Local bot" }]);
    const roster = yield* listGoat2Bots(wire, Schema.decodeUnknownSync(ChannelListBotsInput)({ expectedPoolOwner: owner }));
    expect(roster.bots).toMatchObject([
      { name: "Hub bot", environmentId: "machine", sessionThreadId: "goat2-remote:hub:t" },
      { botId: "member", sessionThreadId: "goat2-remote:hub:m", chatTabs: [{ threadId: "goat2-remote:hub:tab" }] },
    ]);
    const status = yield* getGoat2BotStatus(wire, Schema.decodeUnknownSync(ChannelGetBotStatusInput)({
      botId: main.botId, expectedPoolOwner: owner,
    }));
    const threadId = roster.bots[0]!.sessionThreadId;
    expect(status.bot).toMatchObject({ environmentId: "machine", threadId });
    const stream = yield* Stream.runCollect(Stream.take(subscribeGoat2Thread(wire, { threadId }), 2));
    expect(Array.from(stream)[0]).toMatchObject({ kind: "snapshot", projection: { thread: { id: threadId } } });
    yield* readGoat2ThreadPage(wire, emptyThreadState(threadId), { before: 2 });
    const input = message(roster.bots[1]!.chatTabs![0]!.threadId);
    for (let attempt = 0; attempt < 2; attempt++) {
      const receipt = yield* ingestGoat2BotMessage(wire, input);
      expect(receipt).toMatchObject({ inputId: "receipt", conversationId: "goat2-remote:hub:tab" });
    }
    expect((yield* listGoat2Bots(wire, {})).bots[0]?.name).toBe("Local bot");
  })));
  const lists = host.sent.filter((frame) => frame.type === "list_bots");
  expect(lists.length).toBeGreaterThan(0);
  for (const frame of lists) expect(frame.machine).toMatchObject({ nodeId: "hub" });
  for (const type of ["subscribe_thread", "read_page"]) {
    expect(host.sent.find((frame) => frame.type === type)).toMatchObject({ machine, threadId: "t" });
  }
  const sends = host.sent.filter((frame) => frame.type === "send_input");
  expect(sends).toHaveLength(2);
  for (const frame of sends) expect(frame).toMatchObject({
    machine, threadId: "tab", expectedPoolOwner: owner, clientRequestId: "retry-key",
  });
  expect(admissions).toBe(1);
});

it("never uses a local profile on denied Hub reads or sends to an unfenced or conflicting machine", async () => {
  const host = makeHostDouble({
    command: () => ({ type: "command_result", ok: false, error: {
      code: "permission_denied", reason: "not_allowed", message: "Denied", retryable: false,
    } }),
  });
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const wire = yield* makeGoat2Wire(host.socket, { hostNodeId: "machine" });
    applyGoat2BotsSnapshot(wire, [main]);
    const input = Schema.decodeUnknownSync(ChannelListBotsInput)({ expectedPoolOwner: owner });
    expect(yield* Effect.flip(listGoat2Bots(wire, input))).toMatchObject({ reason: "forbidden" });
    for (const thread of ["t", "goat2-remote:third:t"]) {
      expect(yield* Effect.flip(ingestGoat2BotMessage(wire, message(thread)))).toMatchObject({ reason: "not_found" });
    }
    const { expectedPoolOwner: _, ...unfenced } = message("goat2-remote:hub:t");
    expect(yield* Effect.flip(ingestGoat2BotMessage(wire, unfenced))).toMatchObject({ reason: "not_found" });
  })));
  expect(host.sent.some((frame) => frame.type === "send_input")).toBe(false);
});
