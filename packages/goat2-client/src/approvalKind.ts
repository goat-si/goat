// Host approval kinds narrowed to the request kinds a client's decision UI knows. Shared by the web inbox feed
// (apps/web/src/v1/seam/goat2/inbox/feed.ts) and the phone's decisions (packages/v1/client-runtime/src/goat2/decisionMethod.ts).

export type ApprovalRequestKind = "command" | "file-read" | "file-change" | "mcp-elicitation" | "permission";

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
