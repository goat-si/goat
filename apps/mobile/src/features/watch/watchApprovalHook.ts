export type WatchApprovalDecision = "approve" | "deny";

export interface WatchApprovalReply {
  readonly v: 1;
  readonly approvalId: string;
  readonly actionToken: string;
  readonly decision: WatchApprovalDecision;
  readonly environmentId: string;
  readonly threadId: string;
  readonly nonce: string;
  readonly issuedAtMs: number;
}

export type WatchApprovalReplyOutcome =
  | { readonly status: "applied"; readonly approvalId: string; readonly decision: WatchApprovalDecision }
  | { readonly status: "duplicate"; readonly approvalId: string }
  | { readonly status: "rejected_invalid"; readonly reason: string }
  | { readonly status: "rejected_expired"; readonly approvalId: string }
  /** Another device or the agent settled the request first (first reply wins): final, never redelivered. */
  | { readonly status: "closed"; readonly approvalId: string }
  | { readonly status: "failed"; readonly approvalId: string; readonly error: unknown };

/** Thrown by `onApprovalDecision` when the machine says the request is no longer open. */
export class WatchApprovalClosedError extends Error {
  constructor() {
    super("This request is no longer open.");
    this.name = "WatchApprovalClosedError";
  }
}

export interface WatchApprovalReplyHookDeps {
  readonly now?: () => number;
  readonly maxTokenAgeMs?: number;
  readonly maxTrackedTokens?: number;
  readonly onApprovalDecision: (reply: WatchApprovalReply) => Promise<void>;
}

export interface WatchApprovalReplyHook {
  readonly handleReply: (raw: unknown) => Promise<WatchApprovalReplyOutcome>;
  readonly hasApplied: (actionToken: string) => boolean;
}

const DEFAULT_MAX_TOKEN_AGE_MS = 10 * 60 * 1_000;
const DEFAULT_MAX_TRACKED_TOKENS = 256;
const MAX_FIELD_LEN = 256;

function nonEmptyString(value: unknown): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > MAX_FIELD_LEN) return null;
  return trimmed;
}

export function decodeWatchApprovalReply(raw: unknown): WatchApprovalReply | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const record = raw as Record<string, unknown>;
  if (record.v !== 1 && record.v !== "1") return null;
  const approvalId = nonEmptyString(record.approvalId);
  const actionToken = nonEmptyString(record.actionToken);
  const environmentId = nonEmptyString(record.environmentId);
  const threadId = nonEmptyString(record.threadId);
  const nonce = nonEmptyString(record.nonce);
  const decision = record.decision;
  const issuedAtMs = record.issuedAtMs;

  if (
    approvalId === null ||
    actionToken === null ||
    environmentId === null ||
    threadId === null ||
    nonce === null
  ) {
    return null;
  }
  if (decision !== "approve" && decision !== "deny") return null;
  if (typeof issuedAtMs !== "number" || !Number.isFinite(issuedAtMs) || issuedAtMs <= 0) {
    return null;
  }

  return {
    v: 1,
    approvalId,
    actionToken,
    decision,
    environmentId,
    threadId,
    nonce,
    issuedAtMs,
  };
}

/**
 * Idempotent approval reply hook for WatchConnectivity `transferUserInfo` / `sendMessage`.
 * Guarantees at-most-once execution per `actionToken` even under concurrent or retried Watch deliveries,
 * while allowing retries after transient handler failures.
 */
export function createWatchApprovalReplyHook(
  deps: WatchApprovalReplyHookDeps,
): WatchApprovalReplyHook {
  const now = deps.now ?? Date.now;
  const maxTokenAgeMs = deps.maxTokenAgeMs ?? DEFAULT_MAX_TOKEN_AGE_MS;
  const maxTrackedTokens = Math.max(16, deps.maxTrackedTokens ?? DEFAULT_MAX_TRACKED_TOKENS);

  const appliedTokens = new Map<string, number>();
  const inFlightTokens = new Map<string, Promise<WatchApprovalReplyOutcome>>();

  const pruneApplied = () => {
    while (appliedTokens.size > maxTrackedTokens) {
      const oldestKey = appliedTokens.keys().next().value;
      if (oldestKey === undefined) break;
      appliedTokens.delete(oldestKey);
    }
  };

  const tokenKey = (reply: WatchApprovalReply): string => reply.actionToken;

  const handleReply = async (raw: unknown): Promise<WatchApprovalReplyOutcome> => {
    const reply = decodeWatchApprovalReply(raw);
    if (reply === null) {
      return { status: "rejected_invalid", reason: "malformed_watch_approval_reply" };
    }

    const currentMs = now();
    if (currentMs - reply.issuedAtMs > maxTokenAgeMs || reply.issuedAtMs - currentMs > 60_000) {
      return { status: "rejected_expired", approvalId: reply.approvalId };
    }

    const key = tokenKey(reply);
    if (appliedTokens.has(key)) {
      return { status: "duplicate", approvalId: reply.approvalId };
    }

    const inFlight = inFlightTokens.get(key);
    if (inFlight !== undefined) {
      const outcome = await inFlight;
      return outcome.status === "applied"
        ? { status: "duplicate", approvalId: reply.approvalId }
        : outcome;
    }

    let settled = false;
    const execution = (async (): Promise<WatchApprovalReplyOutcome> => {
      try {
        // Yield once so `inFlightTokens.set(key, execution)` always runs before `onApprovalDecision`
        // (guards against both synchronous throws and synchronous re-entrancy).
        await Promise.resolve();
        await deps.onApprovalDecision(reply);
        appliedTokens.set(key, now());
        pruneApplied();
        return { status: "applied", approvalId: reply.approvalId, decision: reply.decision };
      } catch (error: unknown) {
        if (error instanceof WatchApprovalClosedError) {
          // Final like an applied answer: a redelivered reply is a duplicate, not a new attempt.
          appliedTokens.set(key, now());
          pruneApplied();
          return { status: "closed", approvalId: reply.approvalId };
        }
        return { status: "failed", approvalId: reply.approvalId, error };
      } finally {
        settled = true;
        inFlightTokens.delete(key);
      }
    })();

    if (!settled) {
      inFlightTokens.set(key, execution);
    }
    return execution;
  };

  const hasApplied = (actionToken: string): boolean => appliedTokens.has(actionToken);

  return { handleReply, hasApplied };
}
