import { EnvironmentRegistry, getViewedEnvironment } from "@goat2/client-runtime/connection";
import type { EnvironmentCheckOutcome } from "@goat2/client-runtime/state/connections";
import { createRuntimeCommand, executeAtomQuery } from "@goat2/client-runtime/state/runtime";
import { requestThreadCatchUp } from "@goat2/client-runtime/state/threads";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";

import { connectionAtomRuntime } from "../connection/runtime";
import { appAtomRegistry } from "./atom-registry";
import type { PullRefreshDeps } from "./use-environment-pull-refresh";

const activeDemandIds = createRuntimeCommand(connectionAtomRuntime, {
  label: "pull-refresh:active-demand",
  execute: (_: void) =>
    EnvironmentRegistry.EnvironmentRegistry.pipe(
      Effect.flatMap((registry) => registry.activeDemandIds ?? Effect.succeed(null)),
    ),
});

// A query (not a command) so the pull's abort signal interrupts the probe and the wait at once.
const checkNowAtom = (environmentId: EnvironmentId) =>
  connectionAtomRuntime
    .atom(
      EnvironmentRegistry.EnvironmentRegistry.pipe(
        Effect.flatMap(
          (registry): Effect.Effect<EnvironmentCheckOutcome> =>
            registry.checkNow?.(environmentId) ?? Effect.succeed("skipped"),
        ),
      ),
    )
    .pipe(Atom.withLabel("pull-refresh:check-now"));

/** The live calls behind a pull: connection checks and the open thread's catch-up. */
export const pullRefreshDeps: PullRefreshDeps = {
  viewedId: getViewedEnvironment,
  demandIds: async () => {
    const result = await activeDemandIds.run(appAtomRegistry, undefined);
    return AsyncResult.isSuccess(result) ? result.value : null;
  },
  checkNow: async (environmentId, signal) => {
    const result = await executeAtomQuery(appAtomRegistry, checkNowAtom(environmentId), {
      signal,
      reportDefect: false,
      reportFailure: false,
    });
    if (AsyncResult.isSuccess(result)) return result.value;
    return signal.aborted ? "timeout" : "failed";
  },
  catchUp: (environmentId, threadId, options) =>
    requestThreadCatchUp(environmentId, ThreadId.make(threadId), { signal: options.signal }),
};

