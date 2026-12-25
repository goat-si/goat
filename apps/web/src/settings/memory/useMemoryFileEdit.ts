// The unsaved edit of one memory file, kept while the app is open, with what went wrong when it was saved. A save can end
// after another file was opened, so its problem belongs to the edit, and the page names the files that were not saved.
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

/** The text and the revision it started from. */
export interface MemoryFileEdit {
  readonly text: string;
  /** The file as it was then, for an editor whose file is gone by now. */
  readonly file: MemoryFileDocument;
  readonly baseRevision: string | null;
  readonly baseContent: string;
  readonly problem?: MemoryEditProblem | undefined;
}

export function useMemoryFileEdit(node: string | null, path: string | null) {
  const client = useOptionalHostClient();
  const place = keptPlace("memory-file", node, path);
  const [edit, keepEdit] = useKeptText<MemoryFileEdit>(place);
  const [notSaved = [], keepNotSaved] = useKeptText<readonly string[]>(keptPlace("memory-not-saved", node));
  // For an open editor without a change of its own, which has no edit to keep.
  const [own, setOwn] = useState(NO_PROBLEM);

  /** `open`: the file is still the open one. */
  const change = (next: Partial<MemoryEditProblem>, open: boolean) => {
    if (open) setOwn((problem) => ({ ...problem, ...next }));
    keepEdit((current) => current && { ...current, problem: { ...(current.problem ?? NO_PROBLEM), ...next } });
  };
  const settled = () => keepNotSaved((files) => {
    if (path === null || !files?.includes(path)) return files;
    return files.length > 1 ? files.filter((file) => file !== path) : undefined;
  });

  return {
    edit,
    problem: edit ? edit.problem ?? NO_PROBLEM : own,
    /** The files whose last save failed and whose edit still waits. */
    notSaved,
    write: (next: Omit<MemoryFileEdit, "problem">) => keepEdit((current) => ({ ...next, problem: current?.problem ?? own })),
    rebase: (baseRevision: string | null) => keepEdit((current) => current && { ...current, baseRevision }),
    drop: () => { keepEdit(undefined); settled(); },
    /** The editor closed or opened: a problem of a file without an edit is over. */
    resetProblem: () => setOwn(NO_PROBLEM),
    dismissShrink: () => change({ shrink: false }, true),
    saving: () => { change({ error: null }, true); settled(); },
    failed: (next: Partial<MemoryEditProblem>, open: boolean) => {
      change(next, open);
      if (path !== null && readKept(client, place) !== undefined) keepNotSaved((files) => (files?.includes(path) ? files : [...(files ?? []), path]));
    },
    /** Only what was saved goes. What was written since then stays, and the problem was not about it. */
    saved: (text: string) => {
      keepEdit((current) => (current === undefined || current.text === text ? undefined : { ...current, problem: undefined }));
      settled();
    },
  };
}
