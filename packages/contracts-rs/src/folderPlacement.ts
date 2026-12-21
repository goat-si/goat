// GOAT 2: where a thread card without a project belongs in the project list (goat2_worktree_projects). Shared by
// the phone shell (packages/v1/client-runtime/src/goat2/shellProjection.ts) and the web sidebar (seam goat2/sidebar).
//
// GOAT 1 files every thread under a project. A linked git worktree counts toward its main checkout (v1
// apps/server/src/project/AgentSessionScanner.ts:213-250 and AgentSessionGitIdentities.ts:125-160 @ 916b5ccc1b2: the
// common dir named `.git` sits inside the main checkout; a bare repository's worktrees stand alone), and a thread
// outside every project sits in the Scratch project, shown as "No project" (ManagedProjectFolders.ts:5,
// packages/client-runtime/src/state/projectGrouping.ts:434-435). A GOAT 2 host files a thread under a registered
// project only (goat2-host-projects Projects::containing), so on a machine where the repository is not registered
// every card carries no project, and folding each card's folder into a project of its own listed every lane worktree
// and every home folder as a project. This places such a card instead:
// - under the main checkout its owning host reports (ThreadCard.checkout.mainRoot, served in memory beside
//   repositoryKey), or "No project" when the host reports the folder is in no git work tree;
// - from a host that does not report it (older peers, the first read after a start): "No project" for an empty
//   folder or a home folder, else the folder itself, which GOAT 1's grouping still merges with every other checkout of
//   the same repository through the stand-in identity built from the card's repositoryKey (projectGrouping.ts:120-167).
/** The card fields a placement reads (GOAT 2 ThreadCard, structurally; `checkout` until contracts carry it). */
export interface FolderPlacementCard {
  readonly projectId: string | null;
  readonly engine: { readonly cwd: string };
  readonly workspace?: {
    readonly root?: string | null | undefined;
    readonly worktreePath?: string | null | undefined;
  } | null | undefined;
  readonly repositoryKey?: string | null | undefined;
  readonly checkout?: { readonly mainRoot?: string | null | undefined } | null | undefined;
}

export type FolderPlacement =
  /** A git checkout: the main checkout of the folder's repository, or the folder itself when its host did not say. */
  | { readonly kind: "checkout"; readonly root: string; readonly title: string; readonly exact: boolean }
  /** Outside every repository (GOAT 1's Scratch project, "No project"). */
  | { readonly kind: "none" };

/** The folder "No project" stands for: GOAT 2's no-project folder, the home folder (web newThreadDraft GOAT2_SCRATCH_ROOT). */
export const GOAT2_NO_PROJECT_ROOT = "~";
export const GOAT2_NO_PROJECT_TITLE = "No project";

const HOME_FOLDER = /^(?:~|\/Users\/[^/]+|\/home\/[^/]+|\/root|\/var\/root|[A-Za-z]:[\\/]Users[\\/][^\\/]+)$/;

/** A folder path without trailing separators (a root keeps its own). */
export function trimFolder(path: string): string {
  return path.trim().replace(/(.)[\\/]+$/, "$1");
}

/** The folder the card works in, as its host reads it (repository_keys.rs folder_of): workspace root, else cwd. */
export function cardFolderOf(card: FolderPlacementCard): string {
  return trimFolder(card.workspace?.root?.trim() || card.engine.cwd || "");
}

export function folderTitleOf(root: string): string {
  return root.split(/[\\/]/).filter(Boolean).at(-1) ?? root;
}

const UUID = /^[\da-f]{8}-(?:[\da-f]{4}-){3}[\da-f]{12}$/i;
// Exact format written by `goat2-host-worktree/src/worktree/managed_repo.rs` (`<repo_lower>--<sha256_12>.git`),
// plus the `.git`-stripped worktree parent folder form (`<repo>--<sha256_12>`).
const MANAGED_BARE_REPO_SUFFIX = /^(.+)--[0-9a-f]{12}(?:\.git)?$/i;

/**
 * Strips GOAT's internal bare-repository cache suffix (`<repo>--<sha256_12>.git` or `<repo>--<sha256_12>`)
 * for display only. Never use the returned label to construct paths or project IDs.
 */
export function stripManagedBareRepoSuffix(segment: string): string {
  const match = MANAGED_BARE_REPO_SUFFIX.exec(segment);
  return match?.[1] ?? segment;
}

