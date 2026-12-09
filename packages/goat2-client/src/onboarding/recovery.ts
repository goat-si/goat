// Crash / reload / backgrounding checkpoint persistence and anti-trap live-state reconciliation
// across the full onboarding-through-connection journey. Pure, zero-dependency, Hermes-safe.

import type { OnboardingChecklistStepId } from "./checklist.ts";
import { sanitizeOnboardingDraftText } from "./redact.ts";

export type OnboardingJourneyStage =
  | "auth"
  | "identity"
  | "providers"
  | "pair"
  | "verify_connection"
  | "complete";

export interface OnboardingSafeDraft {
  readonly machineLabel?: string | undefined;
  readonly hostHint?: string | undefined;
  readonly selectedProviderId?: string | undefined;
  readonly skippedSteps?: ReadonlyArray<OnboardingChecklistStepId> | undefined;
}

export interface OnboardingCheckpoint {
  readonly version: 1;
  readonly surface: "web" | "mobile";
  readonly stage: OnboardingJourneyStage;
  readonly updatedAtMs: number;
  readonly restoreAttempts: number;
  readonly lastSessionId: string | null;
  readonly draft: OnboardingSafeDraft;
}

/** Tri-state live truth (`null` = still hydrating on cold boot; never wipe a draft on `null`). */
export interface OnboardingLiveTruth {
  readonly signedIn: boolean | null;
  readonly accountSkipped: boolean | null;
  readonly identityConfirmed: boolean | null;
  readonly hasConnectedProvider: boolean | null;
  readonly pairedCount: number | null;
  readonly liveConnected: boolean | null;
  readonly onboardingCompleted: boolean | null;
}

export type OnboardingRecoveryAction =
  | "none"
  | "hold"
  | "resume"
  | "advance"
  | "clear_complete"
  | "reset_stale"
  | "escape_hatch";

export type OnboardingRecoveryReason =
  | "no_checkpoint"
  | "hydrating"
  | "valid_resume"
  | "step_already_satisfied"
  | "already_completed"
  | "already_connected"
  | "expired"
  | "clock_skew"
  | "corrupt"
  | "repeated_crash";

export interface OnboardingRecoveryDecision {
  readonly action: OnboardingRecoveryAction;
  readonly resolvedStage: OnboardingJourneyStage;
  readonly reason: OnboardingRecoveryReason;
  readonly draft: OnboardingSafeDraft;
  readonly shouldClearCheckpoint: boolean;
}

const VALID_STAGES = new Set<OnboardingJourneyStage>([
  "auth",
  "identity",
  "providers",
  "pair",
  "verify_connection",
  "complete",
]);

const VALID_STEPS = new Set<OnboardingChecklistStepId>([
  "account",
  "providers",
  "pair_machine",
  "verify_connection",
  "notifications",
  "computer_use",
]);

const CHECKPOINT_MAX_AGE_MS = 24 * 60 * 60 * 1000;
const CLOCK_SKEW_TOLERANCE_MS = 5 * 60 * 1000;
const ESCAPE_HATCH_ATTEMPT_THRESHOLD = 3;
const MAX_CHECKPOINT_JSON_CHARS = 4_096;

function sanitizeDraft(input: unknown): OnboardingSafeDraft {
  if (!input || typeof input !== "object" || Array.isArray(input)) return {};
  const obj = input as Record<string, unknown>;
  const machineLabel =
    typeof obj["machineLabel"] === "string" ? sanitizeOnboardingDraftText(obj["machineLabel"]) : undefined;
  const hostHint =
    typeof obj["hostHint"] === "string" ? sanitizeOnboardingDraftText(obj["hostHint"]) : undefined;
  const selectedProviderId =
    typeof obj["selectedProviderId"] === "string" && /^[A-Za-z0-9._-]{1,64}$/.test(obj["selectedProviderId"].trim())
      ? obj["selectedProviderId"].trim()
      : undefined;
  const skippedSteps = Array.isArray(obj["skippedSteps"])
    ? obj["skippedSteps"].filter(
        (step): step is OnboardingChecklistStepId =>
          typeof step === "string" && VALID_STEPS.has(step as OnboardingChecklistStepId),
      )
    : undefined;
  return {
    ...(machineLabel !== undefined ? { machineLabel } : {}),
    ...(hostHint !== undefined ? { hostHint } : {}),
    ...(selectedProviderId !== undefined ? { selectedProviderId } : {}),
    ...(skippedSteps && skippedSteps.length > 0 ? { skippedSteps: [...new Set(skippedSteps)] } : {}),
  };
}

