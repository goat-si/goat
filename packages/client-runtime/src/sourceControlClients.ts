import { builtInSourceControlDefinitions, type SourceControlDefinitionRegistry, type SourceControlDefinition as PureDefinition } from "@goat2/client/forge-definitions";
import type { SourceControlProviderKind } from "@goat2/contracts";

export {
  isMonochromeSourceControlIcon,
  UNKNOWN_SOURCE_CONTROL_CLIENT,
  type ChangeRequestLink,
  type ChangeRequestTerminology,
  type ParsedChangeRequestUrl,
  type ReferenceAutolink,
  type SourceControlHostCredentials,
  type SourceControlIcon,
} from "@goat2/client/forge-definitions";

// The v1 kind brand is type-only; the registry contains the same built-in kinds.
export type SourceControlDefinition = PureDefinition<SourceControlProviderKind>;
export const sourceControlClients = builtInSourceControlDefinitions as unknown as SourceControlDefinitionRegistry<SourceControlDefinition>;

/** A host's change request term where it opens a sentence: "Merge request merged". */
export function capitalizeTerm(term: string): string {
  return term.charAt(0).toUpperCase() + term.slice(1);
}