/** A display name only. Never use a repository slug to construct a path or a project id. */
export function projectFolderLabel(path: string | null | undefined, title?: string | null): string | null {
  // The owning machine and renderer can use different separators.
  const parts = path?.trim().split(/[\\/]+/).filter(Boolean) ?? [];
  const leaf = parts.at(-1);
  const name = title?.trim();
  if (name && name !== leaf && !UUID.test(name)) {
    const cleaned = stripManagedBareRepoSuffix(name);
    return !UUID.test(cleaned) ? cleaned : null;
  }
  if (!leaf || /^[a-z]:$/i.test(leaf)) return null;
  // GOAT and legacy T3 put a generated checkout under worktrees/<repository>/<lane>.
  const managed = parts.at(-3)?.toLowerCase() === "worktrees" &&
    (UUID.test(leaf) || /-[a-f0-9]{16}(?:-\d+)?$/i.test(leaf) ||
      parts.slice(0, -3).some((part) => /^\.(?:goat2?|t3)(?:-.*)?$/i.test(part)));
  const rawFolder = managed ? parts.at(-2) : leaf;
  const folder = rawFolder ? stripManagedBareRepoSuffix(rawFolder) : undefined;
  return folder && !UUID.test(folder) ? folder : null;
}

/** Preserve an explicit rename and leave invalid wire titles for the normal schema checks. */
export function projectDisplayTitle(project: { readonly title: string; readonly workspaceRoot: string }): string {
  if (!project.title?.trim()) return project.title;
  return projectFolderLabel(project.workspaceRoot, project.title) ?? GOAT2_NO_PROJECT_TITLE;
}

/** Use the owning host's Git common-dir result first, then workspace metadata from older peers. */
export function cardProjectLabel(card: FolderPlacementCard, title?: string | null): string | null {
  const workspace = card.workspace?.root?.trim();
  const checkout = card.checkout?.mainRoot?.trim();
  const cwd = card.engine.cwd;
  const path = checkout || workspace || cwd;
  // A default title from a managed checkout can survive after Git reports the main root.
  const generated = title && [workspace, cwd, card.workspace?.worktreePath].some(
    (candidate) => candidate && folderTitleOf(candidate) === title && projectFolderLabel(candidate) !== title,
  );
  return projectFolderLabel(path, generated ? null : title)
    ?? (workspace && workspace !== path ? projectFolderLabel(workspace) : null)
    ?? (cwd !== path ? projectFolderLabel(cwd) : null)
    ?? projectFolderLabel(card.workspace?.worktreePath)
    ?? projectFolderLabel(card.repositoryKey);
}

const placements = new WeakMap<object, FolderPlacement>();

export function folderPlacementOf(card: FolderPlacementCard): FolderPlacement {
  const hit = placements.get(card);
  if (hit !== undefined) return hit;
  const placement = place(card);
  placements.set(card, placement);
  return placement;
}

function place(card: FolderPlacementCard): FolderPlacement {
  const checkout = card.checkout;
  if (checkout != null) {
    const mainRoot = trimFolder(checkout.mainRoot ?? "");
    return mainRoot.length > 0
      ? { kind: "checkout", root: mainRoot, title: cardProjectLabel(card) ?? GOAT2_NO_PROJECT_TITLE, exact: true }
      : { kind: "none" };
  }
  const folder = cardFolderOf(card);
  if (folder.length === 0 || HOME_FOLDER.test(folder)) return { kind: "none" };
  return { kind: "checkout", root: folder, title: cardProjectLabel(card) ?? GOAT2_NO_PROJECT_TITLE, exact: false };
}

function isSameOrInside(path: string, root: string): boolean {
  if (path === root) return true;
  const prefix = root.endsWith("/") || root.endsWith("\\") ? root : root + (root.includes("\\") && !root.includes("/") ? "\\" : "/");
  return path.startsWith(prefix);
}

/**
 * The registered project on the card's own machine that holds its checkout (projects of that machine only): the one
 * whose root is the main checkout or holds the card's folder, innermost first, as the host's Projects::containing files
 * a new thread. Null for "No project" or when none does.
 */
export function projectHoldingCard<P extends { readonly id: string; readonly workspaceRoot: string }>(
  card: FolderPlacementCard,
  projects: Iterable<P>,
): P | null {
  const placement = folderPlacementOf(card);
  if (placement.kind === "none") return null;
  const folder = cardFolderOf(card);
  let best: P | null = null;
  let bestLength = -1;
  for (const project of projects) {
    const root = trimFolder(project.workspaceRoot);
    if (root.length === 0 || root === GOAT2_NO_PROJECT_ROOT) continue;
    const holds = root === placement.root || isSameOrInside(folder, root) || isSameOrInside(placement.root, root);
    if (holds && root.length > bestLength) {
      best = project;
      bestLength = root.length;
    }
  }
  return best;
}
