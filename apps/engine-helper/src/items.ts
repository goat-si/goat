// Builders for the TurnItems engines emit. The Rust driver adds threadId, runId, ordinal and
// providerThreadId (see ../PROTOCOL.md).
import type { HelperItem } from "./protocol.ts";

/**
 * The largest tool output an item carries, as UTF-8 bytes of its JSON string: the store's read bound,
 * goat2_contracts::limits::TOOL_OUTPUT_READ_MAX_BYTES (crates/goat2-contracts/src/limits.rs, lane E
 * slice 1 f523012c5ed). The helper cannot import the Rust constant; the goat2-engine-sdk test
 * helper_output_limit.rs fails when the two differ. Up to it the output goes whole and uncut,
 * command and tool alike: the store reads all of it through the secret rules, then makes the one cut
 * (a command keeps its end as v1 CommandOutputHub.ts:85-101, a tool its start as v1
 * WireProjection.ts truncateDetail). A cut here could start inside a quoted secret and hide it from
 * those rules (lane E, 2026-12-01).
 */
export const TOOL_OUTPUT_READ_MAX_BYTES = 64 * 1024 * 1024;

/**
 * The output fields for a finished tool: the whole output, or, over the bound, none and
 * `outputOmitted: true` (as the store does over its bound). Measured as the JSON-encoded string, so
 * the item line stays within the driver's record limit however the text escapes.
 */
export function toolOutputFields(text: string | undefined, maxBytes = TOOL_OUTPUT_READ_MAX_BYTES): { output?: string; outputOmitted?: true } {
  if (text === undefined || text.length === 0) return {};
  if (text.length * 6 + 2 > maxBytes && Buffer.byteLength(JSON.stringify(text), "utf8") > maxBytes) return { outputOmitted: true };
  return { output: text };
}

/** As {@link toolOutputFields} for a tool's JSON result (MCP content): whole, or omitted over the bound. */
export function toolValueFields<T>(value: T | undefined, maxBytes = TOOL_OUTPUT_READ_MAX_BYTES): { output?: T; outputOmitted?: true } {
  if (value === undefined) return {};
  const json = JSON.stringify(value);
  if (json !== undefined && json.length * 3 > maxBytes && Buffer.byteLength(json, "utf8") > maxBytes) return { outputOmitted: true };
  return { output: value };
}

type Item<T extends HelperItem["type"]> = Extract<HelperItem, { type: T }>;
type BodyOf<T extends HelperItem["type"]> = Omit<
  Item<T>,
  | "id"
  | "providerTurnId"
  | "nativeItemRef"
  | "parentItemId"
  | "status"
  | "title"
  | "startedAt"
  | "completedAt"
  | "updatedAt"
  | "type"
>;

export interface ItemBase {
  readonly id: string;
  readonly turnId: string;
  /** The engine's driver slug for `nativeItemRef.driver` (v1 ProviderDriverKind). */
  readonly driver: string;
  /** The engine's own id for this item, when it has one. */
  readonly nativeId?: string | null;
  readonly strength?: "strong" | "weak" | "none";
  readonly parentItemId?: string | null;
  readonly status?: HelperItem["status"];
  readonly title?: string | null;
  readonly startedAt?: string | null;
  readonly completedAt?: string | null;
  readonly now: string;
}

export function item<T extends HelperItem["type"]>(base: ItemBase, type: T, body: BodyOf<T>): HelperItem {
  const nativeId = base.nativeId ?? null;
  return {
    id: base.id,
    providerTurnId: base.turnId,
    nativeItemRef: {
      driver: base.driver,
      nativeId,
      strength: base.strength ?? (nativeId === null ? "none" : "strong"),
    },
    parentItemId: base.parentItemId ?? null,
    status: base.status ?? "completed",
    title: base.title ?? null,
    startedAt: base.startedAt ?? null,
    completedAt: base.completedAt ?? base.now,
    updatedAt: base.now,
    type,
    ...body,
  } as HelperItem;
}

export function assistantMessage(base: ItemBase, text: string, messageId?: string): HelperItem {
  return item(base, "assistant_message", {
    messageId: messageId ?? base.id,
    text,
    streaming: false,
  } as BodyOf<"assistant_message">);
}

export function reasoning(base: ItemBase, text: string): HelperItem {
  return item(base, "reasoning", { text, streaming: false } as BodyOf<"reasoning">);
}

export function systemNotice(
  base: ItemBase,
  message: string,
  severity?: "info" | "warning" | "error",
): HelperItem {
  return item(base, "system_notice", {
    message,
    ...(severity === undefined ? {} : { severity }),
  } as BodyOf<"system_notice">);
}

export function errorItem(
  base: ItemBase,
  message: string,
  failureClass: "usage_limit" | "provider_error" | "transport_error" | "permission_error" | "validation_error" | "unknown" = "provider_error",
): HelperItem {
  return item(base, "error", {
    failure: { class: failureClass, message, code: null, retryable: null },
  } as BodyOf<"error">);
}
