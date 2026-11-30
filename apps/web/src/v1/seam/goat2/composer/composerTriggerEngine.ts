// Composer trigger detection (@, #, $, /), Escape-dismiss state machine, ProseMirror caret-to-trigger mapping,
// and keyboard routing for GOAT 2's TipTap composer (W5-S2).
// Wraps lifted read-only apps/web/src/v1/packages/shared/src/composerTrigger.ts and adapts GOAT v1
// apps/web/src/components/chat/useComposerTriggerState.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import { useCallback, useRef, useState } from "react";
import type { EditorState } from "@tiptap/pm/state";
import {
  composerFileLinkPath,
  detectComposerTrigger,
  isCurrencyAmountQuery,
  isPathWord,
  replaceTextRange,
  serializeComposerFileLink,
  type ComposerTrigger,
  type ComposerTriggerKind,
} from "../../../packages/shared/src/composerTrigger.ts";

export {
  composerFileLinkPath,
  detectComposerTrigger,
  isCurrencyAmountQuery,
  isPathWord,
  replaceTextRange,
  serializeComposerFileLink,
  type ComposerTrigger,
  type ComposerTriggerKind,
};

/** Trigger match anchored in a ProseMirror document (includes exact PM positions and trailing space info). */
export interface EditorTriggerMatch extends ComposerTrigger {
  /** ProseMirror document start position of the trigger token (inclusive). */
  readonly pmFrom: number;
  /** ProseMirror document end position of the trigger token (exclusive, typically caret). */
  readonly pmTo: number;
  /** True when the character immediately following pmTo in the same textblock is an ASCII space. */
  readonly hasTrailingSpace: boolean;
}

/**
 * Pure string trigger wrapper around lifted `detectComposerTrigger`.
 * Preserves `isPathWord` (suppresses `/` inside paths like `foo/bar` or `/usr/bin`)
 * and `isCurrencyAmountQuery` (ignores `$5`, `$10k`, `$9.99`).
 */
export function detectComposerTriggerAtCursor(
  text: string,
  cursor: number,
): ComposerTrigger | null {
  return detectComposerTrigger(text, cursor);
}

/**
 * Returns true when two triggers refer to the same token position and kind.
 * Uses `pmFrom` when both carry ProseMirror positions, falling back to `rangeStart`.
 */
export function isSameComposerTrigger(
  a: ComposerTrigger | EditorTriggerMatch | null,
  b: ComposerTrigger | EditorTriggerMatch | null,
): boolean {
  if (a === null || b === null) return false;
  if (a.kind !== b.kind) return false;
  if ("pmFrom" in a && "pmFrom" in b) {
    return a.pmFrom === b.pmFrom;
  }
  return a.rangeStart === b.rangeStart;
}

/** Returns true when the current selection sits inside a ProseMirror `codeBlock`. */
function isSelectionInCodeBlock(state: EditorState): boolean {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth > 0; depth -= 1) {
    if ($from.node(depth).type.name === "codeBlock") return true;
  }
  return false;
}

/**
 * Inspects a ProseMirror `EditorState` at a collapsed caret and detects an active `@`, `#`, `$`, or `/` trigger.
 * Scans only the contiguous text run around the caret within the current textblock so inline atom chips and
 * hardBreaks act as clean token boundaries. Suppressed inside `codeBlock` nodes and non-empty selections.
 */
