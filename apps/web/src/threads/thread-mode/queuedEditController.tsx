import { useState, type RefObject } from "react";
import { useDocumentListener } from "../../hooks/useGlobalListener.ts";
import { consumeEscape, escapeOwnedAbove } from "../../ui-state/escapeStack.ts";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { notifyDirectPathPassthrough, splitDroppedComposerFiles } from "../../composer/folderDrop.ts";
import {
  collapseV1CapabilityContextForDraft,
  notifyFileAttachmentsUnavailable,
  type V1ComposerEditorHandle,
} from "../../surfaces.ts";

type EditMeta = readonly [blocks: string, original: string, threadKey: string | null];
export type RecoveredQueuedEdit = readonly [threadKey: string | null, text: string];
type SplitParts = (text: string) => { readonly text: string; readonly blocks: string };

const EMPTY_META: EditMeta = ["", "", null];

export const COMPOSER_LANE_STYLE = {
  marginBottom: 6,
  color: "var(--goat2-muted, #5D5D5D)",
  fontFamily: '"SF Pro", system-ui, sans-serif',
  fontSize: 12,
} as const;

export const COMPOSER_LINK_BUTTON_STYLE = {
  background: "transparent",
  border: "none",
  color: "inherit",
  font: "inherit",
  padding: 0,
  textDecoration: "underline",
} as const;

export const COMPOSER_LINK_BUTTON_CLASS =
  "cursor-pointer rounded-xs hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring";

function shouldCancelQueuedEditOnKey(
  event: KeyboardEvent,
  pane: HTMLDivElement | null,
): boolean {
  if (
    event.key !== "Escape" ||
    event.defaultPrevented ||
    event.shiftKey ||
    event.altKey ||
    event.metaKey ||
    event.ctrlKey
  ) {
    return false;
  }
  if (isImeComposingEvent(event) || escapeOwnedAbove(event.target)) return false;
  const targetPane = event.target instanceof Element ? event.target.closest("[data-thread-main]") : null;
  return !(targetPane !== null && pane !== null && targetPane !== pane);
}

function buildEditStart(
  item: { readonly inputId: string; readonly text: string },
  viewId: string | null,
  splitReview: SplitParts,
  splitAnn: SplitParts,
): readonly [id: string, text: string, meta: EditMeta] {
  const reviewParts = splitReview(item.text);
  const annParts = splitAnn(reviewParts.text);
  const text = collapseV1CapabilityContextForDraft(annParts.text);
  return [item.inputId, text, [[annParts.blocks, reviewParts.blocks].filter(Boolean).join("\n\n"), text, viewId]];
}

export function useQueuedEditState(inputRef: RefObject<V1ComposerEditorHandle | null>) {
  const [editing, setEditing] = useState<string | null>(null);
  const [editingDraft, setEditingDraft] = useState("");
  const [meta, setMeta] = useState<EditMeta>(EMPTY_META);
  const [recovered, setRecovered] = useState<RecoveredQueuedEdit | null>(null);

  const clear = () => { setEditing(null); setEditingDraft(""); setMeta(EMPTY_META); };

  const sync = (
    hasCard: boolean,
    viewId: string | null,
    queued: ReadonlyArray<{ readonly inputId: string }>,
    setError: (next: string | null) => void,
  ) => {
    if (editing === null) return;
    if (meta[2] !== viewId) return clear();
    if (hasCard && queued.some((q) => q.inputId === editing)) return;
    // Switching draft identity discards any composition the editor hasn't sent to onChange.
    const unsaved = inputRef.current?.getDeferredImeValue() ?? editingDraft;
    clear();
    if (unsaved.trim() && unsaved !== meta[1]) {
      setError(null);
      setRecovered([viewId, unsaved]);
    }
  };

  const start = (
    item: { readonly inputId: string; readonly text: string },
    viewId: string | null,
    remoteQueueReason: string | null,
    setError: (next: string | null) => void,
    splitReview: SplitParts,
    splitAnn: SplitParts,
    focusEditor: () => void,
  ) => {
    if (remoteQueueReason !== null) { setError(remoteQueueReason); return; }
    const [id, text, nextMeta] = buildEditStart(item, viewId, splitReview, splitAnn);
    setError(null); setRecovered(null); setEditing(id); setEditingDraft(text); setMeta(nextMeta);
    requestAnimationFrame(focusEditor);
  };

  const restore = (draft: string, onInput: (next: string) => void, focusEditor: () => void) => {
    if (recovered === null) return;
    const cur = draft.trimEnd();
    onInput(cur ? `${cur}\n${recovered[1]}` : recovered[1]);
    setRecovered(null);
    requestAnimationFrame(focusEditor);
  };

  return [editing, editingDraft, setEditingDraft, meta[0], recovered, clear, sync, start, restore, () => setRecovered(null)] as const;
}

export function useQueuedEditEscape(
  editing: string | null,
  hidden: boolean | undefined,
  paneRef: RefObject<HTMLDivElement | null>,
  inputRef: RefObject<V1ComposerEditorHandle | null>,
  clearEditing: () => void,
  setError: (next: string | null) => void,
): void {
  useDocumentListener(
    "keydown",
    (event) => {
      if (!shouldCancelQueuedEditOnKey(event, paneRef.current)) return;
      consumeEscape(event);
      clearEditing();
      setError(null);
      requestAnimationFrame(() => inputRef.current?.focusAtEnd());
    },
    { enabled: editing !== null && !hidden },
  );
}

export function routeComposerPasteFiles(
  files: ReadonlyArray<File>,
  workspaceCwd: string | null,
  remote: boolean,
  editor: V1ComposerEditorHandle | null,
  uploadsAvailable: boolean,
  addUploads: (files: File[]) => void,
): void {
  const { workspaceChips, passthroughChips, uploadFiles } = splitDroppedComposerFiles({
    files,
    workspaceCwd,
    remote,
    mode: "drop",
  });
  const allChips = [...workspaceChips, ...passthroughChips];
  if (allChips.length > 0 && editor) {
    editor.focusAtEnd();
    editor.insertChips(allChips);
    if (passthroughChips.length > 0) notifyDirectPathPassthrough(passthroughChips.length);
  }
  const filesToUpload = editor ? uploadFiles : [...files];
  if (filesToUpload.length === 0) return;
  if (uploadsAvailable) addUploads(filesToUpload);
  else notifyFileAttachmentsUnavailable();
}
