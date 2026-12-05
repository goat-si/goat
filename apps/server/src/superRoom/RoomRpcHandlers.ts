import { SuperRoomError, WS_METHODS, WsSuperRoomRpcGroup } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Stream from "effect/Stream";
import { RpcInstrumentation } from "../observability/RpcInstrumentation.ts";
import { SuperRoomService } from "./SuperRoomService.ts";

export const roomRpcHandlers = Effect.gen(function* () {
  const roomService = yield* Effect.serviceOption(SuperRoomService);
  const unavailableRoom = new SuperRoomError({
    message: "Super rooms are unavailable on this server.",
  });
  return WsSuperRoomRpcGroup.middleware(RpcInstrumentation).toLayer({
    [WS_METHODS.superRoomDirectory]: () =>
      Option.isSome(roomService) ? roomService.value.directory : Stream.fail(unavailableRoom),
    [WS_METHODS.superRoomRead]: (input) =>
      Option.isSome(roomService)
        ? roomService.value.read(input.projectId, input.before, input.roomId)
        : Effect.fail(unavailableRoom),
    [WS_METHODS.superRoomChange]: (input) =>
      Option.isSome(roomService)
        ? roomService.value.change(input.projectId, input.change, input.roomId)
        : Effect.fail(unavailableRoom),
  });
});

export { SuperRoomService };
