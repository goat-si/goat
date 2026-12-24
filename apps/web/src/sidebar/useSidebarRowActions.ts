// The sidebar list's row callbacks that read its row refs (ThreadSidebarList.tsx), made once per list.
import { useRef, useState } from "react";
import type { ScopedThreadRef } from "@goat2/contracts";
import { scopedThreadKey } from "@goat2/client/scoped-refs";
import type { SnoozePreset } from "@goat2/client/snooze-presets";
import { remoteActionDetail } from "../host/remoteAction.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import { toastManager } from "../components/ui/toast.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import type { ThreadSidebarListProps } from "./ThreadSidebarList.tsx";
import "../i18n/groups/threadView.ts";
import { webT } from "../i18n/index.ts";

const threadIdOf = (ref: ScopedThreadRef) => ref.threadId as string;

// Row shortcuts act on the bare thread id, which this host resolves to ITS thread (a local one with the same id wins):
// a remote row says why instead, like rename (the host forwards none of these; REMOTE_THREAD_OPS). A host with
// remoteThreadCommands forwards these to the row's machine (HostClient adds it): only an older host refuses.
function refusedRemote(
  remoteCommandsRef: { readonly current: boolean | null },
  cardByKeyRef: { readonly current: ReadonlyMap<string, Goat2SidebarCard> },
  ref: ScopedThreadRef,
  action: string,
): boolean {
  const machine = remoteCommandsRef.current === true ? undefined : cardByKeyRef.current.get(scopedThreadKey(ref))?.machine;
  if (machine) toastManager.add({ type: "error", title: remoteActionDetail(action, machine, remoteCommandsRef.current) });
  return Boolean(machine);
}

// The row's machine-scoped key: HostClient sends it to the row's own machine (a bare id would let a local thread with
// the same id win).
function rowThreadKey(cardByKeyRef: { readonly current: ReadonlyMap<string, Goat2SidebarCard> }, ref: ScopedThreadRef): string {
  return threadKey(threadIdOf(ref), cardByKeyRef.current.get(scopedThreadKey(ref))?.machine);
}

type RowActions = Pick<ThreadSidebarListProps, "onOpenThread" | "onRename" | "onSettle" | "onUnsettle" | "onSnooze" | "onUnsnooze" | "onUnpin">;

export function useSidebarRowActions(
  actions: RowActions,
  { cardByKeyRef, remoteCommandsRef, openMenuRef, setRenaming }: {
    readonly cardByKeyRef: { readonly current: ReadonlyMap<string, Goat2SidebarCard> };
    readonly remoteCommandsRef: { readonly current: boolean | null };
    readonly openMenuRef: { readonly current: (key: string, position: { x: number; y: number }) => void };
    readonly setRenaming: (renaming: { key: string; title: string } | null) => void;
  },
) {
  const latestRowActions = useLatestRef(actions);
  // The callbacks that read the row refs are made once and call the latest props.on* (the stable wrappers above), as
  // delegatedHandlers does: React Compiler cannot prove a useCallback over these refs stays memoized.
  const [rowActions] = useState(() => ({
    handleThreadClick: (_event: unknown, ref: ScopedThreadRef) => {
      const card = cardByKeyRef.current.get(scopedThreadKey(ref));
      const fallbackMachine = ref.environmentId === GOAT2_ENVIRONMENT_ID ? undefined : { nodeId: ref.environmentId };
      latestRowActions.current.onOpenThread(threadKey(threadIdOf(ref), card?.machine ?? fallbackMachine));
    },
    handleStartRename: (ref: ScopedThreadRef, title: string) => {
      const card = cardByKeyRef.current.get(scopedThreadKey(ref));
      if (card?.machine && remoteCommandsRef.current !== true) { toastManager.add({ type: "error", title: remoteActionDetail(webT("thread.rename.title"), card.machine, remoteCommandsRef.current) }); return; }
      setRenaming({ key: scopedThreadKey(ref), title });
    },
    // A remote row renames on its machine when this host forwards rename_thread (remoteThreadCommands), by its
    // machine-scoped key so a local thread with the same id is never renamed instead.
    handleCommitRename: (ref: ScopedThreadRef, title: string) => {
      setRenaming(null);
      const next = title.trim();
      const card = cardByKeyRef.current.get(scopedThreadKey(ref));
      if (card?.machine && remoteCommandsRef.current !== true) { toastManager.add({ type: "error", title: remoteActionDetail(webT("thread.rename.title"), card.machine, remoteCommandsRef.current) }); return; }
      if (next && next !== card?.title) latestRowActions.current.onRename(threadKey(threadIdOf(ref), card?.machine), next);
    },
    handleRowContextMenu: (ref: ScopedThreadRef, position: { x: number; y: number }) => {
      openMenuRef.current(scopedThreadKey(ref), position);
    },
    // refusedRemote and rowThreadKey: row shortcuts act on the row's machine-scoped key, or say why a remote row cannot.
    handleSettle: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, webT("threadView.settleThread"))) latestRowActions.current.onSettle(rowThreadKey(cardByKeyRef, ref));
    },
    handleUnsettle: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, webT("threadView.unsettleThread"))) latestRowActions.current.onUnsettle(rowThreadKey(cardByKeyRef, ref));
    },
    handleSnooze: (ref: ScopedThreadRef, preset: Pick<SnoozePreset, "snoozedUntil">) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, webT("sidebar.snooze.button"))) latestRowActions.current.onSnooze(rowThreadKey(cardByKeyRef, ref), preset.snoozedUntil);
    },
    handleUnsnooze: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, webT("threadView.unsnoozeThread"))) latestRowActions.current.onUnsnooze(rowThreadKey(cardByKeyRef, ref));
    },
    handleUnpin: (ref: ScopedThreadRef) => {
      if (!refusedRemote(remoteCommandsRef, cardByKeyRef, ref, webT("sidebar.row.unpinThread"))) latestRowActions.current.onUnpin(rowThreadKey(cardByKeyRef, ref));
    },
  }));
  return rowActions;
}
