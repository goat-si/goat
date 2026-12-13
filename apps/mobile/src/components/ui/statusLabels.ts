import type { SafeGTFn } from "../../i18n/safeGT";

function normalizeEnumToken(raw: string): string {
  return raw.trim().toLowerCase().replace(/[\s-]+/g, "_");
}

function humanizeUnknownToken(raw: string): string {
  const cleaned = raw.trim().replace(/[_-]+/g, " ").replace(/\s+/g, " ");
  if (!cleaned) return "";
  return cleaned.charAt(0).toUpperCase() + cleaned.slice(1).toLowerCase();
}

function isLikelyRawToken(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  return /^[a-z0-9]+(?:[_-][a-z0-9]+)*$/i.test(trimmed);
}

/**
 * Localizes NoteStatus (`"idea" | "doing" | "done"`) and any future status token.
 * Matches `NoteRouteScreen.tsx` English keys (`"idea"`, `"doing"`, `"done"`) so all 9 shipped
 * locales resolve immediately and existing unit tests keep their expected English text.
 */
export function localizeNoteStatus(status: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(status)) {
    case "idea":
      return gt("idea");
    case "doing":
    case "in_progress":
    case "active":
      return gt("doing");
    case "done":
    case "completed":
      return gt("done");
    case "draft":
      return gt("Draft");
    case "archived":
      return gt("Archived");
    default:
      return humanizeUnknownToken(status);
  }
}

/**
 * Localizes thread / subagent / assistant-reply status enums so screens never render raw
 * lowercase slugs (`running`, `in_progress`, `needs_attention`, `interrupted`, etc.).
 */
export function localizeThreadStatus(status: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(status)) {
    case "running":
      return gt("Running");
    case "working":
    case "in_progress":
    case "active":
      return gt("Working");
    case "idle":
      return gt("Idle");
    case "waiting":
      return gt("Waiting");
    case "pending":
      return gt("Pending");
    case "queued":
      return gt("Queued");
    case "starting":
      return gt("Starting");
    case "completed":
    case "succeeded":
    case "success":
      return gt("Completed");
    case "done":
      return gt("Done");
    case "failed":
      return gt("Failed");
    case "error":
      return gt("Error");
    case "cancelled":
    case "canceled":
      return gt("Cancelled");
    case "interrupted":
      return gt("Interrupted");
    case "stopped":
      return gt("Stopped");
    case "paused":
      return gt("Paused");
    case "blocked":
      return gt("Blocked");
    case "needs_attention":
    case "needs_you":
    case "needs_human":
    case "needs_input":
      return gt("Needs you");
    case "expired":
      return gt("Expired");
    case "declined":
      return gt("Declined");
    case "approved":
      return gt("Approved");
    default:
      return humanizeUnknownToken(status);
  }
}

/**
 * Formats an optional status field that may contain either a known enum token (e.g. `"running"`,
 * `"needs_attention"`) or human-readable prose from the server. Known tokens are localized;
 * multi-word server prose is preserved as-is.
 */
export function localizeStatusOrProse(raw: string, gt: SafeGTFn): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  if (!isLikelyRawToken(trimmed)) return trimmed;
  return localizeThreadStatus(trimmed, gt);
}

/** Localizes Orchestration Board / Thread Group member roles. */
export function localizeThreadGroupRole(role: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(role)) {
    case "coordinator":
    case "lead":
    case "orchestrator":
      return gt("Coordinator");
    case "worker":
    case "agent":
      return gt("Worker");
    case "reviewer":
      return gt("Reviewer");
    case "member":
      return gt("Member");
    case "observer":
      return gt("Observer");
    case "monitor":
      return gt("Monitor");
    default:
      return humanizeUnknownToken(role);
  }
}

/** Localizes generic human-handoff `kind` tokens (replaces raw `kind.replaceAll("_", " ")`). */
export function localizeHandoffKind(kind: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(kind)) {
    case "ssh_auth":
    case "ssh_host":
    case "ssh":
      return gt("SSH");
    case "provider_oauth":
    case "provider_login":
    case "provider_auth":
    case "provider_setup":
    case "provider":
      return gt("Provider sign-in");
    case "browser_claim":
    case "browser_login":
    case "browser":
      return gt("Browser");
    case "desktop_control":
    case "desktop":
      return gt("Desktop");
    case "computer_use":
      return gt("Computer use");
    case "phone_use":
    case "phone":
      return gt("Phone");
    case "captcha":
      return gt("Verification");
    case "two_factor":
    case "mfa":
    case "otp":
      return gt("Two-factor authentication");
    case "credential":
    case "secret":
      return gt("Credentials");
    case "approval":
      return gt("Approval");
    case "login":
    case "sign_in":
      return gt("Sign in");
    default:
      return humanizeUnknownToken(kind);
  }
}

