// Parity-Pair: crates/goat2-client-core/src/domains/bot_session/approvals.rs
// Host approval kinds narrowed to the request kinds a client's decision UI knows. Shared by the web inbox feed
// (apps/web/src/inbox/feed.ts) and the phone's decisions (packages/client-runtime/src/goat2/decisionMethod.ts).

export type ApprovalRequestKind = "command" | "file-read" | "file-change" | "mcp-elicitation" | "permission";

/** Start of the summary of the Codex engine's hook trust notice (crates/goat2-engine-codex/src/engine/hook_trust.rs
 * SUMMARY_PREFIX): a remote Inbox item carries only that text as its title. */
export const CODEX_HOOKS_REQUEST_SUMMARY_PREFIX = "Codex hooks need approval";

/** The Codex engine's notice that hooks wait for trust review: raw request kind `codex-hooks`, or the notice's
 * summary on a Codex thread when only the title is known. The phone keeps showing it as a plain permission. */
export function isCodexHooksApproval(input: {
  readonly requestKind?: string | null | undefined;
  readonly summary?: string | null | undefined;
  readonly driver?: string | null | undefined;
}): boolean {
  return (
    input.requestKind === "codex-hooks" ||
    (input.driver === "codex" && input.summary?.startsWith(CODEX_HOOKS_REQUEST_SUMMARY_PREFIX) === true)
  );
}

/** A kind the client does not know is asked as a plain permission. */
export function approvalRequestKind(kind: string): ApprovalRequestKind {
  switch (kind) {
    case "command":
    case "file-read":
    case "file-change":
    case "mcp-elicitation":
    case "permission":
      return kind;
    default:
      return "permission";
  }
}
