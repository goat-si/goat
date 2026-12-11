import { expect, it } from "@effect/vitest";
import { WS_METHODS } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";

import { PREPARED } from "./sessionTestFixtures.ts";
import {
  awaitRequest,
  awaitSocket,
  completeInitialConfig,
  decodeJson,
  encodeJson,
  makeFactory,
} from "./sessionTestHarness.ts";

it.effect(
  "tracks awaitingReply for unary RPCs only and clears on inbound frames, interrupt, or close",
  () =>
    Effect.scoped(
      Effect.gen(function* () {
        const { factory, sockets } = yield* makeFactory();
        const session = yield* factory.connect(PREPARED);
        const readyFiber = yield* Effect.forkChild(session.ready);
        const socket = yield* awaitSocket(sockets);

        socket.open();
        // Streaming subscriptions (like initial subscribeServerConfig) do not arm awaitingReply.
        yield* awaitRequest(socket, 0);
        expect(yield* session.awaitingReply!).toBe(false);

        yield* completeInitialConfig(socket);
        yield* Fiber.join(readyFiber);
        expect(yield* session.awaitingReply!).toBe(false);

        // Silent streaming subscriptions that emit zero initial chunks never arm awaitingReply.
        const silentStreamFiber = yield* session.client[WS_METHODS.subscribeTerminalEvents](
          {},
        ).pipe(Stream.runDrain, Effect.forkChild);
        yield* awaitRequest(socket, 1);
        expect(yield* session.awaitingReply!).toBe(false);
        yield* Fiber.interrupt(silentStreamFiber);

        // Unary RPC sets awaitingReply until Exit arrives.
        const probeFiber = yield* Effect.forkChild(session.probe);
        const probeRequest = yield* awaitRequest(socket, 2);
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

        // Any inbound frame (such as a heartbeat Pong) proves socket liveness and clears awaitingReply
        // so slow unary RPCs do not trigger repeated probe sockets.
        const slowProbe = yield* Effect.forkChild(session.probe);
        const slowRequest = yield* awaitRequest(socket, 3);
        expect(yield* session.awaitingReply!).toBe(true);
        socket.serverMessage(encodeJson({ _tag: "Pong" }));
        expect(yield* session.awaitingReply!).toBe(false);
        socket.serverMessage(
          encodeJson({
            _tag: "Exit",
            requestId: slowRequest.id,
            exit: { _tag: "Success", value: {} },
          }),
        );
        yield* Fiber.join(slowProbe);

        // Interrupting an in-flight unary request clears awaitingReply.
        const interruptedProbe = yield* Effect.forkChild(session.probe);
        yield* awaitRequest(socket, 4);
        expect(yield* session.awaitingReply!).toBe(true);
        yield* Fiber.interrupt(interruptedProbe);
        expect(yield* session.awaitingReply!).toBe(false);

        // Short-circuits Interrupt sends after the socket has already disconnected.
        const disconnectedProbe = yield* Effect.forkChild(Effect.exit(session.probe));
        yield* awaitRequest(socket, 5);
        expect(yield* session.awaitingReply!).toBe(true);
        const sentBeforeClose = socket.sent.length;
        socket.close(1006, "dropped");
        yield* Effect.flip(session.closed);
        expect(yield* session.awaitingReply!).toBe(false);
        yield* Fiber.interrupt(disconnectedProbe);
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
