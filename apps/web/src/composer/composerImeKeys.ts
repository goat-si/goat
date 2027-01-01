import type { MutableRefObject } from "react";
import type { EditorView } from "@tiptap/pm/view";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import type { ComposerDraftChips } from "./composerDraftChips.ts";
import { composerNodeHasText, extractComposerDocCached } from "./composerEditorPerf.ts";
import { areContextRecordsEqual, extractContextRecordsFromTipTapDoc } from "./composerContextRecords.ts";
import {
  isSelectionInMultilineBlock,
  resolveComposerEnterSubmission,
  serializeComposerDoc,
  type ComposerSendShortcut,
} from "./composerMarkdown.ts";
import { detectTriggerInEditorState, type EditorTriggerMatch } from "./composerTriggerEngine.ts";
import { isPromptStashShortcut } from "./promptStashStore.ts";
import { normalizeComposerSecretScope } from "./composerSecretScope.ts";
import { dropSecretShield } from "./composerSecretShield.ts";
import type { ComposerSuggestion } from "./ComposerSuggestionGhost.tsx";

export interface ComposerImeCallbacks {
  readonly richText: boolean;
  readonly disabled: boolean;
  readonly isRunning: boolean;
  readonly sendShortcut: ComposerSendShortcut;
  readonly macPlatform: boolean;
  readonly suggestion: ComposerSuggestion | null;
  readonly onChange: (nextValue: string) => void;
  readonly onSubmit: (options?: { readonly alternateModifier?: boolean }) => void;
  readonly onStash?: (() => boolean) | undefined;
  readonly onDraftChipsChange?: ((chips: ComposerDraftChips) => void) | undefined;
  readonly onContextRecordsChange?: ((records: ReadonlyArray<ComposerContextRecord>) => void) | undefined;
  readonly onTriggerEvent?: ((event: { readonly type: "edit" | "caret" | "reset"; readonly trigger: EditorTriggerMatch | null }) => void) | undefined;
  readonly onEditorKeyDown?: ((event: KeyboardEvent) => boolean) | undefined;
}

export type ComposerImeRefs = readonly [
  deferredImeUpdateRef: MutableRefObject<boolean>,
  allowComposingSyncRef: MutableRefObject<boolean>,
  syncingExternalRef: MutableRefObject<boolean>,
  lastSerializedRef: MutableRefObject<string>,
  lastContextRecordsRef: MutableRefObject<ReadonlyArray<ComposerContextRecord>>,
];

export function flushDeferredComposerIme(
  view: EditorView,
  cb: ComposerImeCallbacks,
  refs: ComposerImeRefs,
): void {
  const [deferredRef, , syncingRef, lastSerRef, lastCtxRef] = refs;
  if (!deferredRef.current || syncingRef.current) return;
  deferredRef.current = false;
  const extracted = extractComposerDocCached(view.state.doc, cb.richText);
  cb.onTriggerEvent?.({ type: "edit", trigger: detectTriggerInEditorState(view.state) });
  if (extracted.serialized !== lastSerRef.current) {
    lastSerRef.current = extracted.serialized;
    cb.onChange(extracted.serialized);
  }
  cb.onDraftChipsChange?.(extracted.draftChips);
  if (!areContextRecordsEqual(extracted.contextRecords, lastCtxRef.current)) {
    lastCtxRef.current = extracted.contextRecords;
    cb.onContextRecordsChange?.(extracted.contextRecords);
  }
}

export function trySubmitComposerEnter(
  view: EditorView,
  event: KeyboardEvent,
  cb: ComposerImeCallbacks,
  refs: ComposerImeRefs,
  allowComposingSync = false,
): boolean {
  const [deferredRef, allowSyncRef, , lastSerRef, lastCtxRef] = refs;
  const currentPrompt = serializeComposerDoc(view.state.doc, cb.richText);
  const enterEvent =
    event.key === "Enter"
      ? event
      : {
          key: "Enter",
          shiftKey: event.shiftKey,
          altKey: event.altKey,
          ctrlKey: event.ctrlKey,
          metaKey: event.metaKey,
          repeat: event.repeat,
          isComposing: event.isComposing,
          keyCode: event.keyCode,
        };
  const submission = resolveComposerEnterSubmission({
    event: enterEvent,
    sendShortcut: cb.sendShortcut,
    prompt: currentPrompt,
    macPlatform: cb.macPlatform,
    inMultilineBlock: isSelectionInMultilineBlock(view.state),
    isRunning: cb.isRunning,
  });
  if (!submission) return false;
  event.preventDefault();
  deferredRef.current = false;
  if (allowComposingSync) allowSyncRef.current = true;
  if (currentPrompt !== lastSerRef.current) {
    lastSerRef.current = currentPrompt;
    cb.onChange(currentPrompt);
  }
  const liveRecords = extractContextRecordsFromTipTapDoc(view.state.doc);
  if (!areContextRecordsEqual(liveRecords, lastCtxRef.current)) {
    lastCtxRef.current = liveRecords;
    cb.onContextRecordsChange?.(liveRecords);
  }
  cb.onSubmit(submission.alternateModifier ? { alternateModifier: true } : undefined);
  return true;
}

export function handleComposerDomKeyDown(
  view: EditorView,
  event: KeyboardEvent,
  cb: ComposerImeCallbacks,
  refs: ComposerImeRefs,
): boolean {
  if (event.defaultPrevented) return false;
  const [deferredRef, allowSyncRef] = refs;
  const isComposing = event.isComposing || event.keyCode === 229 || view.composing;
  const isPlatformMod = cb.macPlatform
    ? event.metaKey && !event.ctrlKey
    : event.ctrlKey && !event.metaKey;
  if (deferredRef.current && isPlatformMod) {
    flushDeferredComposerIme(view, cb, refs);
  }
  if (isComposing) {
    if (event.key === "Escape") {
      event.stopPropagation();
      return true;
    }
    if (isPromptStashShortcut(event, cb.macPlatform)) {
      event.preventDefault();
      event.stopPropagation();
      if (!cb.disabled) {
        flushDeferredComposerIme(view, cb, refs);
        allowSyncRef.current = true;
        cb.onStash?.();
      }
      return true;
    }
    const isEnterKey =
      event.key === "Enter" ||
      ((event.key === "Process" || event.keyCode === 229) &&
        (event.code === "Enter" || event.code === "NumpadEnter"));
    if (isEnterKey && isPlatformMod && !event.altKey) {
      if (cb.disabled) {
        event.preventDefault();
        return true;
      }
      if (trySubmitComposerEnter(view, event, cb, refs, true)) return true;
      event.stopPropagation();
      return true;
    }
    return false;
  }
  if (event.key !== "Escape") return false;
  if (cb.suggestion !== null && !cb.disabled && !composerNodeHasText(view.state.doc)) {
    event.preventDefault();
    event.stopPropagation();
    cb.suggestion.onDismiss();
    return true;
  }
  if (!cb.disabled && cb.onEditorKeyDown?.(event)) return true;
  // ProseMirror calls preventDefault on unclaimed bare Escape; returning true lets it reach the window Escape stack.
  return !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey;
}

export function resetComposerDraftIdentity(
  prevIdentity: string | null | undefined,
  editorInstanceId: string,
  deferredImeUpdateRef: MutableRefObject<boolean>,
): void {
  deferredImeUpdateRef.current = false;
  if (prevIdentity) {
    dropSecretShield(normalizeComposerSecretScope(prevIdentity, editorInstanceId));
  }
}
