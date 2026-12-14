import { useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { PROVIDER_SEND_TURN_MAX_ATTACHMENTS } from "@goat2/contracts";
import {
  retainComposerAttachmentFile,
  resolveOwnedComposerAttachmentFileUri,
} from "../../lib/composerAttachmentFiles";
import type { DraftComposerAttachment } from "../../lib/composerImages";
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
const snapshot = () => version;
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

export function useParkedBotDraft(
  address: DraftAddress | null,
  text: string,
  recipient: GoatBotComposerTarget | null,
  replace: (text: string) => void,
  pickBot: (botId: string) => void,
) {
  const [draft, setDraft] = useState(() => address && empty(address));
  const [missing, setMissing] = useState<string | null>(null);
  const alive = useRef(false);
  useSyncExternalStore(subscribe, snapshot, snapshot);
  // oxlint-disable-next-line goat/react-effect-budget -- Commit the current editor value before the next destination unmounts it.
  useLayoutEffect(() => {
    if (!draft) return;
    draft.text = text;
    draft.recipient = recipient;
  }, [draft, text, recipient]);
  // oxlint-disable-next-line goat/react-effect-budget -- Move custody of pending picks and files to the shelf within the owner-change commit.
  useLayoutEffect(() => {
    if (!draft) return;
    alive.current = true;
    parked.delete(draft);
    return () => {
      alive.current = false;
      if (occupied(draft)) {
        parked.add(draft);
        notify();
      }
    };
  }, [draft]);
  if (!draft || !address) return null;
  const scope = address;
  const same = (other: Draft) => JSON.stringify(other.address) === JSON.stringify(scope);
  const available = [...parked].filter(
    (other) =>
      other !== draft &&
      other.address.account === scope.account &&
      other.address.taskId === scope.taskId &&
      (other.address.logicalBot === null || other.address.logicalBot === scope.logicalBot),
  );
  const saved = available.find(same) ?? available[0];
  const restore = async () => {
    if (!saved || !parked.has(saved) || saved.intake || occupied(draft)) return;
    const missing = await missingFile(saved);
    if (!alive.current || !parked.has(saved) || occupied(draft)) return;
    if (missing) {
      setMissing(missing);
      return;
    }
    parked.delete(saved);
    // Only the original owner may interpret an old physical @recipient.
    if (same(saved) && saved.recipient) pickBot(saved.recipient.botId);
    saved.address = scope;
    setMissing(null);
    setDraft(saved);
    replace(saved.text);
    notify();
  };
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
    attachments: [...draft.picks.values()].map(({ attachment }) => attachment),
    intake: draft.intake,
    target,
    remove(id: string) {
      draft.picks.get(id)?.release();
      draft.picks.delete(id);
      notify();
    },
    sent: () => clear(draft),
    offer:
      saved && scope.threadId && !text && !draft.intake && !draft.picks.size
        ? {
            original: same(saved),
            pending: saved.intake > 0,
            restore,
            missing,
            discard() {
              if (!parked.delete(saved)) return;
              saved.controller.abort();
              clear(saved);
              setMissing(null);
            },
          }
        : null,
  };
}
