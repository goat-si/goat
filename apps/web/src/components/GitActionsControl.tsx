// GOAT 2 seam (P3-G / S12, docs/PROVENANCE.md bridge table): v1 components/GitActionsControl.tsx
// @916b5ccc1b2 (commit, push, pull request actions in the thread details card and thread header).
// Delegates to seam goat2/forge/V1GitActionsControl, which stays hidden (returns null) until the
// host advertises `host_status.forge === true` (PART1.md rule 6: no lying controls).
//
// The control is its own chunk (#7115): it draws nothing but its loading row until the host answered with the
// repository's status, so a first frame shows that row from here while both the chunk and the status arrive.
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
