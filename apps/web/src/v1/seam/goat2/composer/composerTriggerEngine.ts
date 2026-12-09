// Composer trigger detection (@, #, $, /), Escape-dismiss state machine, ProseMirror caret-to-trigger mapping,
// and keyboard routing for GOAT 2's TipTap composer (W5-S2).
// Wraps lifted read-only packages/v1/shared/src/composerTrigger.ts and adapts GOAT v1
// apps/web/src/components/chat/useComposerTriggerState.ts (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
import { useCallback, useRef, useState } from "react";
import type { EditorState } from "@tiptap/pm/state";
import { isCursorInMarkdownCodeContext } from "./composerMarkdownCodeContext.ts";
import {
  composerFileLinkPath,
  detectComposerTrigger,
  isCurrencyAmountQuery,
  isPathWord,
  replaceTextRange,
  serializeComposerFileLink,
  type ComposerTrigger,
  type ComposerTriggerKind,
} from "../../../../../../../packages/v1/shared/src/composerTrigger.ts";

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
const SKILL_TOKEN_START_PATTERN = /^[\p{L}_]/u;
const MENTION_MULTI_TOKEN_MAX_CHARS = 32;
const MENTION_MULTI_TOKEN_MAX_SPACES = 2;

function isTriggerBoundaryBefore(text: string, index: number): boolean {
  if (index <= 0) return true;
  const ch = text[index - 1] ?? "";
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "(";
}

/**
 * GOAT 2 unified composer trigger detection:
 * - `@` and `$` trigger ONLY at start of input, after whitespace, or after `(` (prevents `a@b.com`, `foo$bar`)
 * - `$` requires empty query (just typed `$`) or letter/valid skill token start (rejects `$5`, `$10k`, `$9.99`, `($5)`)
 * - `@` supports bounded multi-token queries (e.g. `@pr 123`) while rejecting newlines and double spaces
 * - Preserves lifted `/` path guard and `#` pull-request trigger detection
 */
export function detectComposerTriggerAtCursor(
  text: string,
  cursorInput: number,
): ComposerTrigger | null {
  const cursor = Number.isFinite(cursorInput)
    ? Math.max(0, Math.min(text.length, Math.floor(cursorInput)))
    : text.length;
  if (cursor <= 0) return null;

  // 1. Check for `@` trigger, allowing up to 2 spaces for multi-token queries (e.g. `@pr 123`).
  let scan = cursor - 1;
  let spacesSeen = 0;
  let prevWasSpace = false;
  while (scan >= 0 && cursor - scan <= MENTION_MULTI_TOKEN_MAX_CHARS + 1) {
    const ch = text[scan] ?? "";
    if (ch === "\n" || ch === "\r" || ch === "\t") break;
    if (ch === " ") {
      if (prevWasSpace) break; // double space terminates mention query
      spacesSeen += 1;
      if (spacesSeen > MENTION_MULTI_TOKEN_MAX_SPACES) break;
      prevWasSpace = true;
      scan -= 1;
      continue;
    }
    prevWasSpace = false;
    if (ch === "@" && isTriggerBoundaryBefore(text, scan)) {
      const query = text.slice(scan + 1, cursor);
      if (!query.includes("  ")) {
        return {
          kind: "path",
          query,
          rangeStart: scan,
          rangeEnd: cursor,
        };
      }
      break;
    }
    scan -= 1;
  }

  // 2. Check current whitespace/paren-delimited token for `$` (including `($cxc`).
  let tokStart = cursor - 1;
  while (tokStart >= 0) {
    const ch = text[tokStart] ?? "";
    if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "(") break;
    tokStart -= 1;
  }
  const tokenStart = tokStart + 1;
  const token = text.slice(tokenStart, cursor);
  const currencyPrefix = /^\p{Sc}/u.exec(token);
  if (currencyPrefix && isTriggerBoundaryBefore(text, tokenStart)) {
    const query = token.slice(currencyPrefix[0].length);
    if (isCurrencyAmountQuery(query)) return null;
    if (query.length > 0 && !SKILL_TOKEN_START_PATTERN.test(query)) return null;
    return {
      kind: "skill",
      query,
      rangeStart: tokenStart,
      rangeEnd: cursor,
    };
  }

  // 3. Delegate `/` and `#` to lifted `detectComposerTrigger`.
  const fallback = detectComposerTrigger(text, cursor);
  if (!fallback) return null;
  if (fallback.kind === "path" || fallback.kind === "skill") {
    return null;
  }
  return fallback;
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

