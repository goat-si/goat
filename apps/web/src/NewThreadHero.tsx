// GOAT 2 seam (lane F, owner new-thread brief part 1, 2026-11-29): the new thread's hero is v1's draft hero
// (components/chat/DraftHeroHeadline.tsx, lifted): the main bot's face (NewThreadFace.tsx), "What do you need done
// in <project>?" with the project picker, "What do you need done?" without a project, and "or start without a project",
// for GOAT 2's one new-thread draft (newThreadDraft.ts). Thread mode reads the chosen project's folder for start_thread.
// v1's "Add project" opens its command palette (commandPaletteBus); thread mode answers that request with GOAT 2's
// Add project (seam goat2/addProject.ts, lane P5-U, gap G4).
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import { DraftHeroProjectHeading } from "./components/chat/DraftHeroProjectHeading";
import { DraftHeroHeadline } from "./components/chat/DraftHeroHeadline";
import type { DraftId } from "./composerDraftStore";
import { NewThreadFace } from "./NewThreadFace";
import { V1Boundary } from "./V1Boundary";
import type { WorkspaceStrategy } from "@goat2/contracts-rs";
import { InNewThreadHero } from "./inNewThreadHero";
import { GOAT2_NEW_THREAD_DRAFT_ID, GOAT2_SCRATCH_PROJECT_ID, additionalNewThreadRoots, newThreadCwd, newThreadDefaultModel, newThreadProject, newThreadWorkspaceStrategy, useNewThreadDraft } from "./newThreadDraft";

export function NewThreadHero() {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  return (
    <V1Boundary data-new-thread-hero="">
      <InNewThreadHero value={true}>
        {/* The composer's own gutter (V1ThreadComposer), so a long project name never reaches the pane's edge. */}
        <div className="flex flex-col items-center" style={{ paddingInline: "var(--goat2-chat-gutter, clamp(16px, 4.5cqi, 48px))" }}>
          <NewThreadFace />
          {draft.namedWorkspace ? (
            <DraftHeroProjectHeading projectName={draft.namedWorkspace.name}>
              <span className="min-w-0 break-words">{draft.namedWorkspace.name}</span>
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
// P14-4b: the hook lives in newThreadDraft.ts, so the entry (app/Workspace.tsx through surfaces.ts) does not load this hero.
export { usePublishHostProjects } from "./newThreadDraft";

/** The new thread's start: the chosen project's folder (none without a project), its title and its default model;
 * modelKey names the project and its default by value, so a re-sent projects frame (new objects, same values) does not
 * look like a new default and never overwrites a model the person picked. */
export function useNewThreadTarget() {
  const draft = useNewThreadDraft();
  const project = newThreadProject(draft);
  const modelSelection = newThreadDefaultModel(draft);
  // start_thread projectId (C5-22, P5-W goat2 0f9c7ad; v1 thread.create projectId): a host project, never "No project".
  return {
    blocked: draft.blocked !== null,
    generation: draft.generation,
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
