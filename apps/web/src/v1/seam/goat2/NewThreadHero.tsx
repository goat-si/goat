// GOAT 2 seam (lane F, owner new-thread brief part 1, 2026-11-29): the new thread's hero is v1's draft hero
// (components/chat/DraftHeroHeadline.tsx, lifted verbatim; DraftHeroHeadline.tsx:360-415 draws "What should we build in
// <project>?" with the project picker, "What should we work on?" without a project, and "or start without a project"),
// for GOAT 2's one new-thread draft (newThreadDraft.ts). Thread mode reads the chosen project's folder for start_thread.
// v1's "Add project" opens its command palette (commandPaletteBus); thread mode answers that request with GOAT 2's
// Add project (seam goat2/addProject.ts, lane P5-U, gap G4).
import { scopeProjectRef } from "@goat/client-runtime/environment";
import { useEffect } from "react";
import type { Project as WireProject } from "@goat2/contracts-rs";
import { DraftHeroProjectHeading } from "../../components/chat/DraftHeroProjectHeading";
import { DraftHeroHeadline } from "../../components/chat/DraftHeroHeadline";
import { GoatWordmark } from "../../components/GoatWordmark";
import type { DraftId } from "../composerDraftStore";
import { V1Boundary } from "../V1Boundary";
import type { WorkspaceStrategy } from "@goat2/contracts-rs";
import { InNewThreadHero } from "./inNewThreadHero";
import { GOAT2_NEW_THREAD_DRAFT_ID, GOAT2_SCRATCH_PROJECT_ID, additionalNewThreadRoots, newThreadCwd, newThreadDefaultModel, newThreadProject, newThreadWorkspaceStrategy, setGoat2HostProjects, useNewThreadDraft } from "./newThreadDraft";

export function NewThreadHero() {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  return (
    <V1Boundary data-new-thread-hero="">
      <InNewThreadHero value={true}>
        <div className="flex flex-col items-center">
          <GoatWordmark
            aria-hidden
            data-new-thread-logo=""
            className="mb-3 size-7 text-foreground/90"
          />
          {draft.namedWorkspace ? (
            <DraftHeroProjectHeading projectName={draft.namedWorkspace.name}>
              <span className="break-words font-medium">{draft.namedWorkspace.name}</span>
            </DraftHeroProjectHeading>
          ) : <DraftHeroHeadline
            draftId={GOAT2_NEW_THREAD_DRAFT_ID as DraftId}
            activeProjectRef={scopeProjectRef(project.environmentId, project.id)}
            activeProjectTitle={project.title}
          />}
        </div>
      </InNewThreadHero>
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
export function useNewThreadTarget() {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  const modelSelection = newThreadDefaultModel(draft);
  // start_thread projectId (C5-22, P5-W goat2 0f9c7ad; v1 thread.create projectId): a host project, never "No project".
  return {
    machine: draft.machine,
    selectionMachineKey: (draft.machine?.nodeId ?? "") + ":" + draft.machineRevision,
    providers: draft.remoteProviders,
    cwd: newThreadCwd(draft),
    additionalWorkspaceRoots: additionalNewThreadRoots(draft),
    projectId: project.id === GOAT2_SCRATCH_PROJECT_ID ? undefined : project.id,
    projectTitle: project.title,
    modelSelection,
    modelKey: draft.machineRevision + "\n" + project.id + "\n" + JSON.stringify(modelSelection),
    workspaceStrategy: newThreadWorkspaceStrategy(draft) as WorkspaceStrategy | undefined,
  };
}
