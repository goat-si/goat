// GOAT 2 seam (lane P5-U, gap G4 / standalone S2): Add project helpers.
// v1's CommandPalette ends an add with addProjectFromPath (CommandPalette.tsx:1870-1975): a folder that already is a
// project opens its latest unsettled thread, or a new thread in it; a new folder becomes a project, then a new thread
// in it. GOAT 2's host does the lookup and create in one command (open_project_folder -> projectOpened {project, created}).
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { webT } from "./i18n/index.ts";

export interface AddProjectDeps {
  /** The desktop folder picker, absent outside GOAT 2 (Dev). Resolves null when the person cancels. */
  readonly pickFolder: (() => Promise<string | null>) | undefined;
  /** open_project_folder: the project, and whether this command made it; or the host's refusal message. */
  readonly openProjectFolder: (workspaceRoot: string) => Promise<{ readonly project: Project; readonly created: boolean } | { readonly error: string }>;
  readonly cards: () => Readonly<Record<string, ThreadCard>>;
  readonly openThread: (threadId: string) => void;
  readonly newThreadIn: (project: Project) => void;
  readonly toastError: (title: string, description: string) => void;
  /** The host's refusal of the projects feed (its projects store could not open); null while projects are served. */
  readonly projectsUnavailable?: () => string | null;
}

/** v1 getLatestThreadForProject over topLevelThreadCandidates (CommandPalette.tsx:1891-1897;
 * sidebar/topLevelThreadCandidates.ts): the newest of the project's threads that are neither settled nor snoozed; none
 * means a new thread. GOAT 2 orders by the card's updatedAt (v1 used the sidebar sort setting), reads snoozed as a
 * snoozedUntil still ahead, and leaves out launched children (card.parent: they fold under their launcher in GOAT 2's
 * list) and side chats, as v1 paletteListedThreads leaves out subagent children and side chats. */
export function latestOpenThreadOf(cards: Readonly<Record<string, ThreadCard>>, projectId: string, now: Date = new Date()): ThreadCard | null {
  let latest: ThreadCard | null = null;
  for (const card of Object.values(cards)) {
    if (card.projectId !== projectId || card.kind !== "user" || card.archivedAt || card.parent || card.sideChatOf) continue;
    if (card.settledOverride === "settled") continue;
    if (card.snoozedUntil != null && Date.parse(card.snoozedUntil) > now.getTime()) continue;
    if (latest === null || card.updatedAt > latest.updatedAt) latest = card;
  }
  return latest;
}

export async function addProject(deps: AddProjectDeps): Promise<void> {
  // The host refuses projects (its projects store could not open): say why before asking for a folder (review P3-3).
  const unavailable = deps.projectsUnavailable?.() ?? null;
  if (unavailable !== null) {
    deps.toastError(webT("settings.projects.add.errAddToastTitle"), webT("sidebar.header.projectsUnavailable", { reason: unavailable }));
    return;
  }
  if (!deps.pickFolder) {
    deps.toastError(webT("settings.projects.add.errAddToastTitle"), webT("appError.chooseFolderNeedsApp"));
    return;
  }
  let folder: string | null;
  try {
    folder = await deps.pickFolder();
  } catch (error) {
    deps.toastError(webT("settings.projects.add.errAddToastTitle"), error instanceof Error ? error.message : webT("branchDelete.genericError"));
    return;
  }
  if (folder === null || folder.trim() === "") return;
  await addProjectFromFolder(deps, folder);
}

/** Finish the v1 add-project flow after a folder has been chosen. */
export async function addProjectFromFolder(deps: AddProjectDeps, folder: string): Promise<boolean> {
  const opened = await deps.openProjectFolder(folder);
  if ("error" in opened) {
    deps.toastError(webT("settings.projects.add.errAddToastTitle"), opened.error);
    return false;
  }
  const latest = opened.created ? null : latestOpenThreadOf(deps.cards(), opened.project.id);
  if (latest !== null) deps.openThread(latest.id);
  else deps.newThreadIn(opened.project);
  return true;
}
