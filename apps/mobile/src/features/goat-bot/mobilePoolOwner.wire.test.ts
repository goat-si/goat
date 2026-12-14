import { expect, it } from "vite-plus/test";
import { Effect } from "effect";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { makeHostDouble } from "../../../../../packages/client-runtime/src/goat2/testing/hostDouble";
import { makeGoat2Wire } from "../../../../../packages/client-runtime/src/goat2/wire";
import { ingestGoat2BotMessage } from "../../../../../packages/client-runtime/src/goat2/botChannelMethods";
import { applyGoat2BotsSnapshot } from "../../../../../packages/client-runtime/src/goat2/botMethods";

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
