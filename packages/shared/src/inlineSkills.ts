// Moved to @goat2/client (Cut 3E): inline-skills; v1 callers keep this path.
export * from "@goat2/client/inline-skills";

import type { ServerProviderSkill } from "@goat2/contracts";
import type { matchInlineSkills } from "@goat2/client/inline-skills";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  ServerProviderSkill extends Parameters<typeof matchInlineSkills>[1][number] ? true : false
>;
