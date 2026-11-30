// Decides whether the unified composer renders as a compact 1-line pill
// (+ / single-line editor / controls / send) or auto-expands to the 2-row tray.
// Adapted from Synara's useComposerSingleRow hysteresis model (MIT, Copyright 2026 T3 Tools Inc.
// and Emanuele Di Pietro; docs/PROVENANCE.md) + GOAT 1 isComposerResting:
// - Expands immediately on newline, multi-block content, wrapped line, large-paste chips,
//   open dock/drawer, editing state, attachments/review comments, cramped editor slot (< 190px),
//   0px editor slot, or narrow surface width (< 460px).
// - Records single-row chrome width & rejected input so expanding to the wider 2-row editor
//   never oscillates back into compact mode while typing near the right edge.
// - Defers layout flips during active CJK IME composition (compositionstart..compositionend).
// - Collapses cleanly back to the 1-line pill when cleared or shortened well below slot width.
import { useLayoutEffect, useRef, useState, type RefObject } from "react";

const EDITOR_SELECTOR = '[data-testid="composer-editor"]';
const EDITOR_CONTAINER_SELECTOR = '[data-composer-editor-container="true"]';
const SURFACE_SELECTOR = "[data-chat-composer-surface]";
const LARGE_PASTE_SELECTOR = "[data-large-paste-chip]";
const CHIP_SELECTOR =
  "[data-composer-chip], [data-mention-chip], [data-skill-chip], [data-model-chip], [data-tab-chip], [data-thread-chip]";

/** Minimum composer surface width (px) required for the compact 1-line pill layout. */
export const COMPACT_COMPOSER_MIN_WIDTH_PX = 460;
/** Minimum usable inline editor slot width (px) required to stay in compact 1-line mode. */
export const MIN_COMPACT_EDITOR_SLOT_PX = 190;
/** Share of the surface assumed to be row chrome before the compact row has ever been measured. */
const UNMEASURED_ROW_CHROME_SHARE = 0.52;
/** Required clearance (px) between line width and editor slot to stay in 1-line compact mode. */
const SLOT_FIT_MARGIN_PX = 6;
/** Extra shrinkage hysteresis (px) required before an expanded 2-row draft collapses back to 1-line. */
const COLLAPSE_HYSTERESIS_PX = 16;

const cachedLineHeightByElement = new WeakMap<HTMLElement, number>();

function getEditorLineHeight(editor: HTMLElement): number {
  let lineHeight = cachedLineHeightByElement.get(editor);
  if (lineHeight === undefined) {
    const parsed = Number.parseFloat(getComputedStyle(editor).lineHeight);
    lineHeight = Number.isFinite(parsed) && parsed > 0 ? parsed : 22;
    cachedLineHeightByElement.set(editor, lineHeight);
  }
  return lineHeight;
}

/** True when the TipTap DOM holds multiple blocks, non-paragraph blocks, or an explicit hardBreak. */
function hasStructuralMultiline(editor: HTMLElement): boolean {
  if (editor.children.length > 1) return true;
  const first = editor.children[0];
  if (first && first.tagName !== "P") return true;
  if (editor.querySelector("br:not(.ProseMirror-trailingBreak)") !== null) return true;
  if ((editor.textContent ?? "").includes("\n")) return true;
  return false;
}

function isEditorEmpty(editor: HTMLElement): boolean {
  return (editor.textContent ?? "").length === 0 && editor.querySelector(CHIP_SELECTOR) === null;
}

/** Natural width of the draft's only inline line, or Infinity once it wraps past 1 line. */
function measureDraftLineWidth(editor: HTMLElement): number {
  const line = editor.children[0];
  if (!line) return 0;
  if (typeof document.createRange !== "function") return 0;
  const range = document.createRange();
  range.selectNodeContents(line);
  const rect = range.getBoundingClientRect();
  const lineHeight = getEditorLineHeight(editor);
  if (rect.height > lineHeight * 1.5) {
    return Number.POSITIVE_INFINITY;
  }
  return rect.width;
}

