import type { TurnItem, TurnItemBody, TurnItemBodyUnknown } from "./generated/index.ts";

/** The item variants this version understands. */
export type TurnItemBodyKnown = Exclude<TurnItemBody, TurnItemBodyUnknown>;
export type TurnItemKnown = Extract<TurnItem, { type: TurnItemBodyKnown["type"] }>;

const knownTypes: ReadonlySet<string> = new Set([
  "user_message", "assistant_message", "reasoning", "proposed_plan", "todo_list",
  "user_input_request", "approval_request", "file_change", "command_execution", "web_search",
  "file_search", "checkpoint", "thread_created", "dynamic_tool", "compaction", "system_notice", "error", "subagent", "screen_cell", "workspace_preparation",
]);

/** Call only for decoded items: known tags must already have had their payload validated. */
export function isKnownTurnItemBody<T extends TurnItemBody>(value: T): value is T & TurnItemBodyKnown {
  return knownTypes.has(value.type);
}

export function isKnownTurnItem(value: TurnItem): value is TurnItemKnown {
  return knownTypes.has(value.type);
}
