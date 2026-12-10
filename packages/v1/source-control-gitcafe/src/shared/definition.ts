import { GitCafe as pure } from "@goat2/client/forge-definitions";
import { brandForgeValue, type SourceControlDefinition } from "@goat/source-control-core/shared/definition";
import { makeProviderSettingsSchema, secretSetting, TrimmedString } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
export const settings = makeProviderSettingsSchema({
  token: TrimmedString.pipe(
    secretSetting,
    Schema.withDecodingDefault(Effect.succeed("")),
    Schema.annotateKey({
      title: "Token",
      description:
        "A git.cafe token, used before CAFE_TOKEN and the cafe login, so GitCafe works without the CLI signed in.",
      providerSettingsForm: { control: "password" },
    }),
  ),
});
export type GitCafeSettings = typeof settings.Type;

export const definition = brandForgeValue<typeof pure.definition & SourceControlDefinition & { readonly settings: typeof settings }>({ ...pure.definition, settings });
export const { parsePullRequestUrl, canonicalizePullRequestUrl } = pure;
