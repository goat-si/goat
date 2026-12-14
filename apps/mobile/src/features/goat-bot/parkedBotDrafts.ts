import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { PROVIDER_SEND_TURN_MAX_ATTACHMENTS } from "@goat2/contracts";
import {
  retainComposerAttachmentFile,
  resolveOwnedComposerAttachmentFileUri,
} from "../../lib/composerAttachmentFiles";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { onPhoneUnlisted } from "../../connection/offlineRevocation";
import { onDraftBoundary } from "../../persistence/pairedDisplayCache";
import { loadFileSystem } from "../../native/lazyNativeModules";
import {
  releaseGoatBotAttachments,
  type GoatBotAttachmentPickTarget,
} from "./GoatBotComposerAttachments";
import type { GoatBotComposerTarget } from "./goatBotComposerTarget";

export interface BotDraftScope {
  readonly account: string | null;
  readonly owner: string | null;
  readonly logicalBot: string | null;
}
export interface DraftAddress extends BotDraftScope {
  readonly environmentId: string | null;
  readonly threadId: string | null;
  readonly taskId: string | null;
  readonly chatId: string | null;
}

type Pick = { attachment: DraftComposerAttachment; release: () => void };
interface Draft {
  address: DraftAddress;
  text: string;
  recipient: GoatBotComposerTarget | null;
  picks: Map<string, Pick>;
  intake: number;
  controller: AbortController;
}

// Kept on the phone only. A draft owns its picker and file retains even if the chat
// unmounts while the owner is changing. Several unsent drafts may name one destination.
const parked = new Set<Draft>();
const listeners = new Set<() => void>();
let version = 0;
function notify() {
  version++;
  for (const listener of listeners) listener();
}
const noDraft = () => null;
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
function occupied(draft: Draft) {
  return draft.text.length > 0 || draft.picks.size > 0 || draft.intake > 0;
}
function empty(address: DraftAddress): Draft {
  return {
    address,
    text: "",
    recipient: null,
    picks: new Map(),
    intake: 0,
    controller: new AbortController(),
  };
}
function clear(draft: Draft) {
  draft.text = "";
  draft.recipient = null;
  for (const pick of draft.picks.values()) pick.release();
  draft.picks.clear();
  notify();
}
function retire(draft: Draft) {
  if (draft.controller.signal.aborted) return;
  parked.delete(draft);
  draft.controller.abort();
  clear(draft);
}

// A parked editor can outlive its screen. A revoked or replaced pairing must
// never see a restore offer from its predecessor, even with the same IDs.
function retireParked(id?: string) {
  for (const draft of parked) {
    if (!id || !draft.address.environmentId || draft.address.environmentId === id) retire(draft);
  }
}
onDraftBoundary(retireParked);
onPhoneUnlisted(retireParked);

async function missingFile(draft: Draft) {
  for (const { attachment } of draft.picks.values()) {
    if (!attachment.fileUri) continue;
    try {
      const { File, Paths } = await loadFileSystem();
      const uri = resolveOwnedComposerAttachmentFileUri(attachment.fileUri, Paths.document.uri);
      if (!uri || !new File(uri).exists) return attachment.name;
    } catch {
      return attachment.name;
    }
  }
  return null;
}

