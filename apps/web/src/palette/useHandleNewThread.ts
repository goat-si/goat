// Seam (lane F, G20 CommandPalette) for v1 apps/web/src/hooks/useHandleNewThread.ts @916b5ccc1b2:
// Targets GOAT 2's new thread draft at the chosen project and navigates to new thread mode.
// When called immediately after projectEnvironment.create (Add Project in CommandPalette), resolves the
// host-assigned projectId and opens the project's latest unsettled thread if the folder was already a project.
import { ProjectId, type ScopedProjectRef } from "@goat2/contracts";
import { scopeProjectRef } from "@goat2/client/scoped-refs";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import { latestOpenThreadOf } from "../addProject";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { beginNewThreadDraft, localNewThreadProject, newThreadDraftSession, remoteMachineForEnvironment, targetNewThread, useNewThreadDraft } from "../newThreadDraft";
import { consumeCreatedProjectAlias, currentPalettePort, usePalettePort } from "../palette/palettePort";
import { cardShell } from "../sidebar/cardShell";

export type NewThreadHandler = (projectRef: ScopedProjectRef, options?: unknown) => Promise<void>;

const handleNewThread: NewThreadHandler = async (projectRef) => {
  const port = currentPalettePort();
  const alias = consumeCreatedProjectAlias(projectRef.projectId);
  if (alias !== null) {
    // Lane RP: a project added on the New chat's other machine stays on that machine (its environment is its node id),
    // and its latest open thread is one of that machine's cards.
    const remote = projectRef.environmentId !== GOAT2_ENVIRONMENT_ID ? projectRef.environmentId : null;
    if (!alias.created && port !== null) {
      // Cards are held by their key: a remote card's key names its machine (threadKey), and that key is what opens it.
      const entries = Object.entries(port.cards()).filter(([, card]) => (remote === null ? !card.machine : card.machine?.nodeId === remote));
      const latest = latestOpenThreadOf(Object.fromEntries(entries), alias.project.id);
      const latestKey = latest === null ? undefined : entries.find(([, card]) => card === latest)?.[0];
      if (latestKey !== undefined) {
        port.openThread(latestKey);
        return;
      }
    }
    const machine = alias.machine ?? remoteMachineForEnvironment(projectRef.environmentId);
    const intent = machine ? { intent: "explicit", machine } as const : { intent: "default" } as const;
    beginNewThreadDraft(intent, alias.project);
    if (!machine) targetNewThread(scopeProjectRef(GOAT2_ENVIRONMENT_ID, ProjectId.make(alias.project.id)));
    port?.openNewThread(intent);
    return;
  }
  beginNewThreadDraft({ intent: "default" });
  targetNewThread(projectRef);
  port?.openNewThread({ intent: "default" });
};

// The hero's project picker edits the existing draft. It must not reopen it on the default machine.
const changeDraftProject: NewThreadHandler = async projectRef => { targetNewThread(projectRef, null, true); };

export function useNewThreadHandler(context?: "draft"): NewThreadHandler {
  return context === "draft" ? changeDraftProject : handleNewThread;
}

export function useHandleNewThread(): {
  readonly activeDraftThread: ReturnType<typeof newThreadDraftSession> | null;
  readonly activeThread: EnvironmentThreadShell | null;
  readonly defaultProjectRef: ScopedProjectRef | null;
  readonly handleNewThread: NewThreadHandler;
} {
  const state = useNewThreadDraft();
  const port = usePalettePort();
  const draft = newThreadDraftSession();
  const activeThreadId = port?.activeThreadId ?? null;
  const cards = port?.cards() ?? {};
  const activeCard = activeThreadId ? cards[activeThreadId] ?? null : null;
  const activeThread = activeCard && activeCard.kind !== "bot" ? cardShell(activeCard, cards) : null;
  return {
    activeDraftThread: activeThread === null && !state.machine ? draft : null,
    activeThread,
    defaultProjectRef: scopeProjectRef(
      state.machine ? GOAT2_ENVIRONMENT_ID : draft.environmentId,
      state.machine ? localNewThreadProject().id : draft.projectId,
    ),
    handleNewThread,
  };
}
