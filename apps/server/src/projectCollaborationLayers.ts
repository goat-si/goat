import * as SuperRooms from "./superRoom/SuperRoomService.ts";
import * as NotesLayers from "./notes/NotesLayers.ts";
import * as HostThreadsMcpService from "./mcp/HostThreadsMcpService.ts";
import * as OrchestratorMcpService from "./mcp/OrchestratorMcpService.ts";
import * as ThreadResultService from "./threadResults/ThreadResultService.ts";
import * as Layer from "effect/Layer";
import * as ProviderAdapterRegistry from "./orchestration-v2/ProviderAdapterRegistry.ts";
import * as RuntimeLayer from "./orchestration-v2/runtimeLayer.ts";

const layerNotes = NotesLayers.layer.pipe(
  Layer.provide(RuntimeLayer.layerEventSink),
  Layer.provide(
    HostThreadsMcpService.layer.pipe(
      Layer.provide(
        OrchestratorMcpService.layer.pipe(
          Layer.provide(ProviderAdapterRegistry.layerFromProviderInstanceRegistry),
        ),
      ),
      Layer.provide(ThreadResultService.layer),
    ),
  ),
  Layer.provide(ThreadResultService.layer),
);

export const layer = Layer.merge(SuperRooms.layer, layerNotes);
