// Moved to @goat2/client (Cut 3E): goat-bot-names; v1 callers keep this path.
export * from "@goat2/client/goat-bot-names";

import type { BotProfile } from "@goat2/contracts";
import type { generatedBotName } from "@goat2/client/goat-bot-names";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  BotProfile extends Parameters<typeof generatedBotName>[0][number] ? true : false
>;
