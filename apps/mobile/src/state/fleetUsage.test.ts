import { GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD } from "@goat2/client-runtime/goat2/usage-ledger";
import { Effect, Option, Stream, SubscriptionRef } from "effect";
import { expect, it, vi } from "vite-plus/test";

vi.mock("../connection/runtime", () => ({ connectionAtomRuntime: {} }));
import { followFleetUsage } from "./fleetUsage";

it("clears quota rows on disconnect and follows the replacement session, including old hosts", async () => {
  const session = (id: string) =>
    Option.some({
      client: {
        [GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD]: () =>
          Stream.succeed({
            seq: 1,
            machines: [{ machine: { nodeId: id, name: id }, state: "online", providers: [] }],
          }),
      },
    });
  const rows = await Effect.runPromise(
    Effect.gen(function* () {
      const sessions = yield* SubscriptionRef.make<Option.Option<{ client: unknown }>>(
        session("first"),
      );
      const next = [Option.none(), Option.some({ client: {} }), session("second")];
      return yield* followFleetUsage(SubscriptionRef.changes(sessions)).pipe(
        Stream.map((readings) => readings.map((row) => row.machine.nodeId)),
        Stream.tap((ids) => {
          if (ids[0] === "first" || (ids.length === 0 && next.length < 3)) {
            const value = next.shift();
            if (value) return SubscriptionRef.set(sessions, value);
          }
          return Effect.void;
        }),
        Stream.take(6),
        Stream.runCollect,
      );
    }),
  );
  expect(Array.from(rows)).toEqual([[], ["first"], [], [], [], ["second"]]);
});
