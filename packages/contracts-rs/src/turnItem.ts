import type { TurnItem, TurnItemBody, TurnItemBodyUnknown } from "./generated/index.ts";

/** The item variants this version understands. */
export type TurnItemBodyKnown = Exclude<TurnItemBody, TurnItemBodyUnknown>;
export type TurnItemKnown = Extract<TurnItem, { type: TurnItemBodyKnown["type"] }>;

// Every TurnItemBody tag this version decodes. The two checks below fail typecheck when the generated
// union gains a tag this list lacks (P3-S's G35 notes: `handoff` was missing, so a handoff item drew no
// row) or when the list names a tag the union doesn't have.
const KNOWN_TYPES = [
  "user_message", "assistant_message", "reasoning", "proposed_plan", "todo_list",
  "user_input_request", "approval_request", "file_change", "command_execution", "web_search",
  "file_search", "checkpoint", "thread_created", "dynamic_tool", "compaction", "handoff",
  "system_notice", "error", "subagent", "screen_cell", "workspace_preparation",
] as const satisfies readonly TurnItemBodyKnown["type"][];
type UnlistedKnownType = Exclude<TurnItemBodyKnown["type"], (typeof KNOWN_TYPES)[number]>;
export const everyKnownTurnItemTypeIsListed: [UnlistedKnownType] extends [never] ? true : UnlistedKnownType = true;

const knownTypes: ReadonlySet<string> = new Set(KNOWN_TYPES);

/** Call only for decoded items: known tags must already have had their payload validated. */
export function isKnownTurnItemBody<T extends TurnItemBody>(value: T): value is T & TurnItemBodyKnown {
  return knownTypes.has(value.type);
}

export function isKnownTurnItem(value: TurnItem): value is TurnItemKnown {
  return knownTypes.has(value.type);
}
