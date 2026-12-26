// The saves of memory files. One save of a file runs at a time, also after the page was left and opened again: a Done
// meanwhile only notes its text. The noted text goes out once when the save before it succeeded, on the revision of that
// answer. After a failure or a conflict nothing goes out by itself, because another device may have saved the file.
import type { MemoryCommandErrorKind, MemoryCommandOutcome, MemoryWriteFileOutcome } from "@goat2/client";
import type { MemoryFileDocument } from "../../host/memory.ts";
import { keptPlace, type KeptStore } from "../../ui-state/keptText.ts";
import type { MemoryEditConflict } from "./MemoryEditor.tsx";

export interface MemoryEditProblem {
  readonly error: string | null;
  readonly conflict: MemoryEditConflict | null;
  /** The save would remove most of the file, so the person has to confirm it. */
  readonly shrink: boolean;
  /** An earlier save of the file had to end first, so this text did not go out. */
  readonly waited: boolean;
}
export const NO_PROBLEM: MemoryEditProblem = { error: null, conflict: null, shrink: false, waited: false };

export interface MemoryFileEdit {
  /** Which edit this is. The answer of a save changes only the edit it was sent for. */
  readonly id: number;
  readonly text: string;
  /** The saved text it goes on from. */
  readonly baseRevision: string | null;
  readonly baseContent: string;
  /** The file as it was then, for an editor whose file is gone by now. */
  readonly file: MemoryFileDocument;
  readonly problem: MemoryEditProblem;
  /** Texts of this edit whose save got no answer. The host may have them. */
  readonly unanswered: readonly string[];
}

export interface MemorySaveRequest {
  readonly editId: number;
  readonly text: string;
  readonly baseRevision: string | undefined;
  /** The open conflict when it was asked for. It is over only when the save succeeds, so a failure puts it back. */
  readonly conflict: MemoryEditConflict | null;
  /** The opened page that asked for it. */
  readonly page: number;
  readonly send: (baseRevision: string | undefined) => Promise<MemoryCommandOutcome<MemoryWriteFileOutcome>>;
  readonly saved: () => void;
}
export interface MemorySave extends MemorySaveRequest {
  readonly id: number;
  readonly next?: MemorySaveRequest | undefined;
}
/** How the last save of a file ended, for an open editor without a change of its own. */
export interface MemorySaveEnd {
  readonly editId: number;
  /** What the editor goes on from. Null closes it, everything was saved. */
  readonly base?: { readonly baseRevision: string; readonly baseContent: string } | null;
  readonly problem?: MemoryEditProblem;
}

let lastId = 0;
export const newMemoryId = () => (lastId += 1);

/** The saves without an answer yet. A record of a save that is not in here is over. */
const running = new Set<number>();
export const isRunning = (save: MemorySave | undefined): save is MemorySave => save !== undefined && running.has(save.id);

/** The answers that say for certain that the host did not save. */
const REFUSED: ReadonlySet<MemoryCommandErrorKind> = new Set(["budget_full", "too_large", "secret_refused", "forgotten", "not_found"]);

export function memoryPlaces(node: string | null, path: string | null) {
  return {
    edit: keptPlace("memory-file", node, path),
    save: keptPlace("memory-save", node, path),
    end: keptPlace("memory-save-end", node, path),
    notSaved: keptPlace("memory-not-saved", node),
    editedFile: keptPlace("memory-edited-file", node),
  };
}

