// The pure half of the scheduled task webhook form: draft rows and their comparison. Parsing the rows (the server's
// filter schema) and the delivery age limit stay in packages/v1/client-runtime/src/scheduledTaskWebhook.ts.

export const DEFAULT_WEBHOOK_PROMPT = "Handle this webhook:\n{{body}}";

/** The filter operators a webhook schedule accepts (the server's ScheduledTaskWebhookFilter union). */
export type WebhookFilterOp = "equals" | "notEquals" | "startsWith" | "in" | "exists";

/** A saved filter as the server returns it. */
export type WebhookFilterValue =
  | {
      readonly path: string;
      readonly op: "equals" | "notEquals" | "startsWith";
      readonly value: string;
    }
  | { readonly path: string; readonly op: "in"; readonly value: ReadonlyArray<string> }
  | { readonly path: string; readonly op: "exists" };

/**
 * One editable filter row. `in` takes a comma-separated list, which is
 * lossless because list values can't contain commas; `exists` ignores the value.
 */
export interface WebhookFilterDraft {
  /** Stable row identity for the form; never sent to the server. */
  readonly id: string;
  readonly path: string;
  readonly op: WebhookFilterOp;
  readonly value: string;
}

export const WEBHOOK_FILTER_OPS: ReadonlyArray<{
  readonly op: WebhookFilterOp;
  readonly label: string;
}> = [
  { op: "equals", label: "equals" },
  { op: "notEquals", label: "does not equal" },
  { op: "in", label: "is one of" },
  { op: "startsWith", label: "starts with" },
  { op: "exists", label: "exists" },
];

let lastWebhookFilterDraftId = 0;
const nextWebhookFilterDraftId = () => `filter-${++lastWebhookFilterDraftId}`;

export function emptyWebhookFilterDraft(): WebhookFilterDraft {
  return { id: nextWebhookFilterDraftId(), path: "", op: "equals", value: "" };
}

/** By id, so a removed row's identity never passes to the row after it. */
export function removeWebhookFilterDraft(
  drafts: ReadonlyArray<WebhookFilterDraft>,
  id: string,
): ReadonlyArray<WebhookFilterDraft> {
  return drafts.filter((draft) => draft.id !== id);
}

export function webhookFilterDrafts(
  filters: ReadonlyArray<WebhookFilterValue> | undefined,
): ReadonlyArray<WebhookFilterDraft> {
  return (filters ?? []).map((filter) => ({
    id: nextWebhookFilterDraftId(),
    path: filter.path,
    op: filter.op,
    value:
      filter.op === "exists" ? "" : filter.op === "in" ? filter.value.join(", ") : filter.value,
  }));
}

/**
 * Whether a form's filter rows differ from the ones it opened with. A save
 * leaves `filters` out unless they did, so editing only the title can't
 * overwrite filters another device changed in the meantime.
 */
export function webhookFilterDraftsChanged(
  saved: ReadonlyArray<WebhookFilterDraft>,
  current: ReadonlyArray<WebhookFilterDraft>,
): boolean {
  return (
    saved.length !== current.length ||
    saved.some(
      (filter, index) =>
        filter.path !== current[index]?.path ||
        filter.op !== current[index]?.op ||
        (filter.op !== "exists" && filter.value !== current[index]?.value),
    )
  );
}
