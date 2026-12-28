// Credential fill preflight, granular locator_error classification, non-secret submission_diagnostics,
// and bounded max-1 pre-release retry helper for ScreenTabExtras.ts.
import {
  SubmissionDiagnosticsBuilder,
  canAutoRetryCredentialFill,
  classifyFillOriginRejection,
  isValidLocatorError,
  type LocatorError,
  type SubmissionDiagnostics,
  type SubmissionMode,
  type SubmissionRejectionReason,
} from "@goat2/browser-core";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { isRefusal, parseTarget, refused, resolveTargetNode, type ScreenTabOutcome } from "./ScreenTabVerify.ts";

export interface ResolvedFillNode {
  readonly backendNodeId?: number;
  readonly frameId?: string;
}

function parseSubmissionMode(raw: unknown): SubmissionMode {
  return raw === "private" ? "private" : "ordinary";
}

function mapPreReleaseLocatorError(reason: string): LocatorError | null {
  switch (reason) {
    case "stale_reference":
    case "field_mismatch":
    case "element_not_found":
      return { reason: "element_not_found" };
    case "unsupported_frame":
    case "unsupported_oopif_upload":
      return { reason: "unsupported_frame" };
    case "field_type_mismatch":
      return { reason: "field_type_mismatch" };
    case "field_invalid":
      return { reason: "field_invalid" };
    case "field_not_editable":
      return { reason: "field_not_editable" };
    case "submit_invalid":
      return { reason: "submit_invalid" };
    default:
      return null;
  }
}

function mapPostReleaseLocatorError(reason: string): LocatorError | null {
  switch (reason) {
    case "field_mismatch":
    case "field_type_mismatch":
      return { reason: "field_type_mismatch" };
    case "field_not_editable":
      return { reason: "field_not_editable" };
    case "field_invalid":
      return { reason: "field_invalid" };
    case "submit_invalid":
      return { reason: "submit_invalid" };
    case "unsupported_frame":
      return { reason: "unsupported_frame" };
    default:
      return null;
  }
}

async function resolveOptionalFillNodeOnce(
  port: AutomationPort,
  tabRef: AgentTabRef,
  rawTarget: unknown,
): Promise<ResolvedFillNode | ScreenTabOutcome> {
  if (rawTarget === undefined) return {};
  const target = parseTarget(rawTarget);
  if (!target || target.kind === "point") return refused("params_not_allowed");
  const resolved = await resolveTargetNode(port, tabRef, target);
  if ("kind" in resolved) return resolved;
  return {
    backendNodeId: resolved.backendNodeId,
    ...(resolved.frameId !== undefined ? { frameId: resolved.frameId } : {}),
  };
}

function targetNamesChildFrame(rawTarget: unknown): boolean {
  if (typeof rawTarget !== "object" || rawTarget === null || Array.isArray(rawTarget)) return false;
  const obj = rawTarget as Record<string, unknown>;
  if (obj["kind"] !== "ref") return false;
  const elRef = obj["elementRef"];
  if (typeof elRef !== "object" || elRef === null || Array.isArray(elRef)) return false;
  const frameId = (elRef as Record<string, unknown>)["frameId"];
  return typeof frameId === "string" && frameId.length > 0 && frameId !== "main";
}

async function checkTabOriginRejection(
  port: AutomationPort,
  tabRef: AgentTabRef,
  expectedOrigin: string,
  rawTarget: unknown,
): Promise<SubmissionRejectionReason | null> {
  // Cross-origin child frames carry their own frame origin, verified inside the isolated world.
  if (targetNamesChildFrame(rawTarget)) {
    return null;
  }
  if (typeof port.tabStatus !== "function") {
    return null;
  }
  const status = await port.tabStatus(tabRef);
  if (isRefusal(status)) {
    // Fail closed when live tab origin cannot be verified.
    return "request_origin";
  }
  const url = typeof status.url === "string" ? status.url : "";
  if (url.length === 0) {
    return "request_url_invalid";
  }
  return classifyFillOriginRejection({ requestUrl: url, expectedOrigin });
}

function targetSupportsFreshIndexRetry(rawTarget: unknown): boolean {
  if (rawTarget === undefined) return true;
  const target = parseTarget(rawTarget);
  // Only selector targets re-resolve fresh DOM indices on retry (`observe`/`querySelector`);
  // a bare numeric `ref` carries a fixed `backendNodeId` and must NEVER retry stale indices.
  return target !== null && target.kind === "selector";
}

