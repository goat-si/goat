import { GitHub as pure } from "@goat2/client/forge-definitions";
import { brandForgeValue, type SourceControlDefinition } from "@goat/source-control-core/shared/definition";
import { makeProviderSettingsSchema } from "@goat/contracts";
import { hostCredentialSettingsFields } from "@goat/source-control-core/shared/definition";
export const settings = makeProviderSettingsSchema(hostCredentialSettingsFields);
export type GitHubSettings = typeof settings.Type;

export const definition = brandForgeValue<typeof pure.definition & SourceControlDefinition & { readonly settings: typeof settings }>({ ...pure.definition, settings });
