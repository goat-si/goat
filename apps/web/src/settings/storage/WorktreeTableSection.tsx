import { V1Boundary, V1WorktreeTableSection } from "../../surfaces.ts";

/** Requires HostProvider and stays hidden if the host lacks worktree inventory. */
export function WorktreeTableSection() {
  return <V1Boundary style={{ display: "contents" }}><V1WorktreeTableSection /></V1Boundary>;
}