export function detectTriggerInEditorState(state: EditorState): EditorTriggerMatch | null {
  const { selection } = state;
  if (!selection.empty) return null;
  if (isSelectionInCodeBlock(state)) return null;

  const { $from } = selection;
  const parent = $from.parent;
  if (!parent.isTextblock) return null;
  // Suppress triggers inside inline `code` marks.
  const activeMarks = state.storedMarks ?? $from.marks();
  if (activeMarks.some((mark) => mark.type.name === "code")) return null;

  const parentStart = $from.start();
  const caretOffset = $from.parentOffset;

  // Walk direct inline children of the textblock to isolate the contiguous text run containing the caret.
  let runStartOffset = 0;
  let runText = "";
  let foundRun = false;

  let offset = 0;
  for (let i = 0; i < parent.childCount; i += 1) {
    const child = parent.child(i);
    const childEnd = offset + child.nodeSize;
    if (child.isText) {
      const text = child.text ?? "";
      if (!foundRun) {
        if (caretOffset >= offset && caretOffset <= childEnd) {
          // Continue accumulating contiguous text nodes containing the caret.
          runStartOffset = offset;
          runText = text;
          foundRun = true;
          // Extend backward if previous sibling was also text (e.g., different mark boundary).
          let backOffset = offset;
          let backIndex = i - 1;
          while (backIndex >= 0) {
            const prev = parent.child(backIndex);
            if (!prev.isText) break;
            backOffset -= prev.nodeSize;
            runText = (prev.text ?? "") + runText;
            runStartOffset = backOffset;
            backIndex -= 1;
          }
        }
      } else {
        // Already in the contiguous text run containing caret: append trailing text for `isPathWord` lookahead.
        runText += text;
      }
    } else if (foundRun) {
      // Non-text inline node (atom chip or hardBreak) terminates the contiguous text run.
      break;
    }
    offset = childEnd;
  }

  if (!foundRun || runText.length === 0) return null;

  const localCursor = caretOffset - runStartOffset;
  if (localCursor <= 0 || localCursor > runText.length) return null;

  const detected = detectComposerTrigger(runText, localCursor);
  if (!detected) return null;

  const pmFrom = parentStart + runStartOffset + detected.rangeStart;
  const pmTo = parentStart + runStartOffset + detected.rangeEnd;
  const hasTrailingSpace = runText[detected.rangeEnd] === " ";

  return {
    ...detected,
    pmFrom,
    pmTo,
    hasTrailingSpace,
  };
}

/**
 * Pure Escape-dismiss trigger state machine mirroring GOAT v1 `useComposerTriggerState.ts`:
 * - Edits open suggestions unless `Escape` dismissed that exact trigger range.
 * - Caret moves without an edit ONLY close (never re-open a closed/dismissed trigger).
 * - `dismiss` suppresses the current trigger range until the user edits outside it or resets.
 */
export interface ComposerTriggerMachine<T extends ComposerTrigger = EditorTriggerMatch> {
  readonly getActive: () => T | null;
  readonly getDismissed: () => T | null;
  readonly onEdit: (candidate: T | null) => T | null;
  readonly onCaretMove: (candidate: T | null) => T | null;
  readonly dismiss: (candidate?: T | null) => void;
  readonly reset: (candidate?: T | null) => T | null;
}

export function createComposerTriggerMachine<T extends ComposerTrigger = EditorTriggerMatch>(
  initial: T | null = null,
): ComposerTriggerMachine<T> {
  let active: T | null = initial;
  let dismissed: T | null = null;

  return {
    getActive: () => active,
    getDismissed: () => dismissed,
    onEdit: (candidate) => {
      if (isSameComposerTrigger(dismissed, candidate)) {
        active = null;
        return null;
      }
      dismissed = null;
      active = candidate;
      return active;
    },
    onCaretMove: (candidate) => {
      if (!isSameComposerTrigger(dismissed, candidate)) {
        dismissed = null;
      }
      active = isSameComposerTrigger(active, candidate) ? candidate : null;
      return active;
    },
    dismiss: (candidate) => {
      dismissed = candidate !== undefined ? candidate : active;
      active = null;
    },
    reset: (candidate = null) => {
      dismissed = null;
      active = candidate;
      return active;
    },
  };
}

export interface UseComposerTriggerStateResult<T extends ComposerTrigger = EditorTriggerMatch> {
  readonly trigger: T | null;
  /** Synchronous ref-backed reader for keydown handlers running before React commits state. */
  readonly getActiveTrigger: () => T | null;
  readonly onEdit: (candidate: T | null) => void;
  readonly onCaretMove: (candidate: T | null) => void;
  readonly dismissTrigger: (candidate?: T | null) => void;
  readonly resetTrigger: (candidate?: T | null) => void;
}

