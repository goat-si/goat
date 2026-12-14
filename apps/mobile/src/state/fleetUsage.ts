import { useAtomValue } from "@effect/atom-react";
import { EnvironmentRegistry, EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import {
  GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD,
  type Goat2FleetUsageUpdate,
} from "@goat2/client-runtime/goat2/usage-ledger";
import { EnvironmentId } from "@goat2/contracts";
import { Effect, Option, Stream, SubscriptionRef } from "effect";
import { AsyncResult, Atom } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";

type Readings = Goat2FleetUsageUpdate["machines"];
type FleetClient = {
  [GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD]?: () => Stream.Stream<Goat2FleetUsageUpdate, unknown>;
};

export function followFleetUsage(
  sessions: Stream.Stream<Option.Option<{ readonly client: unknown }>>,
) {
  return sessions.pipe(
    Stream.switchMap((session) => {
      const client = Option.isSome(session) ? (session.value.client as FleetClient) : null;
      const updates = client?.[GOAT2_SUBSCRIBE_FLEET_USAGE_METHOD]?.();
      const empty = Stream.succeed<Readings>([]);
      if (!Stream.isStream(updates)) return empty;
      return Stream.concat(
        empty,
        updates.pipe(
          Stream.map((update) => update.machines),
          Stream.catch(() => empty),
        ),
      );
    }),
  );
}

// One subscription per paired host, owned by the visible Remaining screen. Clear old readings
// before the next socket answers, including when the replacement host has no usage feed.
const readingsByHost = Atom.family((id: EnvironmentId) =>
  connectionAtomRuntime.atom(
    Stream.unwrap(
      Effect.gen(function* () {
        const registry = yield* EnvironmentRegistry.EnvironmentRegistry;
        return registry.followStream(
          id,
          Stream.unwrap(
            Effect.gen(function* () {
              const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
              return followFleetUsage(SubscriptionRef.changes(supervisor.session));
            }),
          ),
        );
      }),
    ),
  ),
);

const readingsForSelection = Atom.family((key: string) => {
  const ids: string[] = JSON.parse(key);
  return Atom.make((get) => {
    const result = new Map<string, ReadonlyMap<string, Readings[number]>>();
    for (const id of ids) {
      const answer = get(readingsByHost(EnvironmentId.make(id)));
      if (AsyncResult.isSuccess(answer)) {
        result.set(id, new Map(answer.value.map((row) => [row.machine.nodeId, row])));
      }
    }
    return result;
  });
});

export function useFleetUsageReadings(hosts: readonly EnvironmentId[]) {
  return useAtomValue(readingsForSelection(JSON.stringify(hosts)));
}
