import {
  MAX_WEBHOOK_DELIVERY_AGE_MINUTES,
  MAX_WEBHOOK_FILTERS,
  ScheduledTaskWebhookFilter,
  type ScheduledTaskWebhookFilterOp,
} from "@goat2/contracts";
import type { WebhookFilterDraft, WebhookFilterOp } from "@goat2/client/scheduled-task-webhook";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

// Draft rows moved to @goat2/client (Cut 3D); the server's schema and limits stay here.
export * from "@goat2/client/scheduled-task-webhook";

// The client's operator list must name exactly the server's operators.
type SameOps<A, B> = [A] extends [B] ? ([B] extends [A] ? true : never) : never;
const webhookFilterOpsMatch: SameOps<WebhookFilterOp, ScheduledTaskWebhookFilterOp> = true;
void webhookFilterOpsMatch;

/** Blank means "no limit"; undefined means the input is not a valid limit, which blocks saving. */
export function parseMaxDeliveryAge(value: string): number | null | undefined {
  if (value.trim() === "") return null;
  const minutes = Number(value.trim());
  return Number.isInteger(minutes) && minutes > 0 && minutes <= MAX_WEBHOOK_DELIVERY_AGE_MINUTES
    ? minutes
    : undefined;
}

const decodeFilter = Schema.decodeUnknownOption(ScheduledTaskWebhookFilter);

/**
 * Checks each row with the server's own schema, so a draft that parses here
 * also saves. The error names the first row that would not.
 */
export function parseWebhookFilterDrafts(
  drafts: ReadonlyArray<WebhookFilterDraft>,
  messages?: {
    readonly limit: (max: number) => string;
    readonly invalid: (number: number, op: ScheduledTaskWebhookFilterOp) => string;
  },
): { readonly filters: ReadonlyArray<ScheduledTaskWebhookFilter> } | { readonly error: string } {
  if (drafts.length > MAX_WEBHOOK_FILTERS) {
    return {
      error: messages?.limit(MAX_WEBHOOK_FILTERS) ?? `Use at most ${MAX_WEBHOOK_FILTERS} filters.`,
    };
  }
  const filters: ScheduledTaskWebhookFilter[] = [];
  for (const [index, draft] of drafts.entries()) {
    const path = draft.path.trim();
    const filter = decodeFilter(
      draft.op === "exists"
        ? { path, op: draft.op }
        : draft.op === "in"
          ? {
              path,
              op: draft.op,
              value: draft.value
                .split(",")
                .map((item) => item.trim())
                .filter((item) => item !== ""),
            }
          : { path, op: draft.op, value: draft.value },
    );
    if (Option.isNone(filter)) {
      return {
        error:
          messages?.invalid(index + 1, draft.op) ??
          `Filter ${index + 1} needs a path under body, headers or query${
            draft.op === "exists"
              ? "."
              : draft.op === "in"
                ? ", and at least one value."
                : ", and a value."
          }`,
      };
    }
    filters.push(filter.value);
  }
  return { filters };
}
