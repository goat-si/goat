import { withoutPersistence } from "@goat2/client/persistence";
import type { MachineRef, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { defaultSelection, startableSelection, type Selection } from "../providers/ModelChip.tsx";
import { useRef, useState } from "react";
import { useLatestRef } from "../lib/useLatest.ts";
import type { HostClient } from "../host/client.ts";
import { hostDraftScope } from "../host/hostIdentity.ts";
import { getComposerDraft } from "../composer/composerDraftStore.ts";
import { composerAttachmentDraftKey, readComposerAttachmentDraft } from "../composerAttachmentDrafts.ts";
import { recordLastExecutionMachine } from "../lastExecutionMachine.ts";
import { replaceNextPlace } from "../ui-state/history.ts";
import { joinStartedThread, pendingTopSectionForStart, readNewThreadDraft, resetNewThreadWorkspace } from "../newThreadDraft.ts";
import { threadKey } from "../host/threadIdentity.ts";

export function selectionForMachine(
  picked: { machine: string; selection: Selection } | null,
  machine: string,
  providers: ServerProviderEntry[] | null,
  remote: boolean,
  fallback?: Selection | null,
): Selection | null {
  if (remote && providers === null) return null;
  if (picked?.machine === machine) return picked.selection;
  if (providers !== null) {
    for (const candidate of [picked?.selection, fallback]) {
      if (candidate && startableSelection(candidate, providers, null).ok) return withoutPersistence(candidate);
    }
  }
  return defaultSelection(providers);
}

export function remoteThreadKey(threadId: string, machine: MachineRef): string {
  return threadKey(threadId, machine);
}

export function knownRemoteThread(cards: Readonly<Record<string, ThreadCard>>, threadId: string, machine: MachineRef): boolean {
  return cards[remoteThreadKey(threadId, machine)]?.machine?.nodeId === machine.nodeId;
}

export async function waitForRemoteThread(
  cards: () => Readonly<Record<string, ThreadCard>>,
  threadId: string,
  machine: MachineRef,
  isCurrent: () => boolean,
  onReady?: (key: string) => void,
  onTimeout?: () => void,
): Promise<string | null> {
  // Both Send and Cmd+J reset the accepted draft before waiting for its remote card.
  const { generation, selectionRevision } = readNewThreadDraft();
  for (let attempt = 0; attempt <= 32 && isCurrent(); attempt++) {
    const now = readNewThreadDraft();
    if (now.generation !== generation || now.selectionRevision !== selectionRevision) return null;
    if (knownRemoteThread(cards(), threadId, machine)) {
      const key = remoteThreadKey(threadId, machine);
      onReady?.(key);
      return key;
    }
    if (attempt === 32) onTimeout?.();
    else await new Promise<void>((resolve) => setTimeout(resolve, 250));
  }
  return null;
}

type StartNotice = {
  name: string;
  waiting: boolean;
  generation: number;
  selectionRevision: number;
  draft: ReturnType<typeof getComposerDraft>;
  files: number;
};

export function useNewThreadStart(
  client: HostClient,
  target: { generation: number; machine: MachineRef | null },
  draftKey: string,
  fileCount: number,
  area: HTMLElement | null,
  resetSelection: () => void,
  onStarted: (key: string) => void,
) {
  const [notice, setNotice] = useState<StartNotice | null>(null);
  const revision = useRef(0);
  const activeArea = useLatestRef(area);
  const cancel = () => {
    revision.current++;
    setNotice(null);
  };
  if (notice && (
    !area || notice.generation !== target.generation || notice.selectionRevision !== readNewThreadDraft().selectionRevision ||
    notice.files !== fileCount || notice.draft !== getComposerDraft(draftKey)
  )) setNotice(null);

  const prepare = () => {
    cancel();
    const request = revision.current;
    const { machine, generation } = target;
    const { selectionRevision } = readNewThreadDraft();
    const section = pendingTopSectionForStart();
    const draft = () => getComposerDraft(draftKey);
    const fileKey = composerAttachmentDraftKey(null, null, null, hostDraftScope(client));
    const files = () => readComposerAttachmentDraft(client, fileKey);
    const sent = draft();
    const staged = machine ? files() : null;
    const current = () => area?.isConnected === true && activeArea.current === area && (!machine || revision.current === request);

    return async (threadId: string, accept?: (key: string, unchanged: boolean) => void) => {
      const key = threadKey(threadId, machine ?? undefined);
      recordLastExecutionMachine(machine?.nodeId ?? null);
      joinStartedThread(section, key);
      const before = readNewThreadDraft();
      if (!machine && generation !== before.generation) return null;
      const unchanged = !machine || (generation === before.generation && revision.current === request && draft() === sent);
      const canOpen = current() && unchanged && (!machine || (
        before.selectionRevision === selectionRevision && before.machine?.nodeId === machine.nodeId && files() === staged
      ));
      accept?.(key, unchanged);
      if (!canOpen && (machine || !accept)) return null;
      if (canOpen) resetSelection();
      resetNewThreadWorkspace();
      const open = (id: string) => { replaceNextPlace(); onStarted(id); };
      if (!machine) {
        if (canOpen) open(threadId);
        return canOpen ? threadId : null;
      }

      const remaining = draft();
      const attachments = files();
      const info = {
        name: machine.name || machine.nodeId, generation: readNewThreadDraft().generation,
        draft: remaining, files: attachments.length, selectionRevision,
      };
      setNotice({ ...info, waiting: false });
      return waitForRemoteThread(
        () => client.getSnapshot().state.cards, threadId, machine,
        () => current() && draft() === remaining && files() === attachments,
        id => { setNotice(null); open(id); },
        () => setNotice({ ...info, waiting: true }),
      );
    };
  };
  return { prepare, notice, cancel };
}
