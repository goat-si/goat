import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as ThreadCommandExecutor from "./orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadHistoryArchive from "./orchestration-v2/ThreadHistoryArchive.ts";
import * as OrchestrationEventStore from "./persistence/OrchestrationEventStore.ts";
import * as SqlitePersistence from "./persistence/Sqlite.ts";

export const ReplayTestLayer = Layer.mergeAll(
  OrchestrationEventStore.layer,
  ThreadCommandExecutor.layer,
  Layer.mock(ThreadHistoryArchive.ThreadHistoryArchive)({
    restore: () => Effect.succeed(false),
    needsRestoreForResume: () => Effect.succeed(false),
  }),
).pipe(Layer.provideMerge(SqlitePersistence.layerMemory));
