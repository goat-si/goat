import { TrimmedString, makeProviderSettingsSchema } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

export const DevinCloudSettings = makeProviderSettingsSchema(
  {
    enabled: Schema.Boolean.pipe(
      Schema.withDecodingDefault(Effect.succeed(false)),
      Schema.annotateKey({ providerSettingsForm: { hidden: true } }),
    ),
    siblingInstanceId: TrimmedString.pipe(
      Schema.withDecodingDefault(Effect.succeed("")),
      Schema.annotateKey({
        title: "Devin provider",
        description:
          "Which Devin provider's CLI and sign-in Devin Cloud uses. Leave empty to use your Devin sign-in automatically.",
        providerSettingsForm: {
          placeholder: "Automatic",
          clearWhenEmpty: "persist",
        },
      }),
    ),
  },
  { order: ["siblingInstanceId"] },
);
export type DevinCloudSettings = typeof DevinCloudSettings.Type;

