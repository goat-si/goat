// The unsaved edit of one memory file, kept while the app is open, with what went wrong when it was saved. A save can end
// after another file was opened, or after the page was left and opened again (memorySaves.ts). So the edit itself says
// which revision it goes on from and what is wrong with it, and the page names the files that were not saved.
import { useState } from "react";
import type { HostClient } from "../../host/client.ts";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { keptStoreOf, useKeptText } from "../../ui-state/keptText.ts";
import {
  isRunning, memoryPlaces, memorySaves, newMemoryId, NO_PROBLEM,
  type MemoryEditProblem, type MemoryFileEdit, type MemorySave, type MemorySaveEnd, type MemorySaveRequest,
} from "./memorySaves.ts";

/** The open editor. It is all there is while nothing was changed in it. */
type OpenEditor = Pick<MemoryFileEdit, "id" | "baseRevision" | "baseContent" | "problem"> & { readonly path: string };

/** `client`: the one of this window, also for the files of another machine. */
export function useMemoryFileEdit(client: HostClient, node: string | null, path: string | null) {
  const places = memoryPlaces(node, path);
  const [edit, keepEdit] = useKeptText<MemoryFileEdit>(places.edit);
  const [notSaved = []] = useKeptText<readonly string[]>(places.notSaved);
  const [save] = useKeptText<MemorySave>(places.save);
  const [end] = useKeptText<MemorySaveEnd>(places.end);
  const [page] = useState(newMemoryId);
  const [seenEnd, setSeenEnd] = useState(end);
  const [opened, setOpened] = useState<OpenEditor | null>(null);
  const own = opened !== null && opened.path === path ? opened : null;
  const saves = path === null ? null : memorySaves(keptStoreOf(client), node, path);

  // An edit waiting for this file opens the editor on it.
  if (edit && path !== null && own?.id !== edit.id) {
    setOpened({ path, id: edit.id, baseRevision: edit.baseRevision, baseContent: edit.baseContent, problem: NO_PROBLEM });
  }
  // A save of the open editor ended, maybe one that began before this page was opened.
  if (seenEnd !== end) {
    setSeenEnd(end);
    if (end && own?.id === end.editId) {
      if (end.base === null) setOpened(null);
      else setOpened({ ...own, ...end.base, problem: end.problem ?? NO_PROBLEM });
    }
  }

  const { baseRevision, baseContent, problem } = edit ?? own ?? { baseRevision: null, baseContent: "", problem: NO_PROBLEM };
  const running = isRunning(save) ? save : undefined;
  const change = (next: Partial<MemoryEditProblem>) => {
    setOpened((current) => current && { ...current, problem: { ...current.problem, ...next } });
    keepEdit((current) => current && { ...current, problem: { ...current.problem, ...next } });
  };
  const drop = () => {
    keepEdit(undefined);
    saves?.dropNoted();
    saves?.settle();
  };

  return {
    edit,
    editing: edit !== undefined || own !== null,
    baseRevision,
    baseContent,
    problem,
    /** This page waits for the answer to its Done. */
    saving: running !== undefined && (running.next ?? running).page === page,
    /** The files whose last save failed and whose edit still waits. */
    notSaved,
    /** Opens the editor on a saved text, as another edit. */
    start: (revision: string | null, content: string) => {
      saves?.dropNoted();
      if (path !== null) setOpened({ path, id: newMemoryId(), baseRevision: revision, baseContent: content, problem: NO_PROBLEM });
    },
    /** Closes the editor. An edit stays, and opens it again. */
    close: () => setOpened(null),
    /** Returns whether there is an edit now. Back at the saved text there is none. */
    write: (text: string, file: MemoryFileDocument): boolean => {
      const id = edit?.id ?? own?.id ?? newMemoryId();
      // The host has another text soon, or may have it already: then the saved text of before is a change too.
      const onItsWay = running?.editId === id || running?.next?.editId === id || (edit?.unanswered.length ?? 0) > 0;
      if (text === baseContent && !onItsWay) {
        // Nothing is left to save. That another device saved is still so.
        setOpened((current) => current && { ...current, baseRevision, baseContent, problem: { ...NO_PROBLEM, conflict: problem.conflict } });
        drop();
        return false;
      }
      keepEdit((current) => (current ? { ...current, text, file } : { id, text, file, baseRevision, baseContent, problem, unanswered: [] }));
      return true;
    },
    /** The person throws the edit away. */
    drop,
    /** Goes on from another revision with the same text. */
    rebase: (revision: string) => {
      setOpened((current) => current && { ...current, baseRevision: revision });
      keepEdit((current) => current && { ...current, baseRevision: revision });
    },
    dismissShrink: () => change({ shrink: false }),
    save: (request: Omit<MemorySaveRequest, "editId" | "page">) => {
      change(NO_PROBLEM);
      saves?.request({ ...request, editId: edit?.id ?? own?.id ?? newMemoryId(), page });
    },
  };
}
