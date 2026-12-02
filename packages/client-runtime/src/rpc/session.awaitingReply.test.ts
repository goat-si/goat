import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";

import { PREPARED } from "./sessionTestFixtures.ts";
import {
  awaitRequest,
  awaitSocket,
  completeInitialConfig,
  decodeJson,
  encodeJson,
  makeFactory,
} from "./sessionTestHarness.ts";

it.effect("tracks awaitingReply across requests, stream chunks, interrupts, and disconnect", () =>
  Effect.scoped(
    Effect.gen(function* () {
      const { factory, sockets } = yield* makeFactory();
      const session = yield* factory.connect(PREPARED);
      const readyFiber = yield* Effect.forkChild(session.ready);
      const socket = yield* awaitSocket(sockets);

      socket.open();
      // Before the initial config snapshot arrives, the config request is awaiting its first chunk.
      yield* awaitRequest(socket, 0);
      expect(yield* session.awaitingReply!).toBe(true);

      yield* completeInitialConfig(socket);
      yield* Fiber.join(readyFiber);
      // Once the first Chunk arrives, the idle open stream is no longer awaiting a reply.
      expect(yield* session.awaitingReply!).toBe(false);

      const probeFiber = yield* Effect.forkChild(session.probe);
      const probeRequest = yield* awaitRequest(socket, 1);
      expect(yield* session.awaitingReply!).toBe(true);

      socket.serverMessage(
        encodeJson({
          _tag: "Exit",
          requestId: probeRequest.id,
          exit: { _tag: "Success", value: {} },
        }),
      );
      yield* Fiber.join(probeFiber);
      expect(yield* session.awaitingReply!).toBe(false);

      // Interrupting an in-flight request clears awaitingReply.
      const secondProbe = yield* Effect.forkChild(session.probe);
      yield* awaitRequest(socket, 2);
      expect(yield* session.awaitingReply!).toBe(true);
      yield* Fiber.interrupt(secondProbe);
      expect(yield* session.awaitingReply!).toBe(false);

      // Short-circuits Interrupt sends after the socket has already disconnected.
      const thirdProbe = yield* Effect.forkChild(Effect.exit(session.probe));
      yield* awaitRequest(socket, 3);
      expect(yield* session.awaitingReply!).toBe(true);
      const sentBeforeClose = socket.sent.length;
      socket.close(1006, "dropped");
      yield* Effect.flip(session.closed);
      expect(yield* session.awaitingReply!).toBe(false);
      yield* Fiber.interrupt(thirdProbe);
      const sentAfterClose = socket.sent.slice(sentBeforeClose).map((raw) => decodeJson(raw));
      expect(
        sentAfterClose.filter(
          (msg) =>
            typeof msg === "object" && msg !== null && "_tag" in msg && msg._tag === "Interrupt",
        ),
      ).toEqual([]);
    }),
  ),
);
