import {
  PULL_REQUEST_VIEW_FIELD_MAX_LENGTH,
  PULL_REQUEST_VIEW_NAME_MAX_LENGTH,
} from "@goat2/client/pull-request-saved-views";
import * as Schema from "effect/Schema";

// Limits and the name check moved to @goat2/client (Cut 3D); the persisted identity schema stays here.
export * from "@goat2/client/pull-request-saved-views";

export const PullRequestSavedViewIdentity = Schema.Struct({
  id: Schema.String.check(
    Schema.isMinLength(1),
    Schema.isMaxLength(PULL_REQUEST_VIEW_FIELD_MAX_LENGTH),
  ),
  name: Schema.String.check(
    Schema.isMinLength(1),
    Schema.isMaxLength(PULL_REQUEST_VIEW_NAME_MAX_LENGTH),
  ),
});