function withDiagnostics(
  outcome: ScreenTabOutcome,
  diagnostics: SubmissionDiagnostics,
  locatorError?: LocatorError | null,
): ScreenTabOutcome {
  const validLocatorError = locatorError && isValidLocatorError(locatorError) ? locatorError : undefined;
  if (outcome.kind === "refused") {
    return {
      ...outcome,
      ...(validLocatorError ? { locator_error: validLocatorError } : {}),
      submission_diagnostics: diagnostics,
    };
  }
  if (outcome.kind === "ok") {
    return {
      ...outcome,
      ...(validLocatorError ? { locator_error: validLocatorError } : {}),
      submission_diagnostics: diagnostics,
    };
  }
  return {
    ...outcome,
    submission_diagnostics: diagnostics,
  };
}

/**
 * Executes a credential fill operation with ordered non-secret `submission_diagnostics`,
 * granular `locator_error` reporting, and at most 1 automatic retry with fresh element indices
 * ONLY when a `locator_error` occurs prior to credential release and the tab origin is unchanged.
 */
export async function runCredentialFillWithDiagnostics(params: {
  readonly port: AutomationPort;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly origin: string;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly now: () => number;
  readonly executeFill: (node: ResolvedFillNode) => Promise<ScreenTabOutcome>;
}): Promise<ScreenTabOutcome> {
  const { port, id, tabRef, origin, request, deadline, now, executeFill } = params;
  const builder = new SubmissionDiagnosticsBuilder(id, parseSubmissionMode(request["submissionMode"]));
  builder.record("prompt", "ok");

  const initialRejection = await checkTabOriginRejection(port, tabRef, origin, request["target"]);
  if (initialRejection !== null) {
    builder.record("settled", "rejected", { rejection: initialRejection });
    const refusalReason =
      initialRejection === "request_origin" ||
      initialRejection === "iframe_origin" ||
      initialRejection === "child_frame_origin"
        ? "origin_mismatch"
        : "params_not_allowed";
    return withDiagnostics(refused(refusalReason), builder.build());
  }
  builder.record("settled", "ok");

  let retryCount = 0;
  let resolvedNode: ResolvedFillNode | null = null;
  while (resolvedNode === null) {
    const attempt = await resolveOptionalFillNodeOnce(port, tabRef, request["target"]);
    if (!("kind" in attempt)) {
      resolvedNode = attempt;
      break;
    }
    const locatorError = attempt.kind === "refused" ? mapPreReleaseLocatorError(attempt.reason) : null;
    const liveRejection = await checkTabOriginRejection(port, tabRef, origin, request["target"]);
    const originChanged = liveRejection !== null;
    const retryDecision = canAutoRetryCredentialFill({
      retryCount,
      locatorError,
      credentialReleased: false,
      submitStarted: false,
      originChanged,
    });

    if (originChanged) {
      builder.record("filling", "rejected", {
        rejection: liveRejection,
        ...(locatorError ? { locator_error: locatorError } : {}),
      });
      return withDiagnostics(refused("origin_mismatch"), builder.build(), locatorError);
    }

    if (retryDecision.allowed && targetSupportsFreshIndexRetry(request["target"]) && now() < deadline) {
      builder.record("filling", "retry_scheduled", {
        ...(locatorError ? { locator_error: locatorError } : {}),
      });
      retryCount += 1;
      continue;
    }

    builder.record("filling", "rejected", {
      ...(locatorError ? { locator_error: locatorError } : {}),
    });
    return withDiagnostics(attempt, builder.build(), locatorError);
  }

  builder.record("filling", "ok");
  builder.record("before_submit", "ok");

  // Credential release / submission starts here: NEVER auto-retry after this boundary.
  const outcome = await executeFill(resolvedNode);
  if (outcome.kind === "ok") {
    builder.record("submitting", "ok");
    return withDiagnostics(outcome, builder.build());
  }
  if (outcome.kind === "refused") {
    const postLocatorError = mapPostReleaseLocatorError(outcome.reason);
    const rejection: SubmissionRejectionReason | undefined =
      outcome.reason === "origin_mismatch" ? "request_origin" : undefined;
    builder.record("submitting", "rejected", {
      ...(rejection ? { rejection } : {}),
      ...(postLocatorError ? { locator_error: postLocatorError } : {}),
    });
    return withDiagnostics(outcome, builder.build(), postLocatorError);
  }
  builder.record("submitting", "rejected");
  return withDiagnostics(outcome, builder.build());
}