// Exclude already parsed code; its literal contents must not affect later prose.
function typedMarkdownBeforeCursor(state: EditorState): string {
  const end = state.selection.from;
  let text = "";
  state.doc.nodesBetween(0, end, (node, pos) => {
    if (node.type.name === "codeBlock") {
      text += "\n\n";
      return false;
    }
    if (node.isTextblock && text.length > 0) text += "\n\n";
    if (node.type.name === "hardBreak") text += "\n";
    if (node.isText) {
      const part = (node.text ?? "").slice(0, Math.max(0, end - pos));
      text += node.marks.some((mark) => mark.type.name === "code") ? " ".repeat(part.length) : part;
    }
    return true;
  });
  return text;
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

  const detected = detectComposerTriggerAtCursor(runText, localCursor);
  if (!detected) return null;
  const precedingText = typedMarkdownBeforeCursor(state);
  if (isCursorInMarkdownCodeContext(precedingText, precedingText.length)) return null;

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
  if (machineRef.current === null) {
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
  | { readonly type: "retry" }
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
  /** Optional indices where each visual section starts, enabling Option+Up / Option+Down section jumps. */
  readonly sectionStarts?: ReadonlyArray<number> | undefined;
  /** True when the footer renders a keyboard-reachable Retry action at virtual index `itemCount`. */
  readonly hasRetryAction?: boolean | undefined;
  /** True when displayed items are stale for a pending refined query, requiring explicit highlight before Enter/Tab accepts. */
  readonly requireExplicitSelection?: boolean | undefined;
}): TriggerKeyAction | null {
  const {
    open,
    event,
    itemCount,
    highlightedIndex,
    sectionStarts,
    hasRetryAction = false,
    requireExplicitSelection = false,
  } = input;
  if (!open) return null;
  if (event.isComposing || event.keyCode === 229) return null;
  if (event.metaKey || event.ctrlKey) return null;

  // Option+ArrowDown / Option+ArrowUp jumps between sections when multiple sections exist.
  if (event.altKey) {
    if (event.shiftKey || itemCount === 0) return null;
    const starts =
      sectionStarts && sectionStarts.length > 0 ? sectionStarts : [0];
    if (event.key === "ArrowDown") {
      const next = starts.find((idx) => idx > highlightedIndex);
      return { type: "highlight", nextIndex: next ?? starts[0] ?? 0 };
    }
    if (event.key === "ArrowUp") {
      let prev: number | undefined;
      for (let i = starts.length - 1; i >= 0; i -= 1) {
        const s = starts[i];
        if (s !== undefined && s < highlightedIndex) {
          prev = s;
          break;
        }
      }
      return { type: "highlight", nextIndex: prev ?? starts.at(-1) ?? 0 };
    }
    return null;
  }

  if (event.key === "Escape" && !event.shiftKey) {
    return { type: "dismiss" };
  }

  if (event.shiftKey) return null;

  if (itemCount === 0 && hasRetryAction) {
    if (event.key === "ArrowDown") {
      return { type: "highlight", nextIndex: 0 };
    }
    if (event.key === "ArrowUp") {
      return { type: "highlight", nextIndex: highlightedIndex === 0 ? -1 : 0 };
    }
    if ((event.key === "Enter" || event.key === "Tab") && highlightedIndex === 0) {
      return { type: "retry" };
    }
    return null;
  }

  const slotCount = hasRetryAction ? itemCount + 1 : itemCount;

  if (event.key === "ArrowDown" && slotCount > 0) {
    const base = highlightedIndex >= 0 && highlightedIndex < slotCount ? highlightedIndex : -1;
    return { type: "highlight", nextIndex: (base + 1) % slotCount };
  }

  if (event.key === "ArrowUp" && slotCount > 0) {
    const base = highlightedIndex >= 0 && highlightedIndex < slotCount ? highlightedIndex : 0;
    return { type: "highlight", nextIndex: (base - 1 + slotCount) % slotCount };
  }

  if ((event.key === "Enter" || event.key === "Tab") && slotCount > 0) {
    if (hasRetryAction && highlightedIndex === itemCount) {
      return { type: "retry" };
    }
    if (itemCount > 0) {
      if (requireExplicitSelection && (highlightedIndex < 0 || highlightedIndex >= itemCount)) {
        return null;
      }
      const index = highlightedIndex >= 0 && highlightedIndex < itemCount ? highlightedIndex : 0;
      return { type: "accept", index };
    }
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