export function useComposerSingleRow(input: {
  readonly formRef: RefObject<HTMLDivElement | null>;
  /** False whenever dock/drawer, editing state, attachments, review comments, or large pastes force 2-row mode. */
  readonly eligible: boolean;
  /** Optional external markdown/draft value for synchronous newline detection. */
  readonly prompt?: string | undefined;
}): boolean {
  const { formRef, eligible, prompt } = input;
  const promptHasNewline = prompt !== undefined && prompt.includes("\n");
  const baseEligible = eligible && !promptHasNewline;

  const [fits, setFits] = useState(true);
  const singleRow = baseEligible && fits;

  // Surface width minus editor width while compact row is active: the controls beside the editor slot.
  const rowChromeWidthRef = useRef<number | null>(null);
  const promptRef = useRef(prompt);
  promptRef.current = prompt;
  const singleRowRef = useRef(singleRow);
  singleRowRef.current = singleRow;
  // Defer layout flips while an IME composition (CJK / dead keys) is in progress.
  const isComposingRef = useRef(false);

  // Input rejected by the compact row, so the wider 2-row editor never falsely flips back to compact.
  const rowRejectedInputRef = useRef<{
    readonly text: string;
    readonly surfaceWidth: number;
  } | null>(null);

  const attachmentRef = useRef<{
    readonly form: HTMLDivElement;
    readonly editor: HTMLElement;
    readonly editorContainer: HTMLElement;
    readonly surface: HTMLElement;
    readonly resizeObserver: ResizeObserver | null;
    readonly mutationObserver: MutationObserver | null;
    readonly detachComposition: () => void;
    readonly sync: () => void;
  } | null>(null);

  useLayoutEffect(() => {
    const attached = attachmentRef.current;
    const form = baseEligible ? formRef.current : null;
    if (
      attached !== null &&
      attached.form === form &&
      attached.editor.isConnected &&
      attached.editorContainer.isConnected &&
      attached.surface.isConnected
    ) {
      return;
    }
    attached?.resizeObserver?.disconnect();
    attached?.mutationObserver?.disconnect();
    attached?.detachComposition();
    attachmentRef.current = null;

    const editor = form?.querySelector<HTMLElement>(EDITOR_SELECTOR);
    const surface = form?.querySelector<HTMLElement>(SURFACE_SELECTOR);
    if (!form || !editor || !surface) return;
    const editorContainer = form.querySelector<HTMLElement>(EDITOR_CONTAINER_SELECTOR) ?? editor;

    const sync = () => {
      // Never flip compact <-> expanded mid-IME composition (preserves active CJK candidate window).
      if (isComposingRef.current) return;

      const externalPrompt = promptRef.current;
      if (externalPrompt !== undefined && externalPrompt.includes("\n")) {
        setFits(false);
        return;
      }
      if (editorContainer.querySelector(LARGE_PASTE_SELECTOR) !== null) {
        setFits(false);
        return;
      }
      if (hasStructuralMultiline(editor)) {
        setFits(false);
        return;
      }

      const surfaceWidth = surface.getBoundingClientRect().width;
      // Unmeasured environment (e.g. jsdom with 0px surface rect): structural checks above already passed.
      if (surfaceWidth <= 0) {
        rowRejectedInputRef.current = null;
        setFits(true);
        return;
      }
      if (surfaceWidth < COMPACT_COMPOSER_MIN_WIDTH_PX) {
        setFits(false);
        return;
      }

      const editorWidth = editor.getBoundingClientRect().width;
      // Measured surface with zero-width editor slot cannot render a usable 1-line pill -> expand.
      if (editorWidth <= 0) {
        setFits(false);
        return;
      }

      if (singleRowRef.current) {
        rowChromeWidthRef.current = Math.max(0, surfaceWidth - editorWidth);
      }

      const recordedChrome = rowChromeWidthRef.current ?? 0;
      const usableSlotWidth = recordedChrome > 0 ? surfaceWidth - recordedChrome : editorWidth;
      // Even when empty, require a minimum usable editor slot width so cramped coding composers fall back to 2-row.
      if (usableSlotWidth < MIN_COMPACT_EDITOR_SLOT_PX) {
        setFits(false);
        return;
      }

      if (isEditorEmpty(editor)) {
        rowRejectedInputRef.current = null;
        setFits(true);
        return;
      }

      const currentText = externalPrompt ?? editor.textContent ?? "";
      const rowChromeWidth =
        rowChromeWidthRef.current ?? surfaceWidth * UNMEASURED_ROW_CHROME_SHARE;
      const slotWidth = Math.max(0, surfaceWidth - rowChromeWidth);

      let lineWidth = measureDraftLineWidth(editor);
      if (singleRowRef.current && editor.clientHeight > 0 && editor.scrollHeight > editor.clientHeight + 4) {
        lineWidth = Number.POSITIVE_INFINITY;
      }

      if (singleRowRef.current) {
        const lineFits = lineWidth <= slotWidth - SLOT_FIT_MARGIN_PX;
        rowRejectedInputRef.current = lineFits ? null : { text: currentText, surfaceWidth };
        setFits(lineFits);
      } else {
        const rejected = rowRejectedInputRef.current;
        if (
          rejected !== null &&
          rejected.text === currentText &&
          surfaceWidth <= rejected.surfaceWidth
        ) {
          setFits(false);
          return;
        }
        const canCollapse = lineWidth <= slotWidth - SLOT_FIT_MARGIN_PX - COLLAPSE_HYSTERESIS_PX;
        if (canCollapse) {
          rowRejectedInputRef.current = null;
        }
        setFits(canCollapse);
      }
    };

    const resizeObserver =
      typeof ResizeObserver === "undefined"
        ? null
        : new ResizeObserver(() => {
            cachedLineHeightByElement.delete(editor);
            sync();
          });
    resizeObserver?.observe(editor);
    resizeObserver?.observe(surface);

    // Scoped strictly to the editor container so live timers / tooltip hovers / trigger highlights never reflow.
    const mutationObserver =
      typeof MutationObserver === "undefined"
        ? null
        : new MutationObserver(() => {
            sync();
          });
    mutationObserver?.observe(editorContainer, {
      childList: true,
      subtree: true,
      characterData: true,
    });

    const onCompositionStart = () => {
      isComposingRef.current = true;
    };
    const onCompositionEnd = () => {
      isComposingRef.current = false;
      sync();
    };
    editorContainer.addEventListener("compositionstart", onCompositionStart);
    editorContainer.addEventListener("compositionend", onCompositionEnd);
    const detachComposition = () => {
      isComposingRef.current = false;
      editorContainer.removeEventListener("compositionstart", onCompositionStart);
      editorContainer.removeEventListener("compositionend", onCompositionEnd);
    };

    attachmentRef.current = {
      form,
      editor,
      editorContainer,
      surface,
      resizeObserver,
      mutationObserver,
      detachComposition,
      sync,
    };
    sync();
  });

  useLayoutEffect(() => {
    if (!baseEligible) return;
    attachmentRef.current?.sync();
  }, [baseEligible, prompt, singleRow]);

  useLayoutEffect(
    () => () => {
      attachmentRef.current?.resizeObserver?.disconnect();
      attachmentRef.current?.mutationObserver?.disconnect();
      attachmentRef.current?.detachComposition();
      attachmentRef.current = null;
    },
    [],
  );

  return singleRow;
}
