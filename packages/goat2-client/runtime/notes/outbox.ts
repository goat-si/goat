import type { EnvironmentId, NotesWriteInput } from "@goat2/contracts";
import { NoteDocument as NoteDocumentSchema, NoteRevision, NoteStatus } from "@goat2/contracts";
import * as Schema from "effect/Schema";

const SentEdit = Schema.Struct({
  body: Schema.String,
  status: Schema.optional(NoteStatus),
  baseRevision: Schema.NullOr(NoteRevision),
  localUpdatedAt: Schema.Number,
});

export const NoteOutboxRow = Schema.Struct({
  environmentId: Schema.String,
  // Rows outlive app versions. Enqueueing validates the path and the hub refuses an invalid one on
  // send, so a draft saved under an older, looser NotePath stays visible without blocking the rest.
  path: Schema.String,
  ...SentEdit.fields,
  state: Schema.Literals(["pending", "conflict"]),
  // Likewise, a title saved before the wire cap must not block the outbox.
  current: Schema.NullOr(Schema.Struct({ ...NoteDocumentSchema.fields, title: Schema.String })),
  inFlight: Schema.NullOr(SentEdit),
});
export type NoteOutboxRow = typeof NoteOutboxRow.Type;
export type NoteEdit = NotesWriteInput & {
  readonly environmentId: EnvironmentId;
  readonly localUpdatedAt: number;
};