/** React hook wrapping `createComposerTriggerMachine` with synchronous ref reads for ProseMirror key handlers. */
export function useComposerTriggerState<T extends ComposerTrigger = EditorTriggerMatch>(
  initialTrigger: T | null = null,
): UseComposerTriggerStateResult<T> {
  const machineRef = useRef<ComposerTriggerMachine<T> | null>(null);
  if (!machineRef.current) {
    machineRef.current = createComposerTriggerMachine<T>(initialTrigger);
  }
  const [trigger, setTrigger] = useState<T | null>(initialTrigger);

  const sync = useCallback((next: T | null) => {
    setTrigger((prev) => {
      if (prev === next) return prev;
      if (
        prev !== null &&
        next !== null &&
        prev.kind === next.kind &&
        prev.query === next.query &&
        prev.rangeStart === next.rangeStart &&
        prev.rangeEnd === next.rangeEnd &&
        ("pmFrom" in prev ? prev.pmFrom : -1) === ("pmFrom" in next ? next.pmFrom : -1) &&
        ("pmTo" in prev ? prev.pmTo : -1) === ("pmTo" in next ? next.pmTo : -1)
      ) {
        return prev;
      }
      return next;
    });
  }, []);

  const getActiveTrigger = useCallback(() => machineRef.current!.getActive(), []);

  const onEdit = useCallback(
    (candidate: T | null) => {
      sync(machineRef.current!.onEdit(candidate));
    },
    [sync],
  );

  const onCaretMove = useCallback(
    (candidate: T | null) => {
      sync(machineRef.current!.onCaretMove(candidate));
    },
    [sync],
  );

  const dismissTrigger = useCallback(
    (candidate?: T | null) => {
      machineRef.current!.dismiss(candidate);
      sync(null);
    },
    [sync],
  );

  const resetTrigger = useCallback(
    (candidate?: T | null) => {
      sync(machineRef.current!.reset(candidate ?? null));
    },
    [sync],
  );

  return {
    trigger,
    getActiveTrigger,
    onEdit,
    onCaretMove,
    dismissTrigger,
    resetTrigger,
  };
}

export interface TriggerKeyEventLike {
  readonly key: string;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly ctrlKey: boolean;
  readonly metaKey: boolean;
  readonly isComposing?: boolean;
  readonly keyCode?: number;
}

export type TriggerKeyAction =
  | { readonly type: "highlight"; readonly nextIndex: number }
  | { readonly type: "accept"; readonly index: number }
  | { readonly type: "dismiss" };

/**
 * Pure keyboard router while the composer trigger popover is open.
 * Must run BEFORE Enter-to-send, BEFORE ArrowUp/ArrowDown prompt history, and BEFORE window Escape stop-turn!
 */
export function routeTriggerMenuKeyDown(input: {
  readonly open: boolean;
  readonly event: TriggerKeyEventLike;
  readonly itemCount: number;
  readonly highlightedIndex: number;
}): TriggerKeyAction | null {
  const { open, event, itemCount, highlightedIndex } = input;
  if (!open) return null;
  if (event.isComposing || event.keyCode === 229) return null;
  if (event.metaKey || event.ctrlKey || event.altKey) return null;

  if (event.key === "Escape" && !event.shiftKey) {
    return { type: "dismiss" };
  }

  if (event.shiftKey) return null;

  if (event.key === "ArrowDown" && itemCount > 0) {
    const base = highlightedIndex >= 0 && highlightedIndex < itemCount ? highlightedIndex : -1;
    return { type: "highlight", nextIndex: (base + 1) % itemCount };
  }

  if (event.key === "ArrowUp" && itemCount > 0) {
    const base = highlightedIndex >= 0 && highlightedIndex < itemCount ? highlightedIndex : 0;
    return { type: "highlight", nextIndex: (base - 1 + itemCount) % itemCount };
  }

  if ((event.key === "Enter" || event.key === "Tab") && itemCount > 0) {
    const index = highlightedIndex >= 0 && highlightedIndex < itemCount ? highlightedIndex : 0;
    return { type: "accept", index };
  }

  return null;
}

/**
 * Computes the replacement string and trailing-space swallow count when accepting a trigger item into plain text.
 * Swallows a single existing trailing space at `rangeEnd` so replacements never introduce double spaces.
 */
export function replaceTriggerRangeCleanly(
  text: string,
  rangeStart: number,
  rangeEnd: number,
  insertion: string,
  options?: { readonly appendSpace?: boolean },
): { readonly text: string; readonly cursor: number } {
  const safeStart = Math.max(0, Math.min(text.length, rangeStart));
  const safeEnd = Math.max(safeStart, Math.min(text.length, rangeEnd));
  const appendSpace = options?.appendSpace ?? true;
  const swallowEnd = appendSpace && text[safeEnd] === " " ? safeEnd + 1 : safeEnd;
  const replacement = appendSpace ? `${insertion} ` : insertion;
  return replaceTextRange(text, safeStart, swallowEnd, replacement);
}
