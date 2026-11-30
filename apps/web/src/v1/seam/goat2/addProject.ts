// GOAT 2 seam (lane P5-U, gap G4 / standalone S2): Add project. v1's sidebar and new-thread hero ask for it through the
// command palette bus (Sidebar.tsx:879-882 openCommandPalette({ open: "add-project" }); DraftHeroHeadline), and v1's
// palette ends an add with addProjectFromPath (CommandPalette.tsx:1870-1975): a folder that already is a project opens
// its latest unsettled thread, or a new thread in it; a new folder becomes a project (title from the folder name), then
// a new thread in it; failures show v1's "Failed to add project" toast. GOAT 2's host does the lookup and the create in
// one command (open_project_folder -> projectOpened {project, created}, lane C C5-15, v1's open-workspace rule).
// The add-project palette calls addProjectFromFolder after browsing; addProject retains the earlier desktop picker flow.
import { useEffect, useRef } from "react";
import { ProjectId } from "@goat/contracts";
import { scopeProjectRef } from "@goat/client-runtime/environment";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { onOpenCommandPalette } from "../../commandPaletteBus";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { targetNewThread } from "./newThreadDraft";

/** The desktop bridge's folder picker (apps/desktop/src/preload.cts pickFolder), when GOAT 2 runs in its app. */
function desktopPickFolder(): (() => Promise<string | null>) | undefined {
  if (typeof window === "undefined") return undefined;
  const bridge = (window as unknown as { goat2Desktop?: { pickFolder?: () => Promise<string | null> } }).goat2Desktop;
  const pick = bridge?.pickFolder;
  return pick ? () => pick.call(bridge) : undefined;
}

export interface AddProjectDeps {
  /** The desktop folder picker, absent outside GOAT 2 (Dev). Resolves null when the person cancels. */
  readonly pickFolder: (() => Promise<string | null>) | undefined;
  /** open_project_folder: the project, and whether this command made it; or the host's refusal message. */
  readonly openProjectFolder: (workspaceRoot: string) => Promise<{ readonly project: Project; readonly created: boolean } | { readonly error: string }>;
  readonly cards: () => Readonly<Record<string, ThreadCard>>;
  readonly openThread: (threadId: string) => void;
  readonly newThreadIn: (project: Project) => void;
  readonly toastError: (title: string, description: string) => void;
  /** The host's refusal of the projects feed while its projects module is missing; null once projects are served. */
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
  // The host refuses projects (its projects module is missing): say why before asking for a folder (review P3-3).
  const unavailable = deps.projectsUnavailable?.() ?? null;
  if (unavailable !== null) {
    deps.toastError("Failed to add project", `Projects are not available yet: ${unavailable}`);
    return;
  }
  if (!deps.pickFolder) {
    deps.toastError("Failed to add project", "Choosing a folder needs the GOAT 2 app. Typing a folder path comes with a later update.");
    return;
  }
  let folder: string | null;
  try {
    folder = await deps.pickFolder();
  } catch (error) {
    deps.toastError("Failed to add project", error instanceof Error ? error.message : "An error occurred.");
    return;
  }
  if (folder === null || folder.trim() === "") return;
  await addProjectFromFolder(deps, folder);
}

/** Finish the v1 add-project flow after a folder has been chosen. */
export async function addProjectFromFolder(deps: AddProjectDeps, folder: string): Promise<boolean> {
  const opened = await deps.openProjectFolder(folder);
  if ("error" in opened) {
    deps.toastError("Failed to add project", opened.error);
    return false;
  }
  const latest = opened.created ? null : latestOpenThreadOf(deps.cards(), opened.project.id);
  if (latest !== null) deps.openThread(latest.id);
  else deps.newThreadIn(opened.project);
  return true;
}


/** Thread mode's handler for v1's Add project requests (the sidebar header's and the new-thread hero's, both through
 * the command palette bus), with v1's toasts. */
export function useAddProjectRequests(deps: {
  readonly openProjectFolder: AddProjectDeps["openProjectFolder"];
  readonly cards: AddProjectDeps["cards"];
  readonly openThread: (threadId: string) => void;
  /** Shows the new-thread draft (after it was targeted at the project). */
  readonly openNewThread: () => void;
  /** The host's refusal of the projects feed (useHostProjects().unavailable); null once projects are served. */
  readonly projectsUnavailable: () => string | null;
}): void {
  const latest = useRef(deps);
  latest.current = deps;
  useEffect(() => onOpenCommandPalette((detail) => {
    if (detail.open !== "add-project") return;
    const d = latest.current;
    void addProject({
      pickFolder: desktopPickFolder(),
      openProjectFolder: d.openProjectFolder,
      cards: d.cards,
      projectsUnavailable: d.projectsUnavailable,
      openThread: d.openThread,
      newThreadIn: (project) => {
        targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, ProjectId.make(project.id)));
        d.openNewThread();
      },
      toastError: (title, description) => { toastManager.add(stackedThreadToast({ type: "error", title, description })); },
    });
  }), []);
}

