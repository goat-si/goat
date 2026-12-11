import {
  repositoryGroupingKeyOf,
  MemoryRpcError,
  type EnvironmentId,
  type MemoryFailureCode,
  type MemoryId,
  type MemoryMoveInput,
  type MemoryMoveRequest,
  type MemoryMutationReceipt,
  type MemoryOperationId,
  type MemoryListInput,
  type MemoryPage,
  type MemoryProjectBinding,
  type MemoryScope,
  type MemorySearchInput,
  type RepositoryIdentity,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type { AsyncResult } from "effect/reactivity";
import {
  memoryHiddenSelectionLabel as hiddenSelectionLabel,
  memoryPreview,
} from "@goat2/client/memory-browsing";
import { EnvironmentRpcUnavailableError } from "./rpc/client.ts";

// Wording and limits moved to @goat2/client (Cut 3D); contract-shaped requests and the move flow stay here.
export * from "@goat2/client/memory-browsing";

/** v1 callers keep the branded memory id; the label itself is the client's. */
export function memoryHiddenSelectionLabel(memoryId: MemoryId) {
  return hiddenSelectionLabel(memoryId);
}

// Indexed phrase search works at every supported scope size, unlike bounded substring scans.
const MEMORY_SEARCH_MODE = "fts" satisfies MemorySearchInput["mode"];

/** Call only after binding lookup succeeds: a failed lookup cannot rule out an explicit key. */
export function memoryProjectScope(
  binding: Pick<MemoryProjectBinding, "projectKey" | "repositoryKey">,
  repositoryIdentity: RepositoryIdentity | null | undefined,
): MemoryScope | null {
  const projectKey =
    binding.projectKey ??
    binding.repositoryKey ??
    (repositoryIdentity
      ? { kind: "repository" as const, groupingKey: repositoryGroupingKeyOf(repositoryIdentity) }
      : null);
  return projectKey ? { kind: "project", projectKey } : null;
}

type BrowseInput = Omit<MemoryListInput, "includeQuarantined">;

export function memoryBrowseInput(input: BrowseInput) {
  return { ...input, scope: input.scope ?? { kind: "user" as const } };
}

export function memorySearchInput(input: BrowseInput, query: string): MemorySearchInput {
  return { ...memoryBrowseInput(input), query: query.trim(), mode: MEMORY_SEARCH_MODE };
}

export function memorySelectionPreview(item: import("@goat2/contracts").MemoryItem | undefined) {
  return item?.status === "active" && item.localAvailability.exposure === "visible"
    ? memoryPreview(item.payload.text)
    : undefined;
}

export function memoryForgetRequest(
  item: import("@goat2/contracts").MemoryItem,
  operationId: import("@goat2/contracts").MemoryOperationId,
): import("@goat2/contracts").MemoryForgetInput | null {
  if (item.status === "forgotten" || item.localAvailability.reasons.includes("forget_pending"))
    return null;
  return {
    memoryId: item.memoryId,
    memorySpaceId: item.memorySpaceId,
    operationId,
    expectedHeads:
      item.status === "active"
        ? [item.revision.revisionId]
        : item.status === "quarantined"
          ? [...item.conflict.heads].sort()
          : [],
  };
}

export type MemoryMoveCandidate = Omit<MemoryMoveInput, "operationId" | "toScope">;

export function memoryMoveCandidate(
  item: import("@goat2/contracts").MemoryItem,
): MemoryMoveCandidate | null {
  if (
    item.status !== "active" ||
    item.pendingSync ||
    (item.scope.kind === "thread" && !item.scopeVersion && item.revision.provenance.sourceThread) ||
    item.localAvailability.exposure !== "visible"
  )
    return null;
  return {
    memoryId: item.memoryId,
    memorySpaceId: item.memorySpaceId,
    expectedHeads: [item.revision.revisionId],
    expectedScopeVersion: item.scopeVersion ?? 0,
    fromScope: item.scope,
  };
}

function sameMemoryScope(left: MemoryScope, right: MemoryScope): boolean {
  if (left.kind === "user") return right.kind === "user";
  if (left.kind === "thread")
    return (
      right.kind === "thread" &&
      left.thread.environmentId === right.thread.environmentId &&
      left.thread.threadId === right.thread.threadId
    );
  if (right.kind !== "project") return false;
  const a = left.projectKey;
  const b = right.projectKey;
  return a.kind === "explicit"
    ? b.kind === "explicit" && a.sharedProjectId === b.sharedProjectId
    : b.kind === "repository" && a.groupingKey === b.groupingKey;
}

export function memoryMoveCandidateCurrent(
  candidate: MemoryMoveCandidate,
  items: readonly import("@goat2/contracts").MemoryItem[],
) {
  const item = items.find(({ memoryId }) => memoryId === candidate.memoryId);
  const current = item && memoryMoveCandidate(item);
  return (
    current !== null &&
    current !== undefined &&
    current.memorySpaceId === candidate.memorySpaceId &&
    current.expectedHeads[0] === candidate.expectedHeads[0] &&
    current.expectedScopeVersion === candidate.expectedScopeVersion &&
    sameMemoryScope(current.fromScope, candidate.fromScope)
  );
}

type MemoryMoveOutcome =
  | { readonly status: "moved" }
  | {
      readonly status: "uncertain";
      readonly operationId: MemoryOperationId;
      readonly receiptCheck?: "missing" | "unsupported";
    }
  | { readonly status: "stale" }
  | { readonly status: "refused"; readonly code: MemoryFailureCode | undefined };

type MemoryMoveAttempt = {
  readonly key: string;
  readonly outcome: MemoryMoveOutcome;
};
export type MemoryMoveAttempts = ReadonlyMap<MemoryId, MemoryMoveAttempt>;

export function memoryMoveRows(
  environmentId: EnvironmentId,
  candidates: readonly MemoryMoveCandidate[],
  destination: MemoryScope | undefined,
  attempts: MemoryMoveAttempts,
) {
  if (!destination) return [];
  return candidates
    .filter(({ fromScope }) => !sameMemoryScope(fromScope, destination))
    .map((input) => {
      const key = JSON.stringify([environmentId, destination, input]);
      const prior = attempts.get(input.memoryId);
      return {
        label: `Memory ${input.memoryId.slice(-8)}`,
        input: { ...input, toScope: destination },
        key,
        outcome: prior?.key === key ? prior.outcome : undefined,
      };
    });
}

type MoveRow = ReturnType<typeof memoryMoveRows>[number];
const isRpcError = Schema.is(MemoryRpcError);
const isUnavailable = Schema.is(EnvironmentRpcUnavailableError);

export function canSubmitMemoryMove({ outcome }: MoveRow, current: boolean) {
  return (
    (outcome?.status === "uncertain" && outcome.receiptCheck === undefined) ||
    (current && outcome?.status !== "moved" && outcome?.status !== "stale")
  );
}

function moveOutcome(
  result: AsyncResult.AsyncResult<MemoryMutationReceipt, unknown>,
  operationId: MemoryOperationId,
  receiptOnly: boolean,
): MemoryMoveOutcome {
  let code: MemoryFailureCode | undefined;
  if (result._tag === "Success") {
    if (result.value.outcome === "accepted")
      return result.value.pendingSync ? { status: "uncertain", operationId } : { status: "moved" };
    code = result.value.failureCode;
  } else if (result._tag === "Failure") {
    const error = Option.getOrNull(Cause.findErrorOption(result.cause));
    if (receiptOnly && isUnavailable(error) && error.reason === "move_receipt_unsupported")
      return { status: "uncertain", operationId, receiptCheck: "unsupported" };
    if (!isRpcError(error) || error.code === "hub_unavailable" || error.code === "storage_failed")
      return { status: "uncertain", operationId };
    code = error.code;
  } else return { status: "uncertain", operationId };
  if (receiptOnly && code === "move_receipt_missing")
    return { status: "uncertain", operationId, receiptCheck: "missing" };
  return code === "revision_changed" || code === "identity_mismatch"
    ? { status: "stale" }
    : { status: "refused", code };
}

export async function submitMemoryMoves(
  rows: readonly MoveRow[],
  createOperationId: () => MemoryOperationId,
  call: (
    input: MemoryMoveRequest,
  ) => Promise<AsyncResult.AsyncResult<MemoryMutationReceipt, unknown>>,
  permitted: () => boolean,
  isCurrent: (candidate: MemoryMoveCandidate) => boolean,
) {
  const attempts = new Map<MemoryId, MemoryMoveAttempt>();
  let refresh = false;
  for (const row of rows) {
    const { input, key, outcome: prior } = row;
    if (prior) attempts.set(input.memoryId, { key, outcome: prior });
    if (!permitted()) continue;
    const current = isCurrent(input);
    if (!canSubmitMemoryMove(row, current)) continue;
    const operationId = prior?.status === "uncertain" ? prior.operationId : createOperationId();
    const request = { ...input, operationId };
    const outcome = moveOutcome(
      await call(current ? request : { receiptFor: request }),
      operationId,
      !current,
    );
    attempts.set(input.memoryId, { key, outcome });
    refresh ||= outcome.status === "moved" || outcome.status === "stale";
  }
  return {
    attempts,
    refresh,
    allMoved: rows.every(({ input }) => attempts.get(input.memoryId)?.outcome.status === "moved"),
  };
}
