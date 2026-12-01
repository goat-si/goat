import * as Cause from "effect/Cause";

const DEFAULT_DECISION_ERROR_MESSAGE = "Could not send answer.";
const CONNECTION_LOST_ERROR_MESSAGE =
  "Connection lost while sending answer. Check the thread before trying again.";

function isResultUnknownError(value: unknown): boolean {
  return (
    typeof value === "object" &&
    value !== null &&
    "_tag" in value &&
    value._tag === "Goat2ResultUnknownError"
  );
}

export function liveInboxBadgeCount(input: {
  readonly demoEnabled: boolean;
  readonly demoCount: number;
  readonly summaryCount: number;
}): number {
  return Math.max(0, input.demoEnabled ? input.demoCount : input.summaryCount);
}

export function inboxQueueWaitingCount(input: {
  readonly items: ReadonlyArray<{ readonly routing: { readonly routedTo: "parent" | "person" } }>;
  readonly unlistedApprovals?: number;
}): number {
  let waiting = 0;
  for (const item of input.items) {
    if (item.routing.routedTo === "person") waiting += 1;
  }
  return waiting + Math.max(0, input.unlistedApprovals ?? 0);
}

export function decisionResponseErrorMessage(
  causeOrError: unknown,
  fallback = DEFAULT_DECISION_ERROR_MESSAGE,
): string {
  const value = Cause.isCause(causeOrError) ? Cause.squash(causeOrError) : causeOrError;
  if (isResultUnknownError(value)) {
    return CONNECTION_LOST_ERROR_MESSAGE;
  }
  if (value instanceof Error) {
    const trimmed = value.message.trim();
    if (trimmed.length > 0) return trimmed;
  }
  if (typeof value === "object" && value !== null && "message" in value) {
    const message = value.message;
    if (typeof message === "string") {
      const trimmed = message.trim();
      if (trimmed.length > 0) return trimmed;
    }
  }
  if (typeof value === "string") {
    const trimmed = value.trim();
    if (trimmed.length > 0) return trimmed;
  }
  return fallback;
}

export function formatDecisionCommandFailure(result: {
  readonly cause: Cause.Cause<unknown>;
}): string {
  const squashed = Cause.squash(result.cause);
  const message = decisionResponseErrorMessage(squashed, "");
  if (message.length > 0) return message;
  const pretty = Cause.pretty(result.cause).trim();
  return pretty.length > 0 && pretty !== "Error" ? pretty : DEFAULT_DECISION_ERROR_MESSAGE;
}
