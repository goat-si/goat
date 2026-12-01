// GOAT 2 seam (P3-G / S12, docs/PROVENANCE.md bridge table): v1 components/GitActionsControl.tsx
// @916b5ccc1b2 (commit, push, pull request actions in the thread details card and thread header).
// Delegates to seam goat2/forge/V1GitActionsControl, which stays hidden (returns null) until the
// host advertises `host_status.forge === true` (PART1.md rule 6: no lying controls).
import { V1GitActionsControl, type V1GitActionsControlProps } from "../goat2/forge/V1GitActionsControl.tsx";

export default function GitActionsControl(props: V1GitActionsControlProps) {
  return <V1GitActionsControl {...props} />;
}
