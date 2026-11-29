// GOAT 2 (lane P3-D): the right panel's Changes tab. v1 RightPanelSurfaceContent.tsx:105-116 renders the lifted
// DiffPanel (embedded, keyed by thread); GOAT 2 passes the thread, its folder and its running run, which v1 read from its
// route and thread shell, and installs the host client the review seam reads (seam state/review.ts).
import { ThreadId } from "@goat/contracts";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { lazy, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { useClient, useThread } from "../../../../host/HostProvider.tsx";
import { installReviewHost, retryFailedReviewReads } from "../../state/review";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import type { RunId } from "@goat/contracts";

// v1 RightPanelSurfaceContent.tsx:30: the panel (and its diff workers) loads only when the tab opens.
const DiffPanel = lazy(() => import("../../../components/DiffPanel"));

export function V1ChangesSurface({ threadId, cwd, visible }: { threadId: string; cwd: string | null; visible: boolean }) {
  const client = useClient();
  useLayoutEffect(() => installReviewHost(client), [client]);
  // Each time the connection opens again, reads that failed while it was down are read again (review r1 P2).
  const connection = useSyncExternalStore(client.subscribe, () => client.getSnapshot().connection);
  const wasOpen = useRef(connection === "open");
  useEffect(() => {
    const open = connection === "open";
    if (open && !wasOpen.current) retryFailedReviewReads();
    wasOpen.current = open;
  }, [connection]);
  const threadRef = useMemo(() => scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)), [threadId]);
  const thread = useThread(threadId);
  const activeRunId = (thread.activeRunId ?? null) as RunId | null;
  // A run starting or ending is a new workspace revision: the list reads again (v1 workspaceMutationId).
  const revision = activeRunId ?? thread.lastRun?.finishedAt ?? null;
  return (
    <Suspense fallback={null}>
    <DiffPanel
      key={scopedThreadKey(threadRef)}
      mode="embedded"
      composerDraftTarget={threadRef}
      workspaceMutationId={revision}
      visible={visible}
      threadRef={threadRef}
      cwd={cwd}
      activeRunId={activeRunId}
    />
    </Suspense>
  );
}
