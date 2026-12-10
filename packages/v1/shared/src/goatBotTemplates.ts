// Moved to @goat2/client (Cut 3E): goat-bot-templates; v1 callers keep this path.
export * from "@goat2/client/goat-bot-templates";

import type { ScheduledTaskUpsertSchedule } from "@goat/contracts";
import type { GOAT_BOT_TEMPLATES, GoatBotTemplateSchedule } from "@goat2/client/goat-bot-templates";
type Assert<T extends true> = T;
export type ContractFitsClient = Assert<
  [GoatBotTemplateSchedule, (typeof GOAT_BOT_TEMPLATES)[number]["automation"]["schedule"]] extends [
    ScheduledTaskUpsertSchedule,
    ScheduledTaskUpsertSchedule,
  ]
    ? true
    : false
>;
