// GOAT 2 seam (lane F, owner new-thread brief part 1, 2026-11-29): the new thread's hero is v1's draft hero
// (components/chat/DraftHeroHeadline.tsx, lifted verbatim; DraftHeroHeadline.tsx:360-415 draws "What should we build in
// <project>?" with the project picker, "What should we work on?" without a project, and "or start without a project"),
// for GOAT 2's one new-thread draft (newThreadDraft.ts). Thread mode reads the chosen project's folder for start_thread.
// v1's "Add project" opens its command palette (commandPaletteBus); GOAT 2 mounts no palette and has no client
// add-project command yet (lane P5-P), so the hero answers that request with the reason, in v1's muted text.
import { scopeProjectRef } from "@goat/client-runtime/environment";
import type { ModelSelection } from "@goat/contracts";
import { useEffect, useState } from "react";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { onOpenCommandPalette } from "../../commandPaletteBus";
import { DraftHeroHeadline } from "../../components/chat/DraftHeroHeadline";
import type { DraftId } from "../composerDraftStore";
import { V1Boundary } from "../V1Boundary";
import type { WorkspaceStrategy } from "@goat2/contracts-rs";
import { GOAT2_NEW_THREAD_DRAFT_ID, newThreadCwd, newThreadDefaultModel, newThreadProject, newThreadWorkspaceStrategy, setGoat2HostProjects, useNewThreadDraft } from "./newThreadDraft";

export function NewThreadHero() {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  const [notice, setNotice] = useState<string | null>(null);
  // A notice answers one Add project request; choosing another target clears it.
  useEffect(() => { setNotice(null); }, [draft.projectId]);
  useEffect(() => onOpenCommandPalette((detail) => {
    if (detail.open !== "add-project") return;
    setNotice(draft.projectsUnavailable !== null ? `Projects are not available yet: ${draft.projectsUnavailable}` : "Adding a project from the app is not available yet.");
  }), [draft.projectsUnavailable]);
  return (
    <V1Boundary data-new-thread-hero="">
      <DraftHeroHeadline
        draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
        activeProjectRef={scopeProjectRef(project.environmentId, project.id)}
        activeProjectTitle={project.title}
      />
      {notice !== null ? <p role="status" data-new-thread-notice="" className="mt-2 text-center text-muted-foreground text-xs">{notice}</p> : null}
    </V1Boundary>
  );
}

/** Thread mode publishes the host's projects (subscribe_projects) and its refusal, for v1's project lists. */
export function usePublishHostProjects(projects: ReadonlyArray<WireProject>, unavailable: string | null = null) {
  useEffect(() => { setGoat2HostProjects(projects, unavailable); }, [projects, unavailable]);
}

/** The new thread's start: the chosen project's folder (none without a project), its title and its default model;
 * modelKey names the project and its default by value, so a re-sent projects frame (new objects, same values) does not
 * look like a new default and never overwrites a model the person picked. */
export function useNewThreadTarget(): { readonly cwd: string | undefined; readonly projectTitle: string; readonly modelSelection: ModelSelection | null; readonly modelKey: string; readonly workspaceStrategy: WorkspaceStrategy | undefined } {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  const modelSelection = newThreadDefaultModel(draft);
  return { cwd: newThreadCwd(draft), projectTitle: project.title, modelSelection, modelKey: project.id + "\n" + JSON.stringify(modelSelection), workspaceStrategy: newThreadWorkspaceStrategy(draft) };
}
