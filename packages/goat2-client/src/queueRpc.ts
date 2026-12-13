import type { MachineRef } from "@goat2/contracts-rs";

export interface QueueCasMismatchDetails {
  readonly expectedQueueRevision: number;
  readonly currentQueueRevision: number;
}

export function isQueueRevisionMismatch(
  error: { readonly reason?: string; readonly details?: unknown } | null | undefined,
): QueueCasMismatchDetails | null {
  if (!error || error.reason !== "queue_revision_mismatch") return null;
  const details = error.details;
  if (details && typeof details === "object") {
    const rec = details as Record<string, unknown>;
    const expected = rec["expectedQueueRevision"];
    const current = rec["currentQueueRevision"];
    if (
      typeof expected === "number" &&
      Number.isSafeInteger(expected) &&
      typeof current === "number" &&
      Number.isSafeInteger(current)
    ) {
      return { expectedQueueRevision: expected, currentQueueRevision: current };
    }
  }
  return { expectedQueueRevision: 0, currentQueueRevision: 0 };
}

export function withExpectedQueueRevision<T extends Record<string, unknown>>(
  frame: T,
  expectedQueueRevision?: number | null | undefined,
): T & { readonly expectedQueueRevision?: number } {
  if (typeof expectedQueueRevision === "number" && Number.isSafeInteger(expectedQueueRevision)) {
    return { ...frame, expectedQueueRevision };
  }
  return frame;
}

export function buildHoldQueueCommand(params: {
  readonly threadId: string;
  readonly held: boolean;
  readonly expectedQueueRevision?: number | null | undefined;
  readonly machine?: MachineRef | null | undefined;
}) {
  return withExpectedQueueRevision(
    {
      type: "hold_queue" as const,
      threadId: params.threadId,
      held: params.held,
      ...(params.machine ? { machine: params.machine } : {}),
    },
    params.expectedQueueRevision,
  );
}

export function buildListQueuedCommand(params: {
  readonly threadId: string;
  readonly machine?: MachineRef | null | undefined;
}) {
  return {
    type: "list_queued" as const,
    threadId: params.threadId,
    ...(params.machine ? { machine: params.machine } : {}),
  };
}
