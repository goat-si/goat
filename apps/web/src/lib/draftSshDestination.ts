import { EnvironmentId } from "@goat2/contracts";
import * as Schema from "effect/Schema";

export const DraftSshDestinationSchema = Schema.Struct({
  connectionId: Schema.String.check(Schema.isMinLength(1)),
  environmentId: EnvironmentId,
});
export type DraftSshDestination = typeof DraftSshDestinationSchema.Type;

