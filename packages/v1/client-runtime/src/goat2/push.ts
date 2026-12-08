// push/1 on the phone (PERF fleet; host contract crates/goat2-contracts/src/push.rs). A host that advertises
// "push/1" in phone_hello coalesces card frames per connection once asked (set_push): one cards_changed per window,
// then one cards_caught_up, whose cursor may be a delta (only the machines that moved).
import { GOAT2_PUSH_CAPABILITY, PHONE_PUSH_COALESCE_MS, mergeCardCursor } from "@goat2/client";
import { Effect } from "effect";
import type { makeGoat2Wire } from "./wire.ts";

export { GOAT2_PUSH_CAPABILITY, PHONE_PUSH_COALESCE_MS, mergeCardCursor };

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

const asked = new WeakSet<Wire>();

/**
 * Turns coalescing on for this connection once, when the host serves push/1. Returns whether card frames on this
 * connection come coalesced (each cards_caught_up then ends one host batch). A send that fails leaves it off.
 */
export function enableGoat2Push(wire: Wire): Effect.Effect<boolean> {
  return wire.hello.pipe(
    Effect.flatMap((hello) => {
      if (!hello.hello.capabilities.includes(GOAT2_PUSH_CAPABILITY)) return Effect.succeed(false);
      if (asked.has(wire)) return Effect.succeed(true);
      return wire.send({ type: "set_push", coalesceMs: PHONE_PUSH_COALESCE_MS }).pipe(
        Effect.map(() => {
          asked.add(wire);
          return true;
        }),
      );
    }),
    Effect.orElseSucceed(() => false),
  );
}
