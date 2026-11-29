// GOAT 2 seam (lane F, owner new-thread brief part 1, 2026-11-29): the new thread's hero is v1's draft hero
// (components/chat/DraftHeroHeadline.tsx, lifted verbatim; DraftHeroHeadline.tsx:360-415 draws "What should we build in
// <project>?" with the project picker, "What should we work on?" without a project, and "or start without a project"),
// for GOAT 2's one new-thread draft (newThreadDraft.ts). Thread mode reads the chosen project's folder for start_thread.
import { scopeProjectRef } from "@goat/client-runtime/environment";
import type { ModelSelection } from "@goat/contracts";
import { useEffect } from "react";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { DraftHeroHeadline } from "../../components/chat/DraftHeroHeadline";
import type { DraftId } from "../composerDraftStore";
import { V1Boundary } from "../V1Boundary";
import { GOAT2_NEW_THREAD_DRAFT_ID, newThreadCwd, newThreadProject, setGoat2HostProjects, useNewThreadDraft } from "./newThreadDraft";

export function NewThreadHero() {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  return (
    <V1Boundary data-new-thread-hero="">
      <DraftHeroHeadline
        draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
        activeProjectRef={scopeProjectRef(project.environmentId, project.id)}
        activeProjectTitle={project.title}
      />
    </V1Boundary>
  );
}

/** Thread mode publishes the host's projects (subscribe_projects) for v1's project lists. */
export function usePublishHostProjects(projects: ReadonlyArray<WireProject>) {
  useEffect(() => { setGoat2HostProjects(projects); }, [projects]);
}

/** The new thread's start: the chosen project's folder (none without a project) and its default model. */
export function useNewThreadTarget(): { readonly cwd: string | undefined; readonly projectTitle: string; readonly modelSelection: ModelSelection | null } {
  const draft = useNewThreadDraft();
  return { cwd: newThreadCwd(draft), projectTitle: newThreadProject(draft).title, modelSelection: draft.modelSelection };
}
