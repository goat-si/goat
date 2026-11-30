/**
 * A thread dispatch's last observation. The row's current run is known_run_id:
 * a thread keeps taking turns, so this is not limited to the launch run. An older
 * remote that omits the field leaves the stored observation alone.
 *
 * @module remoteThreadObservation
 */
import {
  channelWorkerObservationEquals,
  ChannelWorkerObservation,
  type RemoteKnownRun,
  type RemoteObservedRun,
  type RunId,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import type * as SqlClient from "effect/sql/SqlClient";

import type { RemoteDispatchRow } from "./remoteDispatchRow.ts";

const encodeObservation = Schema.encodeSync(Schema.fromJsonString(ChannelWorkerObservation));

/** Echoed on the next wait. Omitted when unset, so an older remote is not released every call. */
export const threadKnownRun = (
  row: Pick<RemoteDispatchRow, "known_run_id" | "known_run_status" | "observation">,
): RemoteKnownRun | null =>
  row.known_run_id === null || row.known_run_status === null
    ? null
    : {
        runId: row.known_run_id,
        status: row.known_run_status,
        ...(row.observation == null ? {} : { observation: row.observation }),
      };

export const persistThreadObservation = Effect.fn("remoteThreadObservation.persist")(function* (
  sql: SqlClient.SqlClient,
  correlationId: string,
  knownRunId: RunId | null,
  observed: RemoteObservedRun | null,
) {
  if (
    observed === null ||
    observed.observation === undefined ||
    knownRunId === null ||
    observed.runId !== knownRunId
  ) {
    return;
  }
  yield* sql`UPDATE remote_dispatches SET
    observation = ${encodeObservation(observed.observation)}
    WHERE correlation_id = ${correlationId}`;
});

const sameRequestIds = (
  known: ReadonlyArray<string> | undefined,
  observed: ReadonlyArray<string> | undefined,
) => known === undefined || known.join("\n") === (observed ?? []).join("\n");
const sameHolds = (known: RemoteKnownRun["holds"], observed: RemoteObservedRun["holds"]) =>
  known === undefined ||
  (known.backgroundTasks === (observed?.backgroundTasks ?? 0) &&
    known.continuationPending === (observed?.continuationPending ?? false));
const sameObservation = (
  known: RemoteKnownRun["observation"],
  observed: RemoteObservedRun["observation"],
) => {
  if (known === undefined || channelWorkerObservationEquals(known, observed)) return true;
  if (!observed?.needsYou.some((need) => need.handoff !== undefined)) return false;
  // An older origin echoes the approval kind and time without its durable reference.
  return channelWorkerObservationEquals(known, {
    ...observed,
    needsYou: observed.needsYou.map(({ handoff, ...need }, index) =>
      handoff !== undefined && known.needsYou[index]?.handoff !== undefined
        ? { ...need, handoff }
        : need,
    ),
  });
};
/**
 * Whether a read differs from the caller's last view. Questions, holds and the
 * observation count only when the caller sent them, so an older origin that cannot
 * echo them back is not released on every call while a question is open.
 */
export const observedRunChanged = (
  known: RemoteKnownRun | null,
  observed: RemoteObservedRun | null,
) =>
  (observed?.runId ?? null) !== (known?.runId ?? null) ||
  (observed?.status ?? null) !== (known?.status ?? null) ||
  (known !== null &&
    observed !== null &&
    ((known.preparationGeneration !== undefined &&
      known.preparationGeneration !== observed.preparation?.generation) ||
      !sameRequestIds(known.pendingRequestIds, observed.pendingRequestIds) ||
      !sameHolds(known.holds, observed.holds) ||
      !sameObservation(known.observation, observed.observation)));
