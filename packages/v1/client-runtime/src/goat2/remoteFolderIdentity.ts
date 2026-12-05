// Lane goat2_remote_workspace_identity (b): the phone shows a thread on another machine under the project here it works
// in, as the web sidebar does (apps/web/src/v1/seam/goat2/remoteProject.ts). The phone lists such threads under a
// folder project of their machine (shellMethod.ts remoteFolderProjectIdOf); GOAT 1 groups projects of different
// machines by repository identity (packages/client-runtime/src/state/projectGrouping.ts:120-167, repositoryGroupingKeyOf
// environment.ts:428-430 @ 916b5ccc1b2), so the folder project borrows the identity of the project here it belongs to:
// the one whose repository grouping key is the card's repositoryKey (served by the owning host), else, for a card
// without one, the one whose folder has the card's repository folder name. A project here without an identity is
// grouped by its path (v1 physical key) and cannot be joined.
import { repositoryGroupingKeyOf, type OrchestrationProjectShell } from "@goat/contracts";
import type { ThreadCard } from "@goat2/contracts-rs";

type Identity = NonNullable<OrchestrationProjectShell["repositoryIdentity"]>;

/** The last segment of a path (either separator, trailing separators ignored). */
export function folderNameOf(path: string): string {
  return path.split(/[\\/]+/).filter(Boolean).at(-1) ?? "";
}

/** The repository folder of a card: its workspace root, else its engine cwd; a GOAT-managed worktree root
 * (`<worktrees dir>/<repository folder>/<name>`, goat2-host-worktree create.rs:865-885) names its repository folder. */
export function repositoryFolderOf(card: Pick<ThreadCard, "workspace" | "engine">): string {
  const segments = (card.workspace?.root?.trim() || card.engine.cwd).split(/[\\/]+/).filter(Boolean);
  if (segments.length >= 3 && segments.at(-3) === "worktrees") return segments.at(-2) ?? "";
  return segments.at(-1) ?? "";
}

/** The repository identity a remote folder project borrows from the projects here, or null. */
export function remoteFolderIdentity(
  members: Iterable<ThreadCard>,
  projects: Iterable<OrchestrationProjectShell>,
): Identity | null {
  const cards = [...members];
  const withIdentity = [...projects].filter(
    (project): project is OrchestrationProjectShell & { readonly repositoryIdentity: Identity } =>
      project.repositoryIdentity != null && project.archivedAt == null,
  );
  const key = cards.map((card) => card.repositoryKey?.trim()).find((value) => !!value);
  if (key) {
    return withIdentity.find((project) => repositoryGroupingKeyOf(project.repositoryIdentity) === key)?.repositoryIdentity ?? null;
  }
  const folder = cards.length > 0 ? repositoryFolderOf(cards[0]!) : "";
  if (folder === "") return null;
  const matches = withIdentity.filter((project) => folderNameOf(project.workspaceRoot) === folder);
  return matches.length === 1 ? matches[0]!.repositoryIdentity : null;
}