/** Localizes provider-native subagent step types and statuses in `NativeChildWorkSheet`. */
export function localizeSubagentStepLabel(raw: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(raw)) {
    case "done":
      return gt("Done");
    case "completed":
    case "complete":
      return gt("Completed");
    case "running":
    case "in_progress":
      return gt("Running");
    case "pending":
      return gt("Pending");
    case "waiting":
      return gt("Waiting");
    case "failed":
    case "error":
      return gt("Failed");
    case "cancelled":
    case "canceled":
      return gt("Cancelled");
    case "stopped":
      return gt("Stopped");
    case "tool_call":
    case "tool_use":
    case "tool":
      return gt("Tool call");
    case "tool_result":
      return gt("Tool result");
    case "thinking":
    case "reasoning":
    case "thought":
      return gt("Thinking");
    case "message":
    case "assistant":
    case "assistant_message":
    case "response":
      return gt("Response");
    case "user":
    case "user_message":
      return gt("Message");
    case "command":
    case "run_command":
      return gt("Command");
    case "file_edit":
    case "edit":
      return gt("File edit");
    case "search":
      return gt("Search");
    case "plan":
      return gt("Plan");
    default:
      return humanizeUnknownToken(raw);
  }
}

/** Localizes computer-use run statuses (localized counterpart of `COMPUTER_USE_RUN_STATUS_LABELS`). */
export function localizeComputerUseStatus(
  status: "running" | "succeeded" | "unsettled" | "failed" | "denied" | "stopped",
  gt: SafeGTFn,
): string {
  switch (status) {
    case "running":
      return gt("Running");
    case "succeeded":
      return gt("Completed");
    case "unsettled":
      return gt("Needs check");
    case "failed":
      return gt("Failed");
    case "denied":
      return gt("Denied");
    case "stopped":
      return gt("Stopped");
  }
}

/** Localizes computer-use input history verdicts. */
export function localizeComputerUseVerdict(verdict: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(verdict)) {
    case "confirmed":
      return gt("Confirmed");
    case "sent":
      return gt("Sent");
    case "allowed":
      return gt("Allowed");
    case "unverifiable":
      return gt("Unverifiable");
    case "refused":
      return gt("Refused");
    case "denied":
      return gt("Denied");
    case "failed":
      return gt("Failed");
    case "error":
      return gt("Error");
    case "timed_out":
    case "timeout":
      return gt("Timed out");
    default:
      return humanizeUnknownToken(verdict);
  }
}

/** Localizes note-linked thread / task run outcomes. */
export function localizeRunOutcome(outcome: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(outcome)) {
    case "success":
    case "succeeded":
    case "ok":
    case "completed":
    case "done":
      return gt("Completed");
    case "failed":
    case "failure":
    case "error":
      return gt("Failed");
    case "cancelled":
    case "canceled":
      return gt("Cancelled");
    case "stopped":
      return gt("Stopped");
    case "interrupted":
      return gt("Interrupted");
    case "blocked":
      return gt("Blocked");
    case "needs_human":
    case "needs_input":
    case "needs_you":
      return gt("Needs you");
    case "noop":
    case "no_op":
      return gt("No changes");
    default:
      return isLikelyRawToken(outcome) ? humanizeUnknownToken(outcome) : outcome.trim();
  }
}

/** Localizes pull-request merge method slugs (`squash`, `merge`, `rebase`, `fast-forward`). */
export function localizeMergeMethod(method: string, gt: SafeGTFn): string {
  switch (normalizeEnumToken(method)) {
    case "squash":
      return gt("Squash");
    case "merge":
      return gt("Merge");
    case "rebase":
      return gt("Rebase");
    case "fast_forward":
      return gt("Fast-forward");
    default:
      return humanizeUnknownToken(method);
  }
}
