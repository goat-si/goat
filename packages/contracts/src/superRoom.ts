import * as Schema from "effect/Schema";
import * as Rpc from "effect/rpc/Rpc";
import * as RpcGroup from "effect/rpc/RpcGroup";
import { EnvironmentAuthorizationError } from "./auth.ts";
import {
  IsoDateTime,
  NonNegativeInt,
  ProjectId,
  ThreadId,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { ProviderInstanceId } from "./providerInstance.ts";
import { ModelCapabilities } from "./model.ts";
import { ModelSelection } from "./modelSelection.ts";

// Room member execution IDs are allocated before any directory subscription can arrive.
export const roomMemberThreadId = (uuid: string) => ThreadId.make("room-" + uuid);
export const isRoomMemberThreadId = (id: string) =>
  /^room-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(id);

export const ROOM_MESSAGE_LIMIT = 4000;
const Handle = Schema.String.check(Schema.isPattern(/^[a-zA-Z][a-zA-Z0-9_-]{0,63}$/));
const HandoffLimit = NonNegativeInt.check(Schema.isLessThanOrEqualTo(8));
const Text = TrimmedNonEmptyString.check(Schema.isMaxLength(ROOM_MESSAGE_LIMIT));
const RequestId = TrimmedNonEmptyString.check(Schema.isMaxLength(96));
const Participant = Schema.Struct({ handle: Handle, modelSelection: ModelSelection });
const RoomProvider = Schema.Struct({
  handle: ProviderInstanceId,
  label: Schema.String,
  models: Schema.optionalKey(
    Schema.Array(
      Schema.Struct({
        slug: Schema.String,
        name: Schema.String,
        capabilities: Schema.optionalKey(Schema.NullOr(ModelCapabilities)),
      }),
    ),
  ),
  selectionSource: Schema.optionalKey(
    Schema.Literals(["client", "project", "connection", "manual"]),
  ),
  modelSelection: ModelSelection,
});
export type RoomProvider = typeof RoomProvider.Type;
const Member = Schema.Struct({ ...Participant.fields, threadId: ThreadId });
export const RoomReference = Schema.Struct({
  handle: Handle,
  seqs: Schema.Array(NonNegativeInt).check(Schema.isMinLength(1), Schema.isMaxLength(2)),
});
export type RoomReference = typeof RoomReference.Type;
const RoomMessage = Schema.Struct({
  seq: NonNegativeInt,
  author: Schema.NullOr(Handle),
  worktreePath: Schema.optionalKey(Schema.NullOr(Schema.String)),
  postedAt: Schema.optionalKey(Schema.NullOr(IsoDateTime)),
  question: Schema.optionalKey(Schema.Struct({ seq: NonNegativeInt, number: NonNegativeInt })),
  parentSeq: Schema.optionalKey(NonNegativeInt),
  reference: Schema.optionalKey(RoomReference),
  /** First known dispatch for a legacy user message, or run completion for a legacy reply. */
  activityAt: Schema.optionalKey(Schema.NullOr(IsoDateTime)),
  text: Schema.String,
});
export type RoomMessage = typeof RoomMessage.Type;
const Delivery = Schema.Struct({
  modelSelection: Schema.optionalKey(ModelSelection),
  seq: NonNegativeInt,
  handle: Handle,
  state: Schema.Literals(["queued", "running", "failed", "done", "stopped", "limited"]),
  rootSeq: Schema.optionalKey(NonNegativeInt),
  preview: Schema.optionalKey(Text),
  resultSeq: Schema.optionalKey(Schema.NullOr(NonNegativeInt)),
  threadId: Schema.optionalKey(Schema.NullOr(ThreadId)),
  /** Attempt that may still be cancelled before dispatch begins. */
  cancellableAttempt: Schema.optionalKey(Schema.NullOr(NonNegativeInt)),
  runningAttempt: Schema.optionalKey(Schema.NullOr(NonNegativeInt)),
  retryable: Schema.Boolean,
  detail: Schema.NullOr(Schema.String),
  tokens: Schema.NullOr(NonNegativeInt),
});
export const SuperRoomView = Schema.Struct({
  enabled: Schema.Boolean,
  defaultHandle: Schema.optionalKey(Schema.NullOr(Handle)),
  limit: HandoffLimit,
  providers: Schema.Array(RoomProvider),
  members: Schema.Array(Member),
  messages: Schema.Array(RoomMessage),
  /** Off-page direct answers to questions on this page. On-page answers are in messages. */
  answers: Schema.optionalKey(Schema.Array(RoomMessage)),
  deliveries: Schema.Array(Delivery),
  outbox: Schema.optionalKey(
    Schema.Array(
      Schema.Struct({
        requestId: RequestId,
        revision: Schema.optionalKey(NonNegativeInt),
        text: Text,
        mode: Schema.optionalKey(Schema.Literals(["auto", "all", "note"])),
        reference: Schema.optionalKey(RoomReference),
      }),
    ),
  ),
  canEditQueued: Schema.optionalKey(Schema.Boolean),
  turnActive: Schema.optionalKey(Schema.Boolean),
});
export type SuperRoomView = typeof SuperRoomView.Type;
export const SuperRoomChange = Schema.Union([
  Schema.Struct({ kind: Schema.Literal("settings"), enabled: Schema.Boolean, limit: HandoffLimit }),
  Schema.Struct({
    kind: Schema.Literal("create"),
    selections: Schema.optionalKey(Schema.Array(ModelSelection).check(Schema.isMinLength(1))),
  }),
  Schema.Struct({ kind: Schema.Literal("memberModel"), selection: ModelSelection }),
  Schema.Struct({
    kind: Schema.Literal("duplicate"),
    destination: Schema.String.check(Schema.isUUID()),
  }),
  Schema.Struct({ kind: Schema.Literal("archive"), archived: Schema.Boolean }),
  Schema.Struct({
    kind: Schema.Literal("rename"),
    title: TrimmedNonEmptyString.check(Schema.isMaxLength(120)),
  }),
  Schema.Struct({
    kind: Schema.Literal("membership"),
    handle: Handle,
    active: Schema.Boolean,
    selection: Schema.optionalKey(ModelSelection),
  }),
  Schema.Struct({
    kind: Schema.Literal("moveQueued"),
    requestId: RequestId,
    target: RequestId,
    after: Schema.Boolean,
  }),
  Schema.Struct({ kind: Schema.Literal("removeQueued"), requestId: RequestId }),
  Schema.Struct({ kind: Schema.Literal("defaultMember"), handle: Handle }),
  Schema.Struct({
    kind: Schema.Literal("post"),
    ordered: Schema.optionalKey(Schema.Boolean),
    beforeQueued: Schema.optionalKey(RequestId),
    requestId: RequestId,
    text: Text,
    reference: Schema.optionalKey(RoomReference),
    mode: Schema.optionalKey(Schema.Literals(["auto", "all", "note"])),
  }),
  Schema.Struct({
    kind: Schema.Literal("editQueued"),
    requestId: RequestId,
    previousText: Text,
    previousRevision: Schema.optionalKey(NonNegativeInt),
    text: Text,
    reference: Schema.optionalKey(RoomReference),
    mode: Schema.optionalKey(Schema.Literals(["auto", "all", "note"])),
  }),
  Schema.Struct({
    kind: Schema.Literal("cancelHandoff"),
    seq: NonNegativeInt,
    handle: Handle,
    attempt: NonNegativeInt,
  }),
  Schema.Struct({
    kind: Schema.Literal("stopHandoff"),
    seq: NonNegativeInt,
    handle: Handle,
    attempt: NonNegativeInt,
  }),
  Schema.Struct({ kind: Schema.Literal("retry"), seq: NonNegativeInt, handle: Handle }),
]);
export type SuperRoomChange = typeof SuperRoomChange.Type;
export class SuperRoomError extends Schema.TaggedError<SuperRoomError>()("SuperRoomError", {
  message: Schema.String,
}) {}
const errors = Schema.Union([EnvironmentAuthorizationError, SuperRoomError]);
export const SUPER_ROOM_METHODS = {
  superRoomRead: "superRoom.read",
  superRoomDirectory: "superRoom.directory",
  superRoomChange: "superRoom.change",
} as const;
export const SuperRoomRpcs = RpcGroup.make(
  Rpc.make(SUPER_ROOM_METHODS.superRoomDirectory, {
    payload: {},
    success: Schema.Array(
      Schema.Struct({
        projectId: ProjectId,
        roomId: Schema.optionalKey(Schema.String),
        ordinal: Schema.optionalKey(NonNegativeInt),
        archived: Schema.optionalKey(Schema.Boolean),
        title: Schema.optionalKey(Schema.NullOr(Schema.String)),
        memberThreadIds: Schema.Array(ThreadId),
      }),
    ),
    error: errors,
    stream: true,
  }),
  Rpc.make(SUPER_ROOM_METHODS.superRoomRead, {
    payload: {
      projectId: ProjectId,
      roomId: Schema.optionalKey(Schema.String.check(Schema.isUUID())),
      before: Schema.optionalKey(NonNegativeInt),
    },
    success: SuperRoomView,
    error: errors,
  }),
  Rpc.make(SUPER_ROOM_METHODS.superRoomChange, {
    payload: {
      projectId: ProjectId,
      roomId: Schema.optionalKey(Schema.String.check(Schema.isUUID())),
      change: SuperRoomChange,
    },
    success: Schema.Void,
    error: errors,
  }),
);

/** Apply mention handling to prose, leaving Markdown code and scoped package names literal. */
export function mapRoomProse(text: string, transform: (prose: string) => string): string {
  const protectedText =
    /^ {0,3}(`{3,}|~{3,})[^\n]*(?:\n|$)|(`+)|@[a-zA-Z0-9_-]+\/[a-zA-Z0-9_.-]+/gm;
  let output = "";
  let start = 0;
  for (let match; (match = protectedText.exec(text));) {
    let end = protectedText.lastIndex;
    if (match[1]) {
      const fence = match[1];
      const close = new RegExp("^ {0,3}" + fence[0] + "{" + fence.length + ",}[ \\t]*\\r?$", "gm");
      close.lastIndex = end;
      end = close.exec(text) ? close.lastIndex : text.length;
    } else if (match[2]) {
      const ticks = match[2];
      const close = new RegExp("(?<!`)" + ticks + "(?!`)", "g");
      close.lastIndex = end;
      if (!close.exec(text)) continue;
      end = close.lastIndex;
    }
    output += transform(text.slice(start, match.index)) + text.slice(match.index, end);
    protectedText.lastIndex = start = end;
  }
  return output + transform(text.slice(start));
}

export function roomMentionTokens(text: string) {
  const tokens = new Set<string>();
  mapRoomProse(text, (prose) => {
    for (const match of prose.matchAll(/(?:^|[^a-zA-Z0-9_.@+-])@([a-zA-Z][a-zA-Z0-9_-]*)/gu)) {
      if (match[1]) tokens.add(match[1]);
    }
    return prose;
  });
  return [...tokens];
}
/** Explicit recipients override the room preference for this post. Notes never dispatch. */
export function roomAudienceTokens(
  mentions: readonly string[],
  mode: "auto" | "all" | "note" | undefined,
  roster: readonly { handle: string }[],
  defaultHandle: string | null | undefined,
): readonly string[] {
  if (mode === "note") return [];
  if (mentions.length || !mode) return mentions;
  if (mode === "all") return roster.map((member) => member.handle);
  return defaultHandle ? [defaultHandle] : [];
}
export function resolveRoomMention(token: string, handles: readonly string[]) {
  if (handles.includes(token)) return token;
  const matches = handles.filter((handle) => handle.toLowerCase() === token.toLowerCase());
  return matches.length === 1 ? matches[0] : undefined;
}
export function roomMentions(text: string, handles: readonly string[]) {
  return [
    ...new Set(
      roomMentionTokens(text).flatMap((token) => resolveRoomMention(token, handles) ?? []),
    ),
  ];
}