// The picker keeps writing to its own draft even after the composer unmounts.
// React holds a stable editor and subscribes to immutable views of the shelf.
function openEditor(scope: DraftAddress, draft = empty(scope)) {
  const same = (other: Draft) => JSON.stringify(other.address) === JSON.stringify(scope);
  function read() {
    const available = [...parked].filter(
      (other) =>
        other !== draft &&
        other.address.account === scope.account &&
        other.address.taskId === scope.taskId &&
        (other.address.logicalBot === null || other.address.logicalBot === scope.logicalBot),
    );
    const saved = available.find(same) ?? available[0];
    return {
      attachments: [...draft.picks.values()].map(({ attachment }) => attachment),
      intake: draft.intake,
      offer: saved && scope.threadId && !draft.intake && !draft.picks.size
        ? { saved, original: same(saved), pending: saved.intake > 0 }
        : null,
    };
  }
  let cached: ReturnType<typeof read> | undefined;
  let seen = -1;
  const target = (maxUploadBytes: number | null): GoatBotAttachmentPickTarget => ({
    existingCount: draft.picks.size,
    maxUploadBytes,
    getLifetime: () => draft.controller.signal,
    onIntake: (delta) => {
      draft.intake += delta;
      if (!occupied(draft)) parked.delete(draft);
      notify();
    },
    onPicked: (files, lifetime) => {
      if (lifetime.aborted || draft.controller.signal !== lifetime) {
        releaseGoatBotAttachments(files);
        return;
      }
      const excess: DraftComposerAttachment[] = [];
      for (const attachment of files) {
        if (draft.picks.has(attachment.id)) continue;
        if (draft.picks.size >= PROVIDER_SEND_TURN_MAX_ATTACHMENTS) {
          excess.push(attachment);
          continue;
        }
        const release = attachment.fileUri
          ? retainComposerAttachmentFile(attachment.fileUri, () =>
              releaseGoatBotAttachments([attachment]),
            )
          : () => releaseGoatBotAttachments([attachment]);
        draft.picks.set(attachment.id, { attachment, release });
      }
      notify();
      if (excess.length) {
        releaseGoatBotAttachments(excess);
        return `You can attach up to ${PROVIDER_SEND_TURN_MAX_ATTACHMENTS} files per message.`;
      }
    },
  });
  return {
    snapshot() {
      if (!cached || seen !== version) {
        cached = read();
        seen = version;
      }
      return cached;
    },
    commit(text: string, recipient: GoatBotComposerTarget | null) {
      draft.text = text;
      draft.recipient = recipient;
    },
    mount() {
      parked.delete(draft);
    },
    park() {
      if (!draft.controller.signal.aborted && occupied(draft)) {
        parked.add(draft);
        notify();
      }
    },
    canRestore(saved: Draft) {
      return parked.has(saved) && !saved.intake && !occupied(draft);
    },
    target,
    remove(id: string) {
      draft.picks.get(id)?.release();
      draft.picks.delete(id);
      notify();
    },
    // Only the pairing-verified recovery path supplies these retained local files.
    restore(files: readonly DraftComposerAttachment[]) {
      if (draft.controller.signal.aborted) draft.controller = new AbortController();
      target(null).onPicked(files, draft.controller.signal);
    },
    retire: () => retire(draft),
    sent: () => clear(draft),
  };
}

export function useParkedBotDraft(
  address: DraftAddress | null,
  text: string,
  recipient: GoatBotComposerTarget | null,
  replace: (text: string) => void,
  pickBot: (botId: string) => void,
) {
  const [editor, setEditor] = useState(() => address && openEditor(address));
  const [missing, setMissing] = useState<string | null>(null);
  const mounted = useRef<typeof editor>(null);
  const snapshot = editor?.snapshot ?? noDraft;
  const view = useSyncExternalStore(subscribe, snapshot, snapshot);
  // oxlint-disable-next-line goat/react-effect-budget -- Commit the current editor value before the next destination unmounts it.
  useLayoutEffect(() => {
    editor?.commit(text, recipient);
  }, [editor, text, recipient]);
  // oxlint-disable-next-line goat/react-effect-budget -- Move custody of pending picks and files to the shelf within the owner-change commit.
  useLayoutEffect(() => {
    if (!editor) return;
    mounted.current = editor;
    editor.mount();
    return () => {
      mounted.current = null;
      editor.park();
    };
  }, [editor]);
  if (!editor || !view || !address) return null;
  const offer = text ? null : view.offer;
  return {
    attachments: view.attachments,
    intake: view.intake,
    target: editor.target,
    remove: editor.remove,
    sent: editor.sent,
    restore: editor.restore,
    retire: editor.retire,
    offer: offer ? {
      original: offer.original,
      pending: offer.pending,
      missing,
      async restore() {
        const { saved, original } = offer;
        if (!editor.canRestore(saved)) return;
        const missingFileName = await missingFile(saved);
        if (mounted.current !== editor || !editor.canRestore(saved)) return;
        if (missingFileName) {
          setMissing(missingFileName);
          return;
        }
        parked.delete(saved);
        // Only the original owner may interpret an old physical @recipient.
        if (original && saved.recipient) pickBot(saved.recipient.botId);
        setMissing(null);
        setEditor(openEditor(address, { ...saved, address }));
        replace(saved.text);
        notify();
      },
      discard() {
        if (!parked.has(offer.saved)) return;
        retire(offer.saved);
        setMissing(null);
      },
    } : null,
  };
}
