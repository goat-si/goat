import * as Schema from "effect/Schema";
import * as Rpc from "effect/rpc/Rpc";
import * as RpcGroup from "effect/rpc/RpcGroup";
import { EnvironmentAuthorizationError } from "./auth.ts";
import { NonNegativeInt, ProjectId, ThreadId, TrimmedNonEmptyString } from "./baseSchemas.ts";
import { ModelSelection } from "./modelSelection.ts";

export const ROOM_MESSAGE_LIMIT = 4000;
const Handle = Schema.String.check(Schema.isPattern(/^[a-z][a-z0-9_-]{0,23}$/));
const HandoffLimit = NonNegativeInt.check(Schema.isLessThanOrEqualTo(8));
const Text = TrimmedNonEmptyString.check(Schema.isMaxLength(ROOM_MESSAGE_LIMIT));
const RequestId = TrimmedNonEmptyString.check(Schema.isMaxLength(96));
const Participant = Schema.Struct({ handle: Handle, modelSelection: ModelSelection });
const Member = Schema.Struct({ ...Participant.fields, threadId: ThreadId });
const RoomMessage = Schema.Struct({
  seq: NonNegativeInt,
  author: Schema.NullOr(Handle),
  text: Schema.String,
});
export type RoomMessage = typeof RoomMessage.Type;
const Delivery = Schema.Struct({
  seq: NonNegativeInt,
  handle: Handle,
  state: Schema.Literals(["queued", "running", "failed", "done", "stopped", "limited"]),
  retryable: Schema.Boolean,
  detail: Schema.NullOr(Schema.String),
  tokens: Schema.NullOr(NonNegativeInt),
});
export const SuperRoomView = Schema.Struct({
  enabled: Schema.Boolean,
  limit: HandoffLimit,
  members: Schema.Array(Member),
  messages: Schema.Array(RoomMessage),
  deliveries: Schema.Array(Delivery),
});
export type SuperRoomView = typeof SuperRoomView.Type;
export const SuperRoomChange = Schema.Union([
  Schema.Struct({
    kind: Schema.Literal("create"),
    members: Schema.Array(Participant).check(Schema.isMinLength(2), Schema.isMaxLength(8)),
    limit: HandoffLimit,
  }),
  Schema.Struct({ kind: Schema.Literal("settings"), enabled: Schema.Boolean, limit: HandoffLimit }),
  Schema.Struct({ kind: Schema.Literal("post"), requestId: RequestId, text: Text }),
  Schema.Struct({ kind: Schema.Literal("retry"), seq: NonNegativeInt, handle: Handle }),
]);
export type SuperRoomChange = typeof SuperRoomChange.Type;
export class SuperRoomError extends Schema.TaggedError<SuperRoomError>()("SuperRoomError", {
  message: Schema.String,
}) {}
const errors = Schema.Union([EnvironmentAuthorizationError, SuperRoomError]);
export const SUPER_ROOM_METHODS = {
  superRoomRead: "superRoom.read",
  superRoomChange: "superRoom.change",
} as const;
export const SuperRoomRpcs = RpcGroup.make(
  Rpc.make(SUPER_ROOM_METHODS.superRoomRead, {
    payload: { projectId: ProjectId, before: Schema.optionalKey(NonNegativeInt) },
    success: Schema.NullOr(SuperRoomView),
    error: errors,
  }),
  Rpc.make(SUPER_ROOM_METHODS.superRoomChange, {
    payload: { projectId: ProjectId, change: SuperRoomChange },
    success: Schema.Void,
    error: errors,
  }),
);

/** Only addresses at a word boundary route a human post; repeated mentions wake a member once. */
export function roomMentions(text: string, roster: readonly string[]) {
  const handles = Array.from(
    text.matchAll(/(?:^|[^\p{L}\p{N}_.@+-])@([a-z][a-z0-9_-]*)(?![\w-])/gu),
    (match) => match[1],
  );
  return roster.filter((handle) => handles.includes(handle));
}
