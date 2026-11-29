import * as Layer from "effect/Layer";
import * as ThreadCommandExecutor from "./ThreadCommandExecutor.ts";
import * as ThreadHistoryArchive from "./ThreadHistoryArchive.ts";

export const layer = ThreadHistoryArchive.layer.pipe(
  Layer.provideMerge(ThreadCommandExecutor.layer),
);