/** Serializes a checkpoint after stripping any non-whitelisted or secret-looking draft fields. */
export function serializeOnboardingCheckpoint(checkpoint: OnboardingCheckpoint): string {
  const safe: OnboardingCheckpoint = {
    version: 1,
    surface: checkpoint.surface,
    stage: checkpoint.stage,
    updatedAtMs: Number.isFinite(checkpoint.updatedAtMs) ? Math.floor(checkpoint.updatedAtMs) : 0,
    restoreAttempts: Math.max(0, Math.min(99, Math.floor(checkpoint.restoreAttempts))),
    lastSessionId:
      typeof checkpoint.lastSessionId === "string" && checkpoint.lastSessionId.trim().length > 0
        ? checkpoint.lastSessionId.trim().slice(0, 64)
        : null,
    draft: sanitizeDraft(checkpoint.draft),
  };
  return JSON.stringify(safe);
}

/** Parses and validates a persisted checkpoint; returns null on malformed, oversized, or unknown versions. */
export function parseOnboardingCheckpoint(raw: string | null | undefined): OnboardingCheckpoint | null {
  if (typeof raw !== "string" || raw.length === 0 || raw.length > MAX_CHECKPOINT_JSON_CHARS) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return null;
  const obj = parsed as Record<string, unknown>;
  if (obj["version"] !== 1) return null;
  const surface = obj["surface"];
  if (surface !== "web" && surface !== "mobile") return null;
  const stage = obj["stage"];
  if (typeof stage !== "string" || !VALID_STAGES.has(stage as OnboardingJourneyStage)) return null;
  const updatedAtMs = obj["updatedAtMs"];
  if (typeof updatedAtMs !== "number" || !Number.isFinite(updatedAtMs) || updatedAtMs <= 0) return null;
  const restoreAttemptsRaw = obj["restoreAttempts"];
  const restoreAttempts =
    typeof restoreAttemptsRaw === "number" && Number.isFinite(restoreAttemptsRaw) && restoreAttemptsRaw >= 0
      ? Math.min(99, Math.floor(restoreAttemptsRaw))
      : 0;
  const lastSessionIdRaw = obj["lastSessionId"];
  const lastSessionId =
    typeof lastSessionIdRaw === "string" && lastSessionIdRaw.trim().length > 0
      ? lastSessionIdRaw.trim().slice(0, 64)
      : null;
  return {
    version: 1,
    surface,
    stage: stage as OnboardingJourneyStage,
    updatedAtMs,
    restoreAttempts,
    lastSessionId,
    draft: sanitizeDraft(obj["draft"]),
  };
}

/** Idempotently records a cold-boot resume attempt once per sessionId (StrictMode-safe). */
export function recordCheckpointLaunchAttempt(
  checkpoint: OnboardingCheckpoint,
  sessionId: string,
  nowMs: number,
): OnboardingCheckpoint {
  const normalizedSession = sessionId.trim().slice(0, 64);
  if (!normalizedSession || checkpoint.lastSessionId === normalizedSession) return checkpoint;
  return {
    ...checkpoint,
    updatedAtMs: Number.isFinite(nowMs) && nowMs > 0 ? Math.floor(nowMs) : checkpoint.updatedAtMs,
    restoreAttempts: Math.min(99, checkpoint.restoreAttempts + 1),
    lastSessionId: normalizedSession,
  };
}

