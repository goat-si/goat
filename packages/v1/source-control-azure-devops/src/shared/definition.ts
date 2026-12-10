import { AzureDevOps as pure } from "@goat2/client/forge-definitions";
import { brandForgeValue, type SourceControlDefinition } from "@goat/source-control-core/shared/definition";

export const definition = brandForgeValue<typeof pure.definition & SourceControlDefinition>(pure.definition);
