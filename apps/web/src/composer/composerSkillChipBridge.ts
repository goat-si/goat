import type { Editor } from "@tiptap/core";
import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import type { Transaction } from "@tiptap/pm/state";
import { useSyncExternalStore } from "react";
import type { ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import { collectMarkdownCodeRanges } from "./composerMarkdownCodeContext.ts";
import { scanInlineChips } from "./composerMarkdownLinear.ts";
import { draftHasSkill, removeSkillFromDraftText } from "./pinnedSkills.ts";

interface SkillChipFallback {
  readonly value: string;
  readonly onChange: (nextValue: string) => void;
}

interface EditorBridgeEntry {
  readonly editor: Editor | null;
  readonly getFallback: () => SkillChipFallback;
  readonly hasSkill: (source: string) => boolean;
  readonly removeSkillChip: (source: string) => boolean;
}

interface TextSegment {
  readonly joinedStart: number;
  readonly joinedEnd: number;
  readonly pmPos: number;
}

const bridges = new WeakMap<ComposerEditorHandle, EditorBridgeEntry>();
const mountListeners = new Set<() => void>();
const NOOP_SUBSCRIBE = () => () => {};
const EMPTY_KEY = () => "";

function notifyMountListeners(): void {
  for (const listener of [...mountListeners]) listener();
}

function findSegmentIndex(segments: ReadonlyArray<TextSegment>, offset: number, startFrom: number): number {
  let idx = startFrom;
  while (idx < segments.length && (segments[idx]?.joinedEnd ?? 0) <= offset) idx += 1;
  return idx;
}

/** Collects `composer-skill` atoms and contiguous non-code plain-text tokens (across formatting marks) in O(N). */
function collectSkillMatchesInDoc(
  doc: ProseMirrorNode,
  source: string,
): Array<{ readonly from: number; readonly to: number }> {
  if (!source) return [];
  const ranges: Array<{ readonly from: number; readonly to: number }> = [];
  const segments: TextSegment[] = [];
  const parts: string[] = [];
  let offset = 0;
  let seenBlock = false;

  doc.descendants((node, pos) => {
    if (node.type.name === "codeBlock") return false;
    if (node.isTextblock) {
      if (seenBlock) {
        parts.push("\n");
        offset += 1;
      }
      seenBlock = true;
      return true;
    }
    if (node.type.name === "hardBreak") {
      parts.push("\n");
      offset += 1;
      return false;
    }
    if (node.type.name === "composer-skill") {
      if (String(node.attrs.source ?? "") === source) {
        ranges.push({ from: pos, to: pos + node.nodeSize });
      }
      parts.push("\u0000");
      offset += 1;
      return false;
    }
    if (node.isAtom && !node.isText) {
      parts.push("\u0000");
      offset += 1;
      return false;
    }
    if (node.isText && node.text) {
      const hasCodeMark = node.marks.some((mark) => mark.type.name === "code");
      if (hasCodeMark) {
        parts.push("\u0000".repeat(node.text.length));
      } else {
        segments.push({ joinedStart: offset, joinedEnd: offset + node.text.length, pmPos: pos });
        parts.push(node.text);
      }
      offset += node.text.length;
    }
    return true;
  });

  if (segments.length > 0) {
    const joined = parts.join("");
    const codeRanges = collectMarkdownCodeRanges(joined);
    let codeIdx = 0;
    let segIdx = 0;
    for (const match of scanInlineChips(joined)) {
      const skillSource = match.captures[5];
      if (skillSource !== source) continue;
      const start = match.index + match.full.length - skillSource.length;
      const end = start + skillSource.length;
      while (codeIdx < codeRanges.length && (codeRanges[codeIdx]?.end ?? 0) <= start) codeIdx += 1;
      const code = codeRanges[codeIdx];
      if (code && code.start <= start && start < code.end) continue;
      segIdx = findSegmentIndex(segments, start, segIdx);
      const startSeg = segments[segIdx];
      if (!startSeg || start < startSeg.joinedStart) continue;
      const endSegIdx = findSegmentIndex(segments, end - 1, segIdx);
      const endSeg = segments[endSegIdx];
      if (!endSeg || end - 1 < endSeg.joinedStart) continue;
      const pmFrom = startSeg.pmPos + (start - startSeg.joinedStart);
      const pmTo = endSeg.pmPos + (end - endSeg.joinedStart);
      ranges.push({ from: pmFrom, to: pmTo });
    }
    ranges.sort((a, b) => a.from - b.from);
  }
  return ranges;
}

function docHasSkill(doc: ProseMirrorNode, source: string): boolean {
  return collectSkillMatchesInDoc(doc, source).length > 0;
}

export function removeSkillChipFromEditor(
  editor: Editor | null,
  source: string,
  fallback: SkillChipFallback,
): boolean {
  if (!source) return false;
  if (!editor || editor.isDestroyed) {
    const next = removeSkillFromDraftText(fallback.value, source);
    if (next === fallback.value) return false;
    fallback.onChange(next);
    return true;
  }
  if (editor.view.composing) return false;
  const { state } = editor;
  const ranges = collectSkillMatchesInDoc(state.doc, source);
  if (ranges.length === 0) return false;
  const tr = state.tr;
  for (let i = ranges.length - 1; i >= 0; i -= 1) {
    const range = ranges[i];
    if (!range) continue;
    const $pos = tr.doc.resolve(range.from);
    const parentStart = range.from - $pos.parentOffset;
    const parentEnd = parentStart + $pos.parent.content.size;
    const hasSpaceAfter = range.to < parentEnd && tr.doc.textBetween(range.to, range.to + 1, "\0", "\0") === " ";
    const hasSpaceBefore = range.from > parentStart && tr.doc.textBetween(range.from - 1, range.from, "\0", "\0") === " ";
    const spaceAfterIsEnd = hasSpaceAfter && range.to + 1 === parentEnd;
    const deleteFrom = hasSpaceBefore && (!hasSpaceAfter || spaceAfterIsEnd) ? range.from - 1 : range.from;
    const deleteTo = hasSpaceAfter ? range.to + 1 : range.to;
    tr.delete(deleteFrom, deleteTo);
  }
  editor.view.dispatch(tr);
  editor.view.focus();
  return true;
}

export function attachEditorSkillBridge(
  handle: ComposerEditorHandle,
  editor: Editor | null,
  getFallback: () => SkillChipFallback,
  onResetTrigger?: () => void,
): ComposerEditorHandle {
  const entry: EditorBridgeEntry = {
    editor,
    getFallback,
    hasSkill: (source) => {
      if (editor && !editor.isDestroyed) return docHasSkill(editor.state.doc, source);
      return draftHasSkill(getFallback().value, source);
    },
    removeSkillChip: (source) => {
      const removed = removeSkillChipFromEditor(editor, source, getFallback());
      if (removed) onResetTrigger?.();
      return removed;
    },
  };
  bridges.set(handle, entry);
  // Publish after React finishes committing `ref.current = handle` from `useImperativeHandle`.
  queueMicrotask(notifyMountListeners);
  return handle;
}

export function editorHasSkillForHandle(handle: ComposerEditorHandle | null, source: string): boolean {
  if (!handle || !source) return false;
  const bridge = bridges.get(handle);
  if (bridge) return bridge.hasSkill(source);
  return draftHasSkill(handle.getValue(), source);
}

export function removeSkillChipForHandle(handle: ComposerEditorHandle | null, source: string): boolean {
  if (!handle) return false;
  const bridge = bridges.get(handle);
  if (bridge) return bridge.removeSkillChip(source);
  const current = handle.getValue();
  const next = removeSkillFromDraftText(current, source);
  if (next === current) return false;
  handle.setValue(next, { focus: "end" });
  return true;
}

/** Subscribes only when chips are visible, skips composing/selection noise, and refreshes on compositionend/blur. */
export function useActivePinnedSkillMask(
  editorRef: { readonly current: ComposerEditorHandle | null },
  sources: ReadonlyArray<string>,
  enabled: boolean,
): string {
  const subscribe = !enabled
    ? NOOP_SUBSCRIBE
    : (onChange: () => void) => {
        let attachedEditor: Editor | null = null;
        let attachedDom: HTMLElement | null = null;
        const onTransaction = ({ transaction }: { readonly transaction: Transaction }) => {
          if (!transaction.docChanged || attachedEditor?.view.composing) return;
          onChange();
        };
        const onDomFlush = () => {
          onChange();
        };
        const detach = () => {
          if (attachedDom) {
            attachedDom.removeEventListener("compositionend", onDomFlush);
            attachedDom.removeEventListener("blur", onDomFlush);
            attachedDom = null;
          }
          if (!attachedEditor) return;
          if (!attachedEditor.isDestroyed) {
            attachedEditor.off("transaction", onTransaction);
            attachedEditor.off("destroy", onDestroy);
          }
          attachedEditor = null;
        };
        const onDestroy = () => {
          detach();
          onChange();
        };
        const bind = () => {
          const handle = editorRef.current;
          const candidate = handle ? (bridges.get(handle)?.editor ?? null) : null;
          const nextEditor = candidate && !candidate.isDestroyed ? candidate : null;
          if (nextEditor === attachedEditor) return;
          detach();
          attachedEditor = nextEditor;
          if (attachedEditor) {
            attachedEditor.on("transaction", onTransaction);
            attachedEditor.on("destroy", onDestroy);
            const dom = attachedEditor.view?.dom;
            if (dom) {
              attachedDom = dom;
              dom.addEventListener("compositionend", onDomFlush);
              dom.addEventListener("blur", onDomFlush);
            }
          }
        };
        const onMount = () => {
          bind();
          onChange();
        };
        bind();
        mountListeners.add(onMount);
        return () => {
          mountListeners.delete(onMount);
          detach();
        };
      };

  const getSnapshot = !enabled
    ? EMPTY_KEY
    : () => {
        const handle = editorRef.current;
        if (!handle) return "";
        return sources.map((source) => (editorHasSkillForHandle(handle, source) ? "1" : "0")).join("");
      };

  return useSyncExternalStore(subscribe, getSnapshot, EMPTY_KEY);
}