function nextSatisfiedStage(
  surface: "web" | "mobile",
  stage: OnboardingJourneyStage,
  truth: OnboardingLiveTruth,
): OnboardingJourneyStage | "hydrating" {
  let current: OnboardingJourneyStage = stage;
  for (let step = 0; step < 6; step++) {
    if (current === "complete") return "complete";
    if (current === "auth") {
      if (truth.signedIn === true || truth.accountSkipped === true) {
        current = surface === "mobile" ? "pair" : "identity";
        continue;
      }
      if (truth.signedIn === null || truth.accountSkipped === null) return "hydrating";
      return "auth";
    }
    if (current === "identity") {
      if (truth.identityConfirmed === null) return "hydrating";
      if (truth.identityConfirmed === true) {
        current = "providers";
        continue;
      }
      return "identity";
    }
    if (current === "providers") {
      if (truth.hasConnectedProvider === null) return "hydrating";
      if (truth.hasConnectedProvider === true) {
        current = "pair";
        continue;
      }
      return "providers";
    }
    if (current === "pair") {
      if (truth.pairedCount === null) return "hydrating";
      if (truth.pairedCount >= 1) {
        current = truth.liveConnected === true ? "complete" : "verify_connection";
        continue;
      }
      return "pair";
    }
    if (current === "verify_connection") {
      if (truth.liveConnected === null) return "hydrating";
      if (truth.liveConnected === true) return "complete";
      return "verify_connection";
    }
  }
  return current;
}

/**
 * Reconciles a persisted mid-onboarding checkpoint against live observed state so reload/crash
 * recovery never traps a user who already signed in, paired, connected, or completed setup.
 */
export function reconcileOnboardingCheckpoint(
  checkpoint: OnboardingCheckpoint | null,
  truth: OnboardingLiveTruth,
  nowMs: number,
): OnboardingRecoveryDecision {
  if (!checkpoint) {
    return {
      action: "none",
      resolvedStage: "complete",
      reason: "no_checkpoint",
      draft: {},
      shouldClearCheckpoint: false,
    };
  }

  if (checkpoint.stage === "complete" || truth.onboardingCompleted === true) {
    return {
      action: "clear_complete",
      resolvedStage: "complete",
      reason: "already_completed",
      draft: {},
      shouldClearCheckpoint: true,
    };
  }

  if (
    checkpoint.surface === "mobile" &&
    truth.liveConnected === true &&
    (checkpoint.stage === "pair" || checkpoint.stage === "verify_connection")
  ) {
    return {
      action: "clear_complete",
      resolvedStage: "complete",
      reason: "already_connected",
      draft: {},
      shouldClearCheckpoint: true,
    };
  }

  if (!Number.isFinite(nowMs) || nowMs <= 0) {
    return {
      action: "hold",
      resolvedStage: checkpoint.stage,
      reason: "hydrating",
      draft: checkpoint.draft,
      shouldClearCheckpoint: false,
    };
  }

  const futureSkewMs = checkpoint.updatedAtMs - nowMs;
  if (futureSkewMs > CLOCK_SKEW_TOLERANCE_MS) {
    return {
      action: "reset_stale",
      resolvedStage: "complete",
      reason: "clock_skew",
      draft: {},
      shouldClearCheckpoint: true,
    };
  }

  const ageMs = nowMs - checkpoint.updatedAtMs;
  if (ageMs > CHECKPOINT_MAX_AGE_MS) {
    return {
      action: "reset_stale",
      resolvedStage: "complete",
      reason: "expired",
      draft: {},
      shouldClearCheckpoint: true,
    };
  }

  const resolved = nextSatisfiedStage(checkpoint.surface, checkpoint.stage, truth);
  if (resolved === "hydrating") {
    return {
      action: "hold",
      resolvedStage: checkpoint.stage,
      reason: "hydrating",
      draft: checkpoint.draft,
      shouldClearCheckpoint: false,
    };
  }

  if (resolved === "complete") {
    return {
      action: "clear_complete",
      resolvedStage: "complete",
      reason: "already_connected",
      draft: {},
      shouldClearCheckpoint: true,
    };
  }

  if (resolved !== checkpoint.stage) {
    return {
      action: "advance",
      resolvedStage: resolved,
      reason: "step_already_satisfied",
      draft: checkpoint.draft,
      shouldClearCheckpoint: false,
    };
  }

  if (checkpoint.restoreAttempts >= ESCAPE_HATCH_ATTEMPT_THRESHOLD) {
    return {
      action: "escape_hatch",
      resolvedStage: resolved,
      reason: "repeated_crash",
      draft: checkpoint.draft,
      shouldClearCheckpoint: false,
    };
  }

  return {
    action: "resume",
    resolvedStage: resolved,
    reason: "valid_resume",
    draft: checkpoint.draft,
    shouldClearCheckpoint: false,
  };
}