/** The saves of one file on one machine, for the owner of the store. */
export function memorySaves(store: KeptStore<unknown>, node: string | null, path: string) {
  const places = memoryPlaces(node, path);
  const update = <T>(place: string, change: (current: T | undefined) => T | undefined) => store.update(place, change as (current: unknown) => unknown);
  const changeEdit = (id: number, change: (edit: MemoryFileEdit) => MemoryFileEdit | undefined) =>
    update<MemoryFileEdit>(places.edit, (edit) => (edit?.id === id ? change(edit) : edit));
  const theEdit = () => store.get(places.edit) as MemoryFileEdit | undefined;

  /** The file is no longer named as not saved. */
  const settle = () => update<readonly string[]>(places.notSaved, (files) => {
    if (!files?.includes(path)) return files;
    return files.length > 1 ? files.filter((file) => file !== path) : undefined;
  });

  /** Without an edit the page does not open on this file any more. */
  const forgetEditedFile = () => update<string>(places.editedFile, (file) => (file === path && theEdit() === undefined ? undefined : file));

  const run = (request: MemorySaveRequest) => {
    const save: MemorySave = { ...request, id: newMemoryId() };
    running.add(save.id);
    update<MemorySave>(places.save, () => save);
    void request.send(request.baseRevision).then(
      (outcome) => end(save, outcome),
      (error: unknown) => end(save, { ok: false, kind: "failed", message: error instanceof Error ? error.message : String(error) }),
    );
  };

  const end = (save: MemorySave, outcome: MemoryCommandOutcome<MemoryWriteFileOutcome>) => {
    running.delete(save.id);
    const record = store.get(places.save) as MemorySave | undefined;
    const next = record?.id === save.id ? record.next : undefined;
    update<MemorySave>(places.save, (current) => (current?.id === save.id ? undefined : current));
    const value = outcome.ok ? outcome.value : null;
    if (value?.status === "ok") saved(save, value.edit.revision, next, true);
    // A conflict with the very text that was sent is none: the file holds it. A deleted file (no revision) holds nothing.
    else if (value?.status === "conflict" && value.currentRevision !== "" && value.currentContent === save.text) saved(save, value.currentRevision, next, false);
    else notSaved(save, outcome, next);
  };

  /** `byThis`: this save moved the file from its base to `revision`, so nobody else changed it in between. */
  const saved = (save: MemorySave, revision: string, next: MemorySaveRequest | undefined, byThis: boolean) => {
    const same = next?.editId === save.editId;
    const waiting = same && next.text === save.text ? undefined : next;
    const base = { baseRevision: revision, baseContent: save.text };
    const goesOn = same && waiting !== undefined;
    // What was written since then stays, and goes on from what was saved.
    changeEdit(save.editId, (edit) => (goesOn || edit.text !== save.text ? { ...edit, ...base, problem: NO_PROBLEM, unanswered: [] } : undefined));
    update<MemorySaveEnd>(places.end, () => ({ editId: save.editId, base: goesOn ? base : null }));
    forgetEditedFile();
    settle();
    if (waiting) {
      // Another edit goes on from this save only when it began where this save did. Otherwise the host compares its own base.
      const moved = goesOn || (byThis && waiting.baseRevision === save.baseRevision);
      if (moved) changeEdit(waiting.editId, (edit) => ({ ...edit, ...base }));
      run(moved ? { ...waiting, baseRevision: revision } : waiting);
    }
    save.saved();
  };

  const notSaved = (save: MemorySave, outcome: MemoryCommandOutcome<MemoryWriteFileOutcome>, next: MemorySaveRequest | undefined) => {
    let problem: MemoryEditProblem;
    if (!outcome.ok) {
      problem = { ...NO_PROBLEM, error: outcome.message, conflict: save.conflict };
      if (!REFUSED.has(outcome.kind)) changeEdit(save.editId, (edit) => ({ ...edit, unanswered: [...edit.unanswered, save.text] }));
    } else if (outcome.value.status === "conflict") {
      const { currentRevision, currentContent } = outcome.value;
      const edit = theEdit();
      if (edit?.id === save.editId && currentRevision !== "" && edit.unanswered.includes(currentContent)) {
        // An earlier save of this edit arrived after all. Nobody else changed the file.
        if (edit.text === currentContent) { saved({ ...save, text: currentContent }, currentRevision, undefined, false); return; }
        changeEdit(save.editId, (current) => ({ ...current, baseRevision: currentRevision, baseContent: currentContent, unanswered: [] }));
        problem = { ...NO_PROBLEM, waited: true };
      } else problem = { ...NO_PROBLEM, conflict: { currentRevision, currentContent } };
    } else problem = { ...NO_PROBLEM, shrink: true, conflict: save.conflict };
    changeEdit(save.editId, (edit) => ({ ...edit, problem }));
    // What went wrong is not about another edit that waited for this save, but its text did not go out either. Typed back
    // to its start it has nothing to save.
    if (next && next.editId !== save.editId) {
      changeEdit(next.editId, (edit) => (edit.text === edit.baseContent ? undefined : { ...edit, problem: { ...NO_PROBLEM, waited: true } }));
      forgetEditedFile();
    }
    update<MemorySaveEnd>(places.end, () => ({ editId: save.editId, problem }));
    const edit = theEdit();
    if (edit && (edit.id === save.editId || edit.id === next?.editId)) {
      update<readonly string[]>(places.notSaved, (files) => (files?.includes(path) ? files : [...(files ?? []), path]));
    }
  };

  return {
    /** Sends the text, or notes it while another save of the file runs. */
    request: (request: MemorySaveRequest) => {
      settle();
      const save = store.get(places.save) as MemorySave | undefined;
      if (isRunning(save)) update<MemorySave>(places.save, () => ({ ...save, next: request }));
      else run(request);
    },
    /** The person threw the edit away or began another one: what was noted does not go out. */
    dropNoted: () => update<MemorySave>(places.save, (save) => (save?.next ? { ...save, next: undefined } : save)),
    settle,
  };
}
