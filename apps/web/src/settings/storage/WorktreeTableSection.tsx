import { V1Boundary } from "@v1/surfaces";
import { V1WorktreeTableSection } from "@v1/surfaces/settings";

/** Mount inside HostProvider on the machine's Storage page.
 * Loads the worktree inventory on mount and supports manual refresh.
 * Returns no visible section when the host does not serve inventory. */
export function WorktreeTableSection() {
  return <V1Boundary style={{ display: "contents" }}><V1WorktreeTableSection /></V1Boundary>;
}
