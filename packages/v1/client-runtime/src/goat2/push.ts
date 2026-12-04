// push/1 on the phone (PERF fleet; host contract crates/goat2-contracts/src/push.rs). A host that advertises
// "push/1" in phone_hello coalesces card frames per connection once asked (set_push): one cards_changed per window,
// then one cards_caught_up, whose cursor may be a delta (only the machines that moved).
import type { CardCursor, RemoteCardCursor } from "@goat2/contracts-rs";
import { Effect } from "effect";
import type { makeGoat2Wire } from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export const GOAT2_PUSH_CAPABILITY = "push/1";
/** The window the phone asks for: the host's suggested value, close to the phone's own 250 ms batch. */
export const PHONE_PUSH_COALESCE_MS = 300;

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

/**
 * The cursor a delta cards_caught_up leaves: its epoch and cardSeq, and its remotes replacing (or adding, in nodeId
 * order) the held ones by nodeId. A host sends a whole cursor whenever a machine left, so nothing is ever removed.
 */
export function mergeCardCursor(held: CardCursor | null, delta: CardCursor): CardCursor {
  const byNode = new Map<string, RemoteCardCursor>();
  for (const remote of held?.remotes ?? []) byNode.set(remote.nodeId, remote);
  for (const remote of delta.remotes ?? []) byNode.set(remote.nodeId, remote);
  const remotes = [...byNode.values()].sort((a, b) => (a.nodeId < b.nodeId ? -1 : a.nodeId > b.nodeId ? 1 : 0));
  return { epoch: delta.epoch, cardSeq: delta.cardSeq, ...(remotes.length > 0 ? { remotes } : {}) };
}
