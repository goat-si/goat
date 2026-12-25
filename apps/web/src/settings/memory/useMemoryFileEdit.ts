// The unsaved edit of one memory file, kept while the app is open, with what went wrong when it was saved. A save can end
// after another file was opened, or after the page was left and opened again. So the edit itself says which revision it
// goes on from and what is wrong with it, and the page names the files that were not saved.
import { useState } from "react";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { keptPlace, readKept, useKeptText } from "../../ui-state/keptText.ts";
import type { MemoryEditConflict } from "./MemoryEditor.tsx";

export interface MemoryEditProblem {
  readonly error: string | null;
  readonly conflict: MemoryEditConflict | null;
  /** The save would remove most of the file, so the person has to confirm it. */
  readonly shrink: boolean;
}
const NO_PROBLEM: MemoryEditProblem = { error: null, conflict: null, shrink: false };

/** The saved text an edit goes on from. */
interface EditBase { readonly baseRevision: string | null; readonly baseContent: string }
const NO_BASE: EditBase = { baseRevision: null, baseContent: "" };

export interface MemoryFileEdit extends EditBase {
  readonly text: string;
  /** The file as it was then, for an editor whose file is gone by now. */
  readonly file: MemoryFileDocument;
  readonly problem?: MemoryEditProblem | undefined;
}

export function useMemoryFileEdit(node: string | null, path: string | null) {
  const client = useOptionalHostClient();
  const place = keptPlace("memory-file", node, path);
  const [edit, keepEdit] = useKeptText<MemoryFileEdit>(place);
  const [notSaved = [], keepNotSaved] = useKeptText<readonly string[]>(keptPlace("memory-not-saved", node));
  // The revision of the last save from here. A page that was opened while the save ran learns from it that it ended.
  const [savedRevision, keepSavedRevision] = useKeptText<string>(keptPlace("memory-saved-revision", node, path));
  const [editing, setEditing] = useState(false);
  const [seenRevision, setSeenRevision] = useState(savedRevision);
  // For an open editor without a change of its own, which has no edit to keep.
  const [own, setOwn] = useState<EditBase & { readonly problem: MemoryEditProblem }>({ ...NO_BASE, problem: NO_PROBLEM });
  // An edit waiting for this file opens the editor on it. When all of it was saved, the editor is done.
  if (edit && !editing) setEditing(true);
  if (seenRevision !== savedRevision) {
    setSeenRevision(savedRevision);
    if (editing && !edit) setEditing(false);
  }
  const { baseRevision, baseContent } = edit ?? own;
  const problem = edit ? edit.problem ?? NO_PROBLEM : own.problem;

  /** `open`: the file is still the open one. */
  const change = (next: Partial<MemoryEditProblem>, open: boolean) => {
    if (open) setOwn((current) => ({ ...current, problem: { ...current.problem, ...next } }));
    keepEdit((current) => current && { ...current, problem: { ...(current.problem ?? NO_PROBLEM), ...next } });
  };
  const settled = () => keepNotSaved((files) => {
    if (path === null || !files?.includes(path)) return files;
    return files.length > 1 ? files.filter((file) => file !== path) : undefined;
  });
  const drop = () => {
    setOwn({ baseRevision, baseContent, problem });
    keepEdit(undefined);
    settled();
  };

  return {
    edit,
    editing,
    baseRevision,
    baseContent,
    problem,
    /** The files whose last save failed and whose edit still waits. */
    notSaved,
    /** Opens the editor on a saved text. */
    start: (revision: string | null, content: string) => {
      setOwn({ baseRevision: revision, baseContent: content, problem: NO_PROBLEM });
      setEditing(true);
    },
    /** Closes the editor. An edit stays, and opens it again. */
    close: () => {
      setOwn({ ...NO_BASE, problem: NO_PROBLEM });
      setEditing(false);
    },
    write: (text: string, file: MemoryFileDocument) => {
      keepEdit((current) => (current ? { ...current, text, file } : { text, file, baseRevision, baseContent, problem }));
    },
    drop,
    /** Goes on from another revision with the same text. */
    rebase: (revision: string | null) => {
      setOwn((current) => ({ ...current, baseRevision: revision }));
      keepEdit((current) => current && { ...current, baseRevision: revision });
    },
    dismissShrink: () => change({ shrink: false }, true),
    saving: (open: boolean) => { change({ error: null }, open); settled(); },
    failed: (next: Partial<MemoryEditProblem>, open: boolean) => {
      change(next, open);
      if (path !== null && readKept(client, place) !== undefined) keepNotSaved((files) => (files?.includes(path) ? files : [...(files ?? []), path]));
    },
    /** Whether the edit goes on from this revision already, so that finding it on the host is no change of another device. */
    goesOnFrom: (revision: string) => readKept<MemoryFileEdit>(client, place)?.baseRevision === revision,
    /** Only what was saved goes. What was written since then stays and goes on from there. Returns whether some did. */
    saved: (text: string, revision: string): boolean => {
      keepEdit((current) => (current === undefined || current.text === text ? undefined : { ...current, baseRevision: revision, baseContent: text, problem: undefined }));
      keepSavedRevision(revision);
      settled();
      return readKept(client, place) !== undefined;
    },
  };
}
