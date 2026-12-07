import * as Effect from "effect/Effect";
import { WritePreconditionError } from "../pr-writes.ts";

export interface MergeQueueState {
  readonly id: string;
  readonly headSha: string;
  readonly queueEnabled: boolean;
  readonly autoMergeAllowed: boolean;
  readonly queued: boolean;
}

export type MergeQueueMutation =
  | { readonly action: "enqueue"; readonly pullRequestId: string; readonly expectedHeadOid: string }
  | { readonly action: "dequeue"; readonly pullRequestId: string };

export function queueMutationFor(state: MergeQueueState, input: { readonly action: "enqueue" | "dequeue"; readonly headSha: string }): MergeQueueMutation {
  if (!state.id || !/^[0-9a-f]{40}$/u.test(input.headSha) || state.headSha !== input.headSha ||
      !state.queueEnabled || (input.action === "enqueue" && (state.queued || state.autoMergeAllowed)) ||
      (input.action === "dequeue" && !state.queued)) throw new WritePreconditionError();
  return input.action === "enqueue"
    ? { action: "enqueue", pullRequestId: state.id, expectedHeadOid: input.headSha }
    : { action: "dequeue", pullRequestId: state.id };
}

/** Recheck the head and queue state immediately before the single, non-replayed mutation. */
export function changeMergeQueue<E, F>(
  read: () => Effect.Effect<MergeQueueState, E>,
  write: (mutation: MergeQueueMutation) => Effect.Effect<void, F>,
  input: { readonly action: "enqueue" | "dequeue"; readonly headSha: string },
) {
  return Effect.gen(function* () {
    const state = yield* read();
    const mutation = yield* Effect.try({ try: () => queueMutationFor(state, input), catch: () => new WritePreconditionError() });
    yield* write(mutation);
  });
}

export function parseMergeQueueResponse(value: unknown) {
  if (!value || typeof value !== "object") return null;
  const repo = (value as { repository?: unknown }).repository;
  if (!repo || typeof repo !== "object") return null;
  const { autoMergeAllowed, pullRequest } = repo as { autoMergeAllowed?: unknown; pullRequest?: unknown };
  if (typeof autoMergeAllowed !== "boolean" || !pullRequest || typeof pullRequest !== "object") return null;
  const pr = pullRequest as { id?: unknown; headRefOid?: unknown; isMergeQueueEnabled?: unknown; mergeQueueEntry?: unknown };
  if (typeof pr.id !== "string" || !pr.id || typeof pr.headRefOid !== "string" || typeof pr.isMergeQueueEnabled !== "boolean") return null;
  const entry = pr.mergeQueueEntry;
  if (entry !== null && (!entry || typeof entry !== "object" || typeof (entry as { state?: unknown }).state !== "string" || !(entry as { state: string }).state)) return null;
  const entryState = entry === null ? null : (entry as { state: string }).state;
  return { id: pr.id, headSha: pr.headRefOid, queueEnabled: pr.isMergeQueueEnabled, autoMergeAllowed, queued: entryState !== null, entryState };
}

export function queueMutationSucceeded(value: unknown, field: "enqueuePullRequest" | "dequeuePullRequest"): boolean {
  if (!value || typeof value !== "object") return false;
  const payload = (value as Record<string, unknown>)[field];
  if (!payload || typeof payload !== "object") return false;
  const entry = (payload as { mergeQueueEntry?: unknown }).mergeQueueEntry;
  return !!entry && typeof entry === "object" && typeof (entry as { id?: unknown }).id === "string" && !!(entry as { id: string }).id;
}
