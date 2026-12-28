/**
 * Granular browser credential locator diagnostics, non-secret submission diagnostics,
 * and bounded pre-release retry policy shared across browser automation surfaces.
 *
 * Security invariant: no credential values, usernames, passwords, OTPs, or cookies
 * are ever accepted or stored in any diagnostic structure in this module.
 *
 * @module authDiagnostics
 */

export const SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION = 1 as const;

export const MAX_AUTH_LOCATOR_AUTO_RETRIES = 1 as const;

export type SimpleLocatorErrorReason =
  | "element_not_found"
  | "unsupported_frame"
  | "field_type_mismatch"
  | "field_invalid"
  | "field_not_editable"
  | "submit_invalid";

export type LocatorErrorReason = "not_user_visible" | SimpleLocatorErrorReason;

export type LocatorError =
  | { readonly field_id: string; readonly reason: "not_user_visible" }
  | { readonly reason: SimpleLocatorErrorReason };

export type SubmissionMode = "ordinary" | "private";

export type SubmissionPhase =
  | "prompt"
  | "settled"
  | "filling"
  | "before_submit"
  | "submitting";

export type SubmissionRejectionReason =
  | "request_url_invalid"
  | "request_scheme"
  | "request_origin"
  | "paused_iframe"
  | "iframe_origin"
  | "child_frame_origin";

export type SubmissionAttemptOutcome = "ok" | "rejected" | "retry_scheduled";

export interface SubmissionAttemptEvent {
  readonly phase: SubmissionPhase;
  readonly outcome: SubmissionAttemptOutcome;
  readonly rejection?: SubmissionRejectionReason;
  readonly locator_error?: LocatorError;
}

export interface SubmissionDiagnostics {
  readonly schema_version: typeof SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION;
  readonly request_id: string;
  readonly submission_mode: SubmissionMode;
  readonly attempt_events: ReadonlyArray<SubmissionAttemptEvent>;
  readonly first_rejection: SubmissionRejectionReason | null;
  readonly terminal_rejection: SubmissionRejectionReason | null;
}

export interface AuthRetryState {
  readonly retryCount: number;
  readonly locatorError: LocatorError | null;
  readonly credentialReleased: boolean;
  readonly submitStarted: boolean;
  readonly originChanged: boolean;
}

export interface AuthRetryDecision {
  readonly allowed: boolean;
  readonly denialReason?:
    | "retry_budget_exhausted"
    | "no_locator_error"
    | "credential_already_released"
    | "submit_already_started"
    | "origin_changed";
}

const SIMPLE_LOCATOR_REASONS: ReadonlySet<string> = new Set<SimpleLocatorErrorReason>([
  "element_not_found",
  "unsupported_frame",
  "field_type_mismatch",
  "field_invalid",
  "field_not_editable",
  "submit_invalid",
]);

/** Validates that a candidate object strictly conforms to the LocatorError union shape. */
export function isValidLocatorError(value: unknown): value is LocatorError {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return false;
  }
  const record = value as Record<string, unknown>;
  const keys = Object.keys(record);
  const reason = record["reason"];
  if (reason === "not_user_visible") {
    const fieldId = record["field_id"];
    return keys.length === 2 && typeof fieldId === "string" && fieldId.length > 0;
  }
  if (typeof reason === "string" && SIMPLE_LOCATOR_REASONS.has(reason)) {
    return keys.length === 1;
  }
  return false;
}

/**
 * Enforces the browser auth automatic retry invariant:
 * - Allow at most 1 automatic retry with fresh element indices ONLY when `locator_error`
 *   occurred prior to credential release.
 * - NEVER auto-resubmit after `credentialReleased`, `submitStarted`, or `originChanged`.
 */
export function canAutoRetryCredentialFill(state: AuthRetryState): AuthRetryDecision {
  if (state.submitStarted) {
    return { allowed: false, denialReason: "submit_already_started" };
  }
  if (state.originChanged) {
    return { allowed: false, denialReason: "origin_changed" };
  }
  if (state.credentialReleased) {
    return { allowed: false, denialReason: "credential_already_released" };
  }
  if (state.locatorError === null) {
    return { allowed: false, denialReason: "no_locator_error" };
  }
  if (state.retryCount >= MAX_AUTH_LOCATOR_AUTO_RETRIES) {
    return { allowed: false, denialReason: "retry_budget_exhausted" };
  }
  return { allowed: true };
}

export interface FillOriginCheckInput {
  readonly requestUrl: string;
  readonly expectedOrigin: string;
  readonly isIframe?: boolean;
  readonly isChildFrame?: boolean;
  readonly iframePaused?: boolean;
  readonly iframeOrigin?: string | null;
}

function normalizeHttpOrigin(raw: string): string | null {
  try {
    const parsed = new URL(raw);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return null;
    }
    return parsed.origin;
  } catch {
    return null;
  }
}

/**
 * Classifies URL, scheme, origin, and iframe context rejections for credential fill requests
 * into the canonical non-secret `SubmissionRejectionReason` taxonomy.
 */
export function classifyFillOriginRejection(
  input: FillOriginCheckInput,
): SubmissionRejectionReason | null {
  let parsed: URL;
  try {
    parsed = new URL(input.requestUrl);
  } catch {
    return "request_url_invalid";
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return "request_scheme";
  }
  const expected = normalizeHttpOrigin(input.expectedOrigin);
  if (expected === null || parsed.origin !== expected) {
    return "request_origin";
  }
  if (input.isIframe) {
    if (input.iframePaused) {
      return "paused_iframe";
    }
    const frameOrigin = input.iframeOrigin ? normalizeHttpOrigin(input.iframeOrigin) : null;
    if (frameOrigin === null || frameOrigin !== expected) {
      return input.isChildFrame ? "child_frame_origin" : "iframe_origin";
    }
  }
  return null;
}

/** Ordered non-secret builder for `SubmissionDiagnostics` (schema_version: 1). */
export class SubmissionDiagnosticsBuilder {
  readonly #requestId: string;
  readonly #submissionMode: SubmissionMode;
  readonly #events: SubmissionAttemptEvent[] = [];
  #firstRejection: SubmissionRejectionReason | null = null;
  #terminalRejection: SubmissionRejectionReason | null = null;

  constructor(requestId: string, submissionMode: SubmissionMode = "ordinary") {
    this.#requestId = requestId;
    this.#submissionMode = submissionMode;
  }

  record(
    phase: SubmissionPhase,
    outcome: SubmissionAttemptOutcome,
    extra?: {
      readonly rejection?: SubmissionRejectionReason;
      readonly locator_error?: LocatorError;
    },
  ): void {
    const event: SubmissionAttemptEvent = {
      phase,
      outcome,
      ...(extra?.rejection !== undefined ? { rejection: extra.rejection } : {}),
      ...(extra?.locator_error !== undefined ? { locator_error: extra.locator_error } : {}),
    };
    this.#events.push(event);
    if (extra?.rejection !== undefined) {
      if (this.#firstRejection === null) {
        this.#firstRejection = extra.rejection;
      }
      if (outcome === "rejected") {
        this.#terminalRejection = extra.rejection;
      }
    } else if (outcome === "ok") {
      this.#terminalRejection = null;
    }
  }

  build(): SubmissionDiagnostics {
    return {
      schema_version: SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION,
      request_id: this.#requestId,
      submission_mode: this.#submissionMode,
      attempt_events: [...this.#events],
      first_rejection: this.#firstRejection,
      terminal_rejection: this.#terminalRejection,
    };
  }
}
