import * as Layer from "effect/Layer";
import * as PreviewSessions from "./preview/PreviewSessions.ts";
import * as ThreadArchiveLayers from "./orchestration-v2/ThreadArchiveLayers.ts";
import * as Ws from "./ws.ts";

export { layer as archiveLayer } from "./orchestration-v2/ThreadArchiveLayers.ts";

export const layer = Ws.layer.pipe(
  Layer.provide(PreviewSessions.layer),
  Layer.provide(ThreadArchiveLayers.layer),
);
