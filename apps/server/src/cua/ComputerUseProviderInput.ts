// @effect-diagnostics preferSchemaOverJson:off -- The request id uses the proxy's JSON-RPC key format.
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Stream from "effect/Stream";
import { cancelledRequestKey } from "./ComputerUseDriverReply.ts";
import { parse } from "./ComputerUseLeaseProtocol.ts";

/** Read provider cancellations during a human approval while preserving ordinary request order. */
export const forwardProviderInput = <E, R, A, E2, R2>(
  input: Stream.Stream<string, E, R>,
  forward: (line: string, cancel?: Deferred.Deferred<void>) => Effect.Effect<A, E2, R2>,
) =>
  Effect.suspend(() => {
    const pending = new Map<string, Deferred.Deferred<void>>();
    return input.pipe(
      Stream.mapEffect(
        Effect.fnUntraced(function* (line) {
          const message = parse(line);
          if (message?.method === "notifications/cancelled") {
            const key = cancelledRequestKey(line);
            const cancel = key === undefined ? undefined : pending.get(key);
            if (key !== undefined && cancel) {
              pending.delete(key);
              yield* Deferred.succeed(cancel, undefined);
            }
          }
          if (
            message?.method !== "tools/call" ||
            message.params?.name !== "bring_to_front" ||
            message.id == null
          )
            return { line };
          const key = JSON.stringify(message.id);
          const cancel = pending.get(key) ?? (yield* Deferred.make<void>());
          pending.set(key, cancel);
          return { line, key, cancel };
        }),
      ),
      Stream.buffer({ capacity: 32 }),
      Stream.runForEach(({ line, key, cancel }) =>
        forward(line, cancel).pipe(
          Effect.ensuring(
            Effect.sync(() => {
              if (key !== undefined && pending.get(key) === cancel) pending.delete(key);
            }),
          ),
        ),
      ),
    );
  });
