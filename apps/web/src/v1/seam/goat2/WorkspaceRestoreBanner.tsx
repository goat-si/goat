import { ThreadId } from "@goat/contracts";
import { ThreadWorkspaceBanner, threadWorkspaceNeedsAttention } from "../../components/chat/ThreadWorkspaceBanner";
import { useThreadWorkspaceStatus } from "../../components/chat/useThreadWorkspaceStatus";
import { ComposerBanner } from "../../components/chat/ComposerBanner";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { V1Boundary } from "../V1Boundary";

export function WorkspaceRestoreBanner({ threadId, worktreePath, runKey }: { threadId: string; worktreePath: string; runKey: string }) {
  const threadRef = { environmentId: GOAT2_ENVIRONMENT_ID, threadId: ThreadId.make(threadId) };
  const query = useThreadWorkspaceStatus(threadRef, worktreePath, true, runKey);
  const status = query.data;
  if (!status || !threadWorkspaceNeedsAttention(status)) return null;
  return <V1Boundary data-status-banner="workspace"><ComposerBanner.Root density="comfortable" placement="floating" variant={status.state === "present" ? "info" : "warning"}><ThreadWorkspaceBanner key={threadId} threadRef={threadRef} status={status} refresh={query.refresh} /></ComposerBanner.Root></V1Boundary>;
}
