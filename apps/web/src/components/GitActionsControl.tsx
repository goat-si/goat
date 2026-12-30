// Keep the panel's loading row visible while the control chunk and repository status load.
// The deferred control checks host forge support before offering actions.
import { DeferredLoadFailedNotice } from "../DeferredLoadFailed.tsx";
import { deferredSurface } from "../deferredSurface.ts";
import { GitStatusLoadingRow } from "../forge/GitStatusLoadingRow.tsx";
import type { V1GitActionsControlProps } from "../forge/V1GitActionsControl.tsx";

const GitActionsControl = deferredSurface<V1GitActionsControlProps>(
  () => import("../forge/V1GitActionsControl.tsx").then((m) => m.V1GitActionsControl),
  {
    pending: ({ displayMode, compact, gitCwd }) => (displayMode === "panel" && !compact && gitCwd ? <GitStatusLoadingRow /> : null),
    failed: ({ displayMode, retry }) => (displayMode === "panel" ? <DeferredLoadFailedNotice retry={retry} /> : null),
  },
);
export default GitActionsControl;
