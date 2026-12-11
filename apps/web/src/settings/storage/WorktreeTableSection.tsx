import { V1Boundary, V1WorktreeTableSection } from "../../surfaces.ts";

/** Mount inside HostProvider on the machine's Storage page.
 * Loads the worktree inventory on mount and supports manual refresh.
 * Returns no visible section when the host does not serve inventory. */
export function WorktreeTableSection() {
  return <V1Boundary style={{ display: "contents" }}><V1WorktreeTableSection /></V1Boundary>;
}
