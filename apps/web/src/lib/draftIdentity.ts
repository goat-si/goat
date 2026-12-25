import * as Schema from "effect/Schema";

// v1 composerDraftStore.ts:135-138, verbatim. composerDraftStore.ts re-exports them for app code.
export const DraftId = Schema.String.pipe(Schema.brand("DraftId"));
export type DraftId = typeof DraftId.Type;
const DraftThreadEnvModeSchema = Schema.Literals(["local", "worktree"]);
export type DraftThreadEnvMode = typeof DraftThreadEnvModeSchema.Type;
