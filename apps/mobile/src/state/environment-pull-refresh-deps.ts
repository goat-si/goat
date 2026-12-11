import { EnvironmentRegistry, getViewedEnvironment } from "@goat2/client-runtime/connection";
import { createRuntimeCommand } from "@goat2/client-runtime/state/runtime";
import { requestThreadCatchUp } from "@goat2/client-runtime/state/threads";
import { ThreadId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import { AsyncResult } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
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

/** The live calls behind a pull: connection checks and the open thread's catch-up. */
export const pullRefreshDeps: PullRefreshDeps = {
  viewedId: getViewedEnvironment,
  demandIds: async () => {
    const result = await activeDemandIds.run(appAtomRegistry, undefined);
    return AsyncResult.isSuccess(result) ? result.value : null;
  },
  checkNow: async (environmentId) => {
    const result = await environmentCatalog.checkNow.run(appAtomRegistry, environmentId);
    return AsyncResult.isSuccess(result) ? result.value : "failed";
  },
  catchUp: (environmentId, threadId, options) =>
    requestThreadCatchUp(environmentId, ThreadId.make(threadId), { signal: options.signal }),
};

