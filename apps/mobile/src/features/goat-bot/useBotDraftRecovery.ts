import { createContext, useContext, useLayoutEffect, useState, useSyncExternalStore } from "react";
import { onPhoneUnlisted } from "../../connection/offlineRevocation";
import { retainComposerAttachmentFile } from "../../lib/composerAttachmentFiles";
import type { DraftComposerAttachment } from "../../lib/composerImages";
import { displayStore, onDraftBoundary } from "../../persistence/pairedDisplayCache";

type LocalDraft = { text: string; files: readonly DraftComposerAttachment[] };
type Owner = { environment: string; key: string; destination: string; identity: Promise<string | null> };

async function liveIdentity(environment: string, initial = false) {
  // The installed resolver verifies the account, prepared route and actual Keychain
  // pairing, including replacement of the key behind the same reference.
  try {
    if (initial && displayStore?.initialDraftIdentity) {
      return await displayStore.initialDraftIdentity(environment);
    }
    const scopes = await displayStore?.scopes(environment, true);
    return scopes?.length === 1 ? scopes[0] || null : null;
  } catch {
    // No proof means the editor cannot recover a draft.
    return null;
  }
}

// One mounted route owns at most one draft. No session, callbacks, row, profile or
// credential lives in the suspended copy. A change of owner invalidates pending reads.
function createRecovery() {
  let owner: Owner | null = null;
  // Drop the original editor and any pending picker at a permission boundary.
  // Only the separately retained local files may survive revalidation.
  let retireEditor: (() => void) | undefined;
  // This editor may have no pairing yet, or follow an older confirmed owner.
  // Its unmount must not park a draft after the retirement sweep.
  let unbound: (() => void) | undefined;
  let draft: LocalDraft | null = null;
  let suspended = false;
  let leases: (() => void)[] = [];
  let lastFiles: LocalDraft["files"] | null = null;
  let epoch = 0;
  let validation = 0;
  const listeners = new Set<() => void>();
  const publish = () => { for (const listener of listeners) listener(); };
  function clear() {
    owner = null;
    retireEditor = undefined;
    draft = null;
    for (const release of leases) release();
    leases = [];
    lastFiles = null;
    suspended = false;
  }
  function retire(id?: string) {
    const matches = id == null || owner?.environment === id;
    if (!matches && !unbound) return;
    unbound?.();
    unbound = undefined;
    if (matches) {
      retireEditor?.();
      clear();
    }
    epoch++;
    publish();
  }
  function boundary(id: string | undefined, temporary: boolean) {
    if (!temporary || !id || unbound) return retire(id);
    if (owner?.environment !== id) return;
    validation++;
    if (suspended) return;
    if (!draft) return retire(id);
    // The old pane is about to unmount. Never ask it to restore with its old grant.
    lastFiles = null;
    suspended = true;
    retireEditor?.();
    retireEditor = undefined;
    const expected = owner;
    void expected.identity.then(identity => {
      if (!identity && owner === expected && suspended) retire(id);
    });
  }
  return {
    mount() {
      const off = onDraftBoundary(boundary);
      const forget = onPhoneUnlisted(retire);
      return () => { off(); forget(); clear(); };
    },
    subscribe(listener: () => void) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    generation: () => epoch,
    suspended: () => suspended,
    suspend: () => { if (owner) boundary(owner.environment, true); },
    guardUnbound(discard: () => void) {
      if (discard === retireEditor) return;
      unbound = discard;
      return () => { if (unbound === discard) unbound = undefined; };
    },
    bind(environment: string, key: string, destination: string, retireCurrent?: () => void) {
      if (suspended) return;
      if (owner?.key === key) {
        retireEditor = retireCurrent;
        return;
      }
      clear();
      retireEditor = retireCurrent;
      // Exactly one pre-refusal proof per owner. Never replace it with a new
      // lookup when access returns, even if it failed or is still pending.
      owner = { environment, key, destination, identity: liveIdentity(environment, true) };
    },
    edited(
      destination: string | null,
      text: string,
      files: LocalDraft["files"],
      releaseFiles: (files: LocalDraft["files"]) => void,
    ) {
      if (suspended || !owner || owner.destination !== destination) return;
      if (lastFiles !== files) {
        // Keep local files independently of the editor lifetime. Never keep an
        // upload handle, remote-only preview, or the picker that supplied them.
        const local = files.filter(file => !file.uploadedAttachmentId && !file.uploadEnvironmentId &&
          (file.fileUri?.startsWith("file:") || (file.type === "image" && file.dataUrl?.startsWith("data:"))));
        const previous = leases;
        leases = local.flatMap(file => file.fileUri
          ? [retainComposerAttachmentFile(file.fileUri, () => releaseFiles([file]))]
          : []);
        for (const release of previous) release();
        lastFiles = files;
        draft = { text, files: local };
      } else if (draft) {
        draft.text = text;
      }
    },
    resume(key: string, restore: (draft: LocalDraft) => void) {
      const expected = owner;
      if (!suspended || !expected) return;
      if (key !== expected.key) return retire();
      const attempt = ++validation;
      void expected.identity.then(async initial => {
        if (attempt !== validation || expected !== owner || !suspended) return;
        if (!initial) return retire();
        const identity = await liveIdentity(expected.environment);
        if (attempt !== validation || expected !== owner || !suspended) return;
        if (!identity || identity !== initial || !draft) return retire();
        restore(draft);
        suspended = false;
        publish();
      });
      return () => { validation++; };
    },
  };
}

export const BotDraftContext = createContext<ReturnType<typeof createRecovery> | null>(null);

export function useBotDraftRoute(route: string, denied: boolean) {
  const [recovery] = useState(createRecovery);
  // A changed navigation target ends ownership even if the member is currently unavailable.
  useLayoutEffect(() => recovery.mount(), [recovery, route]);
  useLayoutEffect(() => {
    if (denied) recovery.suspend();
  }, [denied, recovery]);
  return recovery;
}

export function useBotDraftRecovery() {
  const parent = useContext(BotDraftContext);
  const [standalone] = useState(createRecovery);
  useLayoutEffect(() => parent ? undefined : standalone.mount(), [parent, standalone]);
  const recovery = parent ?? standalone;
  const generation = useSyncExternalStore(recovery.subscribe, recovery.generation);
  return { recovery, generation };
}
