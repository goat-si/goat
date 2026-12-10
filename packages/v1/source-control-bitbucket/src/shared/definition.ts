import { Bitbucket as pure } from "@goat2/client/forge-definitions";
import { brandForgeValue, type SourceControlDefinition } from "@goat/source-control-core/shared/definition";
import { makeProviderSettingsSchema, TrimmedString } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
const text = (annotations: Schema.Annotations.Key<string>) =>
  TrimmedString.pipe(
    Schema.withDecodingDefault(Effect.succeed("")),
    Schema.annotateKey(annotations),
  );

export const settings = makeProviderSettingsSchema(
  {
    accessToken: text({
      title: "Access token",
      description:
        "Scoped to one repository, project, or workspace. Create it in that item's Bitbucket settings.",
      settingsSecret: true,
      providerSettingsForm: { control: "password" },
    }),
    email: text({
      title: "Atlassian account email",
      description: "With an API token instead of an access token.",
      providerSettingsForm: { placeholder: "you@example.com" },
    }),
    apiToken: text({
      title: "API token",
      description:
        "Reaches every repository your Atlassian account can. Give it read and write access to repositories and pull requests, and read:user:bitbucket.",
      settingsSecret: true,
      providerSettingsForm: { control: "password" },
    }),
  },
  { order: ["accessToken", "email", "apiToken"] },
);
export type BitbucketSettings = typeof settings.Type;

export const definition = brandForgeValue<typeof pure.definition & SourceControlDefinition & { readonly settings: typeof settings }>({ ...pure.definition, settings });
