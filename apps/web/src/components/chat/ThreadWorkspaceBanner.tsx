import { type ThreadWorkspaceStatus } from "@goat2/contracts";
import "../../i18n/groups/threadView.ts";

export function threadWorkspaceNeedsAttention(status: ThreadWorkspaceStatus | null | undefined) {
  return (
    status != null &&
    (status.state === "cleaned" || status.state === "missing" || status.setupIncomplete === true)
  );
}
