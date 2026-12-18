import { extractDraftChips, pruneDraftChips, type ComposerDraftChips } from "./composerDraftChips.ts";
import { COMPOSER_DRAFT_NEAR_LIMIT_CHARS, isOnlyMacOsEphemeralTempPaths } from "@goat2/client";
import { webT, useWebT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast";
import type { ComposerUploadItem } from "../useComposerAttachmentUploads.ts";
import {
  clipboardHtmlImageContent,
  composerNodeHasText,
  dispatchPlainTextPaste,
  extractComposerDocCached,
  isDngOrSvgFile,
  isOnlyFileNames,
  isPastedImageFile,
  isPastedMediaFile,
  isSelectionInCodeBlock,
  tryDispatchPastedThreadLinks,
  UnkernedLongRunsExtension,
} from "./composerEditorPerf.ts";
// TipTap rich composer editor for GOAT 2 threads (W5-S1).
// Adapted from GOAT v1 apps/web/src/components/ComposerPromptEditorTiptap.tsx (@916b5ccc1b2, MIT; docs/PROVENANCE.md).
// Replaces the plain <textarea> in ThreadMode while staying cleanly extensible for W5-S2 inline mention/skill/slash chips.
import { forwardRef, useEffect, useImperativeHandle, useMemo, useRef } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import { useLatestRef } from "../lib/useLatest.ts";
import type { AnyExtension } from "@tiptap/core";
import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import { TextSelection } from "@tiptap/pm/state";
import { EditorContent, useEditor } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { cn, isMacPlatform } from "../lib/utils";
import { useClientSettings } from "../hooks/useSettings.ts";
import {
  COMPOSER_CHIP_EXTENSIONS,
  type ComposerChipInsertion,
} from "./composerChipNodes.tsx";
import {
  areContextRecordsEqual,
  extractContextRecordsFromMarkdown,
  extractContextRecordsFromTipTapDoc,
  mergeContextRecords,
  pruneStaleTabContextRecords,
} from "./composerContextRecords.ts";
import {
  isCaretAtVisualEdge,
  isSelectionInMultilineBlock,
  parseMarkdownToTiptapContent,
  resolveComposerEnterSubmission,
  serializeComposerDoc,
  type ComposerSendShortcut,
} from "./composerMarkdown.ts";
import { handleMarkdownListTabKey } from "./composerListIndent.ts";
import {
  detectTriggerInEditorState,
  type EditorTriggerMatch,
} from "./composerTriggerEngine.ts";
import {
  createPasteAsTextArm,
  DESKTOP_PASTE_AS_TEXT_EVENT,
  evaluateLargePaste,
  isPasteAsPlainTextShortcut,
  type LargePasteChip,
} from "./largePaste.ts";
import { isPromptStashShortcut } from "./promptStashStore.ts";
import { LargePasteStrip } from "./LargePasteStrip.tsx";
import { acceptSuggestion, ComposerSuggestionGhost, type ComposerSuggestion } from "./ComposerSuggestionGhost.tsx";
import { splitTransferredFiles } from "../components/chat/workspaceFileDrop.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";

// One frame, like GOAT 1's select lock (ChatComposer.tsx:1838-1842): it only stops one Enter from both picking a menu
// item and sending. A deliberate second Enter right after a pick sends (a 500 ms guard made it need a third press).
export const ENTER_PICK_SUBMIT_GUARD_MS = 16;

export interface ComposerTriggerEditorEvent {
  readonly type: "edit" | "caret" | "reset";
  readonly trigger: EditorTriggerMatch | null;
}

export interface ComposerEditorHandle {
  readonly focus: () => void;
  readonly focusAtEnd: () => void;
  readonly insertText: (text: string) => void;
  readonly insertTextAtCursor: (text: string) => void;
  readonly insertChips: (chips: ReadonlyArray<ComposerChipInsertion>) => void;
  readonly getValue: () => string;
  readonly getContextRecords: () => ComposerContextRecord[];
  readonly setValue: (markdown: string, options?: { readonly focus?: "start" | "end" | false }) => void;
  readonly isCaretAtVisualEdge: (edge: "start" | "end") => boolean;
  readonly replaceTriggerWithChip: (trigger: EditorTriggerMatch, chip: ComposerChipInsertion) => void;
  readonly replaceTriggerWithText: (
    trigger: EditorTriggerMatch,
    text: string,
    options?: { readonly appendSpace?: boolean; readonly keepTriggerOpen?: boolean },
  ) => void;
  readonly clearTrigger: (trigger: EditorTriggerMatch) => void;
}

export interface ComposerPromptEditorProps {
  readonly value: string;
  readonly placeholder: string;
  /**
   * A predicted next prompt shown as ghost text in the empty editor, in place of the placeholder. Tab or ArrowRight
   * (and the Tab keycap) put it in the editor without sending it; Esc or typing dismisses it (`onDismiss`).
   */
  readonly suggestion?: ComposerSuggestion | null | undefined;
  readonly ariaLabel?: string;
  readonly title?: string | undefined;
  readonly disabled?: boolean;
  /** True when the active thread has a turn running (enables one-shot opposite queue/steer Enter chord). */
  readonly isRunning?: boolean;
  /** Override client setting for send shortcut (defaults to useClientSettings().sendShortcut). */
  readonly sendShortcut?: ComposerSendShortcut;
  /** Override client setting for rich text rendering (defaults to useClientSettings().composerRichTextEnabled). */
  readonly richTextEnabled?: boolean;
  /** Enable W5-S2 inline atom chip nodes (defaults to true). */
  readonly enableInlineChips?: boolean;
  /** Extra TipTap extensions (extensibility hook for additional inline nodes). */
  readonly extraExtensions?: ReadonlyArray<AnyExtension>;
  /** Collapsed pasted-text `.txt` chips rendered above the editor surface. */
  readonly largePastes?: ReadonlyArray<LargePasteChip>;
  /** Upload items backing collapsed pasted-text `.txt` chips (for progress/retry UI in LargePasteStrip). */
  readonly pasteUploadItems?: ReadonlyArray<ComposerUploadItem> | undefined;
  readonly onRetryPasteUpload?: ((uploadId: string) => void) | undefined;
  /** Whether chips upload here (false in side chats and while uploads are unavailable: chips are sent inline). */
  readonly pasteUploadsAvailable?: boolean | undefined;
  /** Swaps a chip for a revision edited in the pasted-text viewer (useThreadComposerState.replaceLargePaste). */
  readonly onReplaceLargePaste?: ((id: string, next: LargePasteChip) => boolean) | undefined;
  /** Saved structured context records (e.g. `@tab` sidecars) used to rehydrate chips across draft restores. */
  readonly contextRecords?: ReadonlyArray<ComposerContextRecord>;
  readonly className?: string;
  readonly onChange: (nextValue: string) => void;
  readonly draftIdentity?: string | null | undefined;
  readonly draftChips?: ComposerDraftChips | undefined;
  readonly onDraftChipsChange?: ((chips: ComposerDraftChips) => void) | undefined;
  readonly onContextRecordsChange?: (records: ReadonlyArray<ComposerContextRecord>) => void;
  readonly onSubmit: (options?: { readonly alternateModifier?: boolean }) => void;
  readonly onHistoryNavigate?: (direction: "backward" | "forward") => boolean;
  readonly onStash?: () => boolean;
  readonly onLargePaste?: (pastedText: string) => void;
  readonly onRemoveLargePaste?: (id: string) => void;
  readonly onExpandLargePaste?: (id: string) => void;
  /** File/image paste hook to keep S24 attachment paste intact. */
  readonly onPasteFiles?: (files: ReadonlyArray<File>) => void;
  readonly onPasteFolders?: ((folders: ReadonlyArray<File>) => void) | undefined;
  /** W5-S2 trigger lifecycle hook (edit opens/updates, caret only closes, external sync resets). */
  readonly onTriggerEvent?: (event: ComposerTriggerEditorEvent) => void;
  /** W5-S2 pre-keydown hook (runs after IME check, BEFORE Enter-to-send & ArrowUp/Down history). */
  readonly onEditorKeyDown?: (event: KeyboardEvent) => boolean;
}

function buildExtensions(
  richText: boolean,
  enableInlineChips: boolean,
  extraExtensions?: ReadonlyArray<AnyExtension>,
): AnyExtension[] {
  return [
    StarterKit.configure({
      // Match GOAT v1 StarterKit exclusions so markdown stays deterministic.
      link: false,
      underline: false,
      dropcursor: false,
      gapcursor: false,
      trailingNode: false,
      ...(richText
        ? {}
        : {
            bold: false,
            italic: false,
            strike: false,
            code: false,
            codeBlock: false,
            blockquote: false,
            bulletList: false,
            orderedList: false,
            listItem: false,
            heading: false,
            horizontalRule: false,
          }),
    }),
    ...(enableInlineChips ? COMPOSER_CHIP_EXTENSIONS : []),
    UnkernedLongRunsExtension,
    ...(extraExtensions ?? []),
  ];
}

// React Compiler cannot compile a component holding try/finally: the editor's update handlers skip their work while
// this flag is set, and it clears even when applying the external content throws.
function whileSyncingExternal(flag: { current: boolean }, apply: () => void): void {
  flag.current = true;
  try {
    apply();
  } finally {
    flag.current = false;
  }
}

export const ComposerPromptEditor = forwardRef<ComposerEditorHandle, ComposerPromptEditorProps>(
  function ComposerPromptEditor(props, ref) {
    const t = useWebT();
    const {
      value,
      placeholder,
      suggestion = null,
      ariaLabel = t("composer.editorMessage"),
      title,
      disabled = false,
      isRunning = false,
      enableInlineChips = true,
      extraExtensions,
      largePastes = [],
      pasteUploadItems,
      onRetryPasteUpload,
      contextRecords,
      draftChips,
      draftIdentity,
      onDraftChipsChange,
      className,
      onChange,
      onContextRecordsChange,
      onSubmit,
      onHistoryNavigate,
      onStash,
      onLargePaste,
      onRemoveLargePaste,
      onExpandLargePaste,
      onPasteFiles,
      onPasteFolders,
      onTriggerEvent,
      onEditorKeyDown,
    } = props;

    const storedSendShortcut = useClientSettings((s) => s.sendShortcut);
    const storedRichText = useClientSettings((s) => s.composerRichTextEnabled);
    const sendShortcut = props.sendShortcut ?? storedSendShortcut;
    const richText = props.richTextEnabled ?? storedRichText;

    const macPlatform = typeof navigator !== "undefined" ? isMacPlatform(navigator.platform) : false;
    // Read at paste time: a pasted thread link names its thread by the card this host holds.
    const hostClient = useOptionalHostClient();

    const pasteAsTextArmRef = useRef(createPasteAsTextArm());
    const lastSerializedRef = useRef(value);
    const lastContextRecordsRef = useRef<ReadonlyArray<ComposerContextRecord>>(contextRecords ?? []);
    const syncingExternalRef = useRef(false);
    const lastDraftIdentityRef = useRef(draftIdentity);
    const deferredImeUpdateRef = useRef(false);
    const lastMenuEnterPickAtRef = useRef(0);

    const extensions = useMemo(
      () => buildExtensions(richText, enableInlineChips, extraExtensions),
      [richText, enableInlineChips, extraExtensions],
    );

    const hasChipExtensions = extensions.some((ext) => ext.name === "composer-mention");
    const lastSyncedConfigRef = useRef<{
      editor: unknown;
      richText: boolean;
      hasChipExtensions: boolean;
    }>({ editor: null, richText, hasChipExtensions });

    // Latest props for the editor's handlers, written at commit (useLatestRef) before any handler or effect reads them.
    const callbacksRef = useLatestRef({
      value,
      suggestion,
      disabled,
      isRunning,
      richText,
      hasChipExtensions,
      hostClient,
      sendShortcut,
      macPlatform,
      contextRecords,
      draftChips,
      onDraftChipsChange,
      onChange,
      onContextRecordsChange,
      onSubmit,
      onHistoryNavigate,
      onStash,
      onLargePaste,
      onPasteFiles,
      onPasteFolders,
      onTriggerEvent,
      onEditorKeyDown,
    });

    // Only evaluated when the editor instance mounts or recreates on a richText/extensions toggle: later value, chip
    // and record changes reach the editor through its sync effects, never by rebuilding its initial content.
    const initialContentRef = useRef<{
      readonly richText: boolean;
      readonly hasChipExtensions: boolean;
      readonly content: ReturnType<typeof parseMarkdownToTiptapContent>;
    } | null>(null);
    const initialContent = useRenderPhase(() => {
      const cached = initialContentRef.current;
      if (cached !== null && cached.richText === richText && cached.hasChipExtensions === hasChipExtensions) return cached.content;
      const content = parseMarkdownToTiptapContent(value, richText, {
        parseChips: hasChipExtensions,
        ...pruneDraftChips(value, draftChips),
        ...(contextRecords && contextRecords.length > 0 ? { tabRecords: contextRecords } : {}),
      });
      initialContentRef.current = { richText, hasChipExtensions, content };
      return content;
    });

    const editor = useEditor(
      {
        extensions,
        content: initialContent,
        editable: !disabled,
        immediatelyRender: true,
        // Prevent TipTap's markdown paste rules from double-formatting literal pasted text (v1 :1011).
        enablePasteRules: false,
        editorProps: {
          attributes: {
            class: cn(
              "composer-tiptap goat2-input block max-h-52 min-h-[22px] w-full overflow-y-auto whitespace-pre-wrap break-words bg-transparent text-[14px] leading-[22px] text-foreground focus:outline-none",
              className,
            ),
            role: "textbox",
            "aria-label": ariaLabel,
            "aria-multiline": "true",
            "aria-placeholder": placeholder,
            // Prompts mix Korean, identifiers and CLI flags; the browser spellchecker underlines them all in red.
            spellcheck: "false",
            ...(title ? { title } : {}),
            ...(disabled ? { "aria-disabled": "true", "aria-readonly": "true" } : {}),
            "data-testid": "composer-editor",
            "data-goat2-composer-editor": "true",
            "data-composer-rich-text": richText ? "true" : "false",
          },
          handleKeyDown(view, event) {
            const cb = callbacksRef.current;
            const now = Date.now();
            // Never intercept keys during active IME composition (CJK / dead keys).
            // Match GOAT v1 (ComposerPromptEditorTiptap.tsx:1157-1160): stop propagation and return
            // true on composing Enter so StarterKit's Enter keymap never splits paragraphs while
            // confirming an IME candidate, without swallowing post-compositionend Enter.
            if (event.isComposing || event.keyCode === 229 || view.composing) {
              if (event.key === "Enter") {
                event.stopPropagation();
                return true;
              }
              return false;
            }

            // The empty editor's suggestion: Tab or ArrowRight takes it in (never sends).
            const offered = cb.suggestion;
            if (offered !== null && !cb.disabled && !composerNodeHasText(view.state.doc)) {
              const plain = !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey;
              if (plain && (event.key === "Tab" || event.key === "ArrowRight")) {
                event.preventDefault();
                acceptSuggestion(view, offered);
                return true;
              }
            }

            // W5-S2 trigger menu keyboard routing runs before Enter-to-send and prompt history.
            if (event.key !== "Escape" && !cb.disabled && cb.onEditorKeyDown?.(event)) {
              if (event.key === "Enter") {
                lastMenuEnterPickAtRef.current = now;
              }
              return true;
            }

            // Tab / Shift+Tab indents or outdents Markdown list items in plain-text prompts.
            if (handleMarkdownListTabKey(view, event, cb.disabled)) {
              return true;
            }

            // Cmd+Shift+V (macOS) / Ctrl+Shift+V (non-mac) arms paste-as-plain-text.
            if (isPasteAsPlainTextShortcut(event, cb.macPlatform)) {
              pasteAsTextArmRef.current.arm();
              return false;
            }

            // Composer stash shortcut (default Mod+S; honors custom rebinds and unassigns).
            if (isPromptStashShortcut(event, cb.macPlatform)) {
              event.preventDefault();
              event.stopPropagation();
              if (!cb.disabled) cb.onStash?.();
              return true;
            }

            // ArrowUp / ArrowDown prompt history when caret sits on the visual start/end edge.
            if (
              (event.key === "ArrowUp" || event.key === "ArrowDown") &&
              !event.shiftKey &&
              !event.altKey &&
              !event.metaKey &&
              !event.ctrlKey &&
              !cb.disabled
            ) {
              const edge = event.key === "ArrowUp" ? "start" : "end";
              if (isCaretAtVisualEdge(view, edge)) {
                const handled =
                  cb.onHistoryNavigate?.(event.key === "ArrowUp" ? "backward" : "forward") ?? false;
                if (handled) {
                  event.preventDefault();
                  return true;
                }
              }
              return false;
            }

            // Enter submission (honors sendShortcut setting & one-shot opposite follow-up chord; Shift+Enter inserts newline).
            if (event.key === "Enter") {
              if (cb.disabled) {
                event.preventDefault();
                return true;
              }
              // 500 ms Enter-pick submit guard: blocks accidental send right after accepting a menu item with Enter
              // while still allowing explicit Shift+Enter newlines.
              if (
                !event.shiftKey &&
                now - lastMenuEnterPickAtRef.current < ENTER_PICK_SUBMIT_GUARD_MS
              ) {
                event.preventDefault();
                return true;
              }
              const currentPrompt = serializeComposerDoc(view.state.doc, cb.richText);
              const submission = resolveComposerEnterSubmission({
                event,
                sendShortcut: cb.sendShortcut,
                prompt: currentPrompt,
                macPlatform: cb.macPlatform,
                inMultilineBlock: isSelectionInMultilineBlock(view.state),
                isRunning: cb.isRunning,
              });
              if (submission) {
                event.preventDefault();
                if (currentPrompt !== lastSerializedRef.current) {
                  lastSerializedRef.current = currentPrompt;
                  cb.onChange(currentPrompt);
                }
                const liveRecords = extractContextRecordsFromTipTapDoc(view.state.doc);
                if (!areContextRecordsEqual(liveRecords, lastContextRecordsRef.current)) {
                  lastContextRecordsRef.current = liveRecords;
                  cb.onContextRecordsChange?.(liveRecords);
                }
                cb.onSubmit(submission.alternateModifier ? { alternateModifier: true } : undefined);
                return true;
              }
              // Explicit Shift+Enter inserts a hardBreak cleanly (or newline inside code block).
              if (event.shiftKey && !event.metaKey && !event.ctrlKey && !event.altKey) {
                return false;
              }
            }

            return false;
          },
          handlePaste(view, event) {
            const cb = callbacksRef.current;
            if (cb.disabled) return true;
            const clipboardData = event.clipboardData;
            if (!clipboardData) return false;

            const plainText = clipboardData.getData("text/plain");
            const html = clipboardData.getData("text/html");
            const split = splitTransferredFiles(clipboardData);
            const folders = split.folders;
            const files = split.files.length > 0 || folders.length > 0 ? split.files : Array.from(clipboardData.files ?? []);
            const pasteAsPlainText = pasteAsTextArmRef.current.consume();

            if (folders.length > 0 && cb.onPasteFolders) {
              event.preventDefault();
              event.stopPropagation();
              cb.onPasteFolders(folders);
              if (files.length > 0) cb.onPasteFiles?.(files);
              return true;
            }

            // Match v1 shouldHandleComposerAttachmentPaste & imagesToAttachBesidePastedText
            // (composerAttachmentFiles.ts:204-262, ChatComposer.tsx:2751-2757):
            // rich-text copies (Word/Pages/Excel/web) put a bitmap alongside text; never swallow prose text.
            if (files.length > 0 && cb.onPasteFiles && !(pasteAsPlainText && plainText.length > 0)) {
              const imageFiles = files.filter(isPastedImageFile);
              const mediaFiles = files.filter(isPastedMediaFile);
              const hasSpecialAttachFile = files.some(isDngOrSvgFile);
              const htmlImageContent = html ? clipboardHtmlImageContent(html) : "none";
              const attachOnly =
                hasSpecialAttachFile ||
                plainText.length === 0 ||
                isOnlyMacOsEphemeralTempPaths(plainText, files.map((file) => file.name)) ||
                (imageFiles.length > 0 &&
                  (htmlImageContent === "only-image" || isOnlyFileNames(plainText, files))) ||
                (mediaFiles.length > 0 && isOnlyFileNames(plainText, files));
              if (attachOnly) {
                event.preventDefault();
                cb.onPasteFiles(files);
                return true;
              }
              if (!pasteAsPlainText && plainText.length > 0 && htmlImageContent === "image-and-text" && imageFiles.length > 0) {
                cb.onPasteFiles(imageFiles);
              }
            }

            if (plainText.length > 0) {
              const classification = evaluateLargePaste({
                text: plainText,
                canAttach: Boolean(cb.onLargePaste),
                bypass: pasteAsPlainText,
                inCodeBlock: isSelectionInCodeBlock(view.state),
                currentDraftChars: view.state.doc.textContent.length,
                selectionChars: Math.max(0, view.state.selection.to - view.state.selection.from),
              });
              if (classification.strippedHiddenChars > 0) {
                toastManager.add({
                  type: "info",
                  title: webT(
                    classification.strippedHiddenChars === 1
                      ? "composer.pastedTextHiddenCharsOne"
                      : "composer.pastedTextHiddenCharsOther",
                    { count: classification.strippedHiddenChars },
                  ),
                });
              }
              const sanitizedPlain = classification.sanitizedText;
              if (classification.disposition === "attachment" && cb.onLargePaste) {
                event.preventDefault();
                cb.onLargePaste(sanitizedPlain);
                return true;
              }

              // Thread links ("Copy thread", an agent's goat-thread:// link) become thread chips; several stack in one
              // row. Cmd/Ctrl+Shift+V keeps them as text.
              if (
                !pasteAsPlainText &&
                cb.hasChipExtensions &&
                tryDispatchPastedThreadLinks(
                  view,
                  sanitizedPlain,
                  cb.hostClient?.getSnapshot().state.cards ?? {},
                )
              ) {
                event.preventDefault();
                return true;
              }

              if (pasteAsPlainText || classification.strippedHiddenChars > 0) {
                event.preventDefault();
                dispatchPlainTextPaste(view, sanitizedPlain);
                return true;
              }
            }

            return false;
          },
          handleDOMEvents: {
            keydown(view, event) {
              if (event.key !== "Escape" || event.defaultPrevented) return false;
              if (event.isComposing || event.keyCode === 229 || view.composing) {
                event.stopPropagation();
                return true;
              }
              const cb = callbacksRef.current;
              if (cb.suggestion !== null && !cb.disabled && !composerNodeHasText(view.state.doc)) {
                event.preventDefault();
                event.stopPropagation();
                cb.suggestion.onDismiss();
                return true;
              }
              if (!cb.disabled && cb.onEditorKeyDown?.(event)) return true;
              // ProseMirror otherwise calls preventDefault on bare Escape, even when it takes no action.
              // Skip its key handler so the unclaimed key can reach the window's Escape stack.
              return !event.shiftKey && !event.altKey && !event.metaKey && !event.ctrlKey;
            },
            compositionend(view) {
              if (!deferredImeUpdateRef.current || syncingExternalRef.current) return false;
              deferredImeUpdateRef.current = false;
              const cb = callbacksRef.current;
              const extracted = extractComposerDocCached(view.state.doc, cb.richText);
              cb.onTriggerEvent?.({
                type: "edit",
                trigger: detectTriggerInEditorState(view.state),
              });
              if (extracted.serialized !== lastSerializedRef.current) {
                lastSerializedRef.current = extracted.serialized;
                cb.onChange(extracted.serialized);
              }
              cb.onDraftChipsChange?.(extracted.draftChips);
              if (!areContextRecordsEqual(extracted.contextRecords, lastContextRecordsRef.current)) {
                lastContextRecordsRef.current = extracted.contextRecords;
                cb.onContextRecordsChange?.(extracted.contextRecords);
              }
              return false;
            },
          },
        },
        onUpdate({ editor: updated }) {
          if (syncingExternalRef.current) return;
          const cb = callbacksRef.current;
          const wasEmpty = lastSerializedRef.current.length === 0;
          // P14-6: bounded (childCount first, then the first text): never a whole-document scan per IME update.
          const isNowEmpty = updated.state.doc.childCount <= 1 && !composerNodeHasText(updated.state.doc);
          // Defer intermediate IME composition updates for non-empty editors, but never defer
          // empty<->non-empty transitions so the placeholder never overlaps active CJK text.
          if (updated.view.composing && !wasEmpty && !isNowEmpty) {
            deferredImeUpdateRef.current = true;
            return;
          }
          deferredImeUpdateRef.current = false;
          // Typing over a shown suggestion dismisses it for this run.
          if (wasEmpty && !isNowEmpty) cb.suggestion?.onDismiss();
          cb.onTriggerEvent?.({
            type: "edit",
            trigger: detectTriggerInEditorState(updated.state),
          });
          const extracted = extractComposerDocCached(updated.state.doc, cb.richText);
          if (extracted.serialized !== lastSerializedRef.current) {
            lastSerializedRef.current = extracted.serialized;
            cb.onChange(extracted.serialized);
          }
          cb.onDraftChipsChange?.(extracted.draftChips);
          if (!areContextRecordsEqual(extracted.contextRecords, lastContextRecordsRef.current)) {
            lastContextRecordsRef.current = extracted.contextRecords;
            cb.onContextRecordsChange?.(extracted.contextRecords);
          }
        },
        onSelectionUpdate({ editor: updated, transaction }) {
          if (syncingExternalRef.current) return;
          if (transaction.docChanged) return;
          callbacksRef.current.onTriggerEvent?.({
            type: "caret",
            trigger: detectTriggerInEditorState(updated.state),
          });
        },
      },
      [extensions],
    );

    // Keep editable & accessibility attributes synchronized when props change without recreating the editor.
    useEffect(() => {
      if (!editor) return;
      const syncAttributes = () => {
        // Tiptap reports an unmounted or destroyed view through isDestroyed. Mount applies them later.
        if (editor.isDestroyed) return;
        editor.setEditable(!disabled, false);
        const dom = editor.view.dom;
        dom.setAttribute("aria-label", ariaLabel);
        dom.setAttribute("aria-placeholder", placeholder);
        if (title) dom.setAttribute("title", title);
        else dom.removeAttribute("title");
        if (disabled) {
          dom.setAttribute("aria-disabled", "true");
          dom.setAttribute("aria-readonly", "true");
        } else {
          dom.removeAttribute("aria-disabled");
          dom.removeAttribute("aria-readonly");
        }
      };
      syncAttributes();
      editor.on("mount", syncAttributes);
      return () => { editor.off("mount", syncAttributes); };
    }, [editor, disabled, ariaLabel, placeholder, title]);

    // Listen for desktop menu "paste-as-text" event (v1 desktopPasteAsText.ts).
    useEffect(() => {
      if (typeof window === "undefined") return;
      const onDesktopPasteAsText = () => {
        pasteAsTextArmRef.current.arm();
      };
      window.addEventListener(DESKTOP_PASTE_AS_TEXT_EVENT, onDesktopPasteAsText);
      return () => window.removeEventListener(DESKTOP_PASTE_AS_TEXT_EVENT, onDesktopPasteAsText);
    }, []);

    // Sync external value updates (thread switch, clear on send, quote-reply, Ask insert, history, stash).
    useEffect(() => {
      if (!editor || editor.isDestroyed) return;
      const identityChanged = lastDraftIdentityRef.current !== draftIdentity;
      lastDraftIdentityRef.current = draftIdentity;
      const prevConfig = lastSyncedConfigRef.current;
      const configChanged =
        prevConfig.editor !== editor ||
        prevConfig.richText !== richText ||
        prevConfig.hasChipExtensions !== hasChipExtensions;
      lastSyncedConfigRef.current = { editor, richText, hasChipExtensions };

      // Never wipe active IME composition on unrelated prop updates unless switching drafts.
      if (editor.view.composing && !identityChanged) return;

      const savedRecords =
        contextRecords && contextRecords.length > 0
          ? pruneStaleTabContextRecords(value, contextRecords)
          : undefined;
      // Fast-path short-circuit: when typing echoed back the exact serialized value and no record
      // rehydration is possible, skip re-walking the ProseMirror document completely.
      if (
        !identityChanged &&
        !configChanged &&
        value === lastSerializedRef.current &&
        (!hasChipExtensions || savedRecords === undefined)
      ) {
        return;
      }

      const extracted = extractComposerDocCached(editor.state.doc, richText);
      const currentSerialized = extracted.serialized;
      const liveRecords = extracted.contextRecords;
      const needsRecordRehydration =
        hasChipExtensions &&
        savedRecords !== undefined &&
        savedRecords.some((record) => {
          if (record.kind === "tab") {
            return !liveRecords.some((live) => live.kind === "tab" && live.tabId === record.tabId);
          }
          if (record.kind === "thread" && record.machine) {
            return liveRecords.some(
              (live) =>
                live.kind === "thread" &&
                live.threadId === record.threadId &&
                live.machine?.nodeId === record.machine?.nodeId &&
                live.machine?.name !== record.machine?.name,
            );
          }
          return false;
        });
      if (value === currentSerialized && !needsRecordRehydration && !identityChanged) {
        lastSerializedRef.current = value;
        lastContextRecordsRef.current = liveRecords;
        return;
      }
      whileSyncingExternal(syncingExternalRef, () => {
        const nextDoc = parseMarkdownToTiptapContent(value, richText, {
          parseChips: hasChipExtensions,
          ...pruneDraftChips(value, !identityChanged && value === currentSerialized ? extracted.draftChips : draftChips),
          ...(savedRecords && savedRecords.length > 0 ? { tabRecords: savedRecords } : {}),
        });
        editor.commands.setContent(nextDoc, { emitUpdate: false });
        lastSerializedRef.current = value;
        lastContextRecordsRef.current = extractComposerDocCached(editor.state.doc, richText).contextRecords;
      });
      callbacksRef.current.onTriggerEvent?.({ type: "reset", trigger: null });
    }, [editor, value, richText, hasChipExtensions, contextRecords, draftChips, draftIdentity]);

    useImperativeHandle(
      ref,
      () => ({
        focus: () => {
          if (editor?.isDestroyed) return;
          editor?.commands.focus();
        },
        focusAtEnd: () => {
          if (editor?.isDestroyed) return;
          editor?.commands.focus("end");
        },
        insertText: (text: string) => {
          if (!editor || editor.isDestroyed || !text) return;
          const { state } = editor;
          const endPos = state.doc.content.size - 1;
          const tr = state.tr.insertText(text, endPos, endPos);
          tr.setSelection(TextSelection.create(tr.doc, Math.min(tr.doc.content.size, endPos + text.length)));
          editor.view.dispatch(tr);
          editor.view.focus();
        },
        insertTextAtCursor: (text: string) => {
          if (!editor || !text) return;
          const { state } = editor;
          const { from, to } = state.selection;
          const tr = state.tr.insertText(text, from, to);
          tr.setSelection(TextSelection.create(tr.doc, from + text.length));
          editor.view.dispatch(tr);
          editor.view.focus();
        },
        insertChips: (chips: ReadonlyArray<ComposerChipInsertion>) => {
          if (chips.length === 0) return;
          if (!editor || editor.isDestroyed) {
            const current = callbacksRef.current.value;
            const appended = chips.map((chip) => chip.attrs.source).join(" ");
            const separator = current.length === 0 || /\s$/.test(current) ? "" : " ";
            callbacksRef.current.onChange(`${current}${separator}${appended} `);
            return;
          }
          const { state } = editor;
          const threadChipKey = (host: string, id: string) => (host ? `${host}:${id}` : `local:${id}`);
          const existingThreadIds = new Set<string>();
          state.doc.descendants((node) => {
            if (node.type.name === "composer-thread") {
              const id = String(node.attrs.threadId ?? "").trim();
              const host = String(node.attrs.host ?? "").trim();
              if (id) existingThreadIds.add(threadChipKey(host, id));
            }
          });
          const seenBatchThreadIds = new Set<string>();
          const uniqueChips = chips.filter((chip) => {
            if (chip.type !== "composer-thread") return true;
            const id = chip.attrs.threadId.trim();
            const host = (chip.attrs.host ?? "").trim();
            const key = threadChipKey(host, id);
            if (!id || existingThreadIds.has(key) || seenBatchThreadIds.has(key)) return false;
            seenBatchThreadIds.add(key);
            return true;
          });
          if (uniqueChips.length === 0) {
            if (editor.isDestroyed) return;
            editor.view.focus();
            return;
          }
          const maxPos = Math.max(1, state.doc.content.size - 1);
          const from = editor.isFocused ? Math.max(1, Math.min(maxPos, state.selection.from)) : maxPos;
          const to = editor.isFocused ? Math.max(from, Math.min(maxPos, state.selection.to)) : maxPos;
          const $from = state.doc.resolve(from);
          const beforeNode = $from.parent.isTextblock && $from.parentOffset > 0 ? $from.nodeBefore : null;
          const needsLeadingSpace =
            beforeNode !== null &&
            (beforeNode.isText
              ? !/\s$/.test(beforeNode.text ?? "")
              : beforeNode.type.name !== "hardBreak");
          const hasTrailingSpace =
            to < state.doc.content.size && state.doc.textBetween(to, to + 1, "\0", "\0") === " ";
          const replaceTo = hasTrailingSpace ? to + 1 : to;

          const nodesToInsert: ProseMirrorNode[] = [];
          if (needsLeadingSpace) {
            nodesToInsert.push(state.schema.text(" "));
          }
          for (const chip of uniqueChips) {
            const nodeType = state.schema.nodes[chip.type];
            if (nodeType) {
              nodesToInsert.push(nodeType.create(chip.attrs));
            } else {
              nodesToInsert.push(state.schema.text(chip.attrs.source));
            }
            nodesToInsert.push(state.schema.text(" "));
          }
          const insertedSize = nodesToInsert.reduce((sum, node) => sum + node.nodeSize, 0);
          const tr = state.tr.replaceWith(from, replaceTo, nodesToInsert);
          const nextCursor = Math.min(tr.doc.content.size, from + insertedSize);
          tr.setSelection(TextSelection.near(tr.doc.resolve(nextCursor)));
          if (editor.isDestroyed) return;
          editor.view.dispatch(tr);
          callbacksRef.current.onTriggerEvent?.({ type: "reset", trigger: null });
          editor.view.focus();
        },
        getValue: () => {
          if (!editor) return callbacksRef.current.value;
          return serializeComposerDoc(editor.state.doc, callbacksRef.current.richText);
        },
        getContextRecords: () => {
          if (!editor) {
            return extractContextRecordsFromMarkdown(
              callbacksRef.current.value,
              callbacksRef.current.contextRecords,
            );
          }
          const live = extractContextRecordsFromTipTapDoc(editor.state.doc);
          const text = serializeComposerDoc(editor.state.doc, callbacksRef.current.richText);
          const prunedSaved = pruneStaleTabContextRecords(
            text,
            callbacksRef.current.contextRecords ?? [],
          );
          return mergeContextRecords(live, extractContextRecordsFromMarkdown(text, prunedSaved));
        },
        setValue: (markdown: string, options) => {
          if (!editor || editor.isDestroyed) {
            callbacksRef.current.onChange(markdown);
            if (markdown.length === 0) {
              lastContextRecordsRef.current = [];
              callbacksRef.current.onContextRecordsChange?.([]);
            }
            return;
          }
          whileSyncingExternal(syncingExternalRef, () => {
            const savedRecords =
              markdown.length > 0 ? callbacksRef.current.contextRecords : undefined;
            const nextDoc = parseMarkdownToTiptapContent(markdown, callbacksRef.current.richText, {
              parseChips: callbacksRef.current.hasChipExtensions,
              ...pruneDraftChips(markdown, extractDraftChips(editor.state.doc)),
              ...(savedRecords && savedRecords.length > 0 ? { tabRecords: savedRecords } : {}),
            });
            editor.commands.setContent(nextDoc, { emitUpdate: false });
            lastSerializedRef.current = markdown;
            lastContextRecordsRef.current = extractContextRecordsFromTipTapDoc(editor.state.doc);
          });
          callbacksRef.current.onTriggerEvent?.({ type: "reset", trigger: null });
          callbacksRef.current.onChange(markdown);
          callbacksRef.current.onContextRecordsChange?.(lastContextRecordsRef.current);
          if (options?.focus === "end") {
            if (!editor.isDestroyed) editor.commands.focus("end");
          } else if (options?.focus === "start") {
            if (!editor.isDestroyed) editor.commands.focus("start");
          }
        },
        isCaretAtVisualEdge: (edge: "start" | "end") => {
          if (!editor || editor.isDestroyed) return true;
          return isCaretAtVisualEdge(editor.view, edge);
        },
        replaceTriggerWithChip: (trigger: EditorTriggerMatch, chip: ComposerChipInsertion) => {
          if (!editor || editor.isDestroyed) return;
          const { state } = editor;
          const nodeType = state.schema.nodes[chip.type];
          if (!nodeType) return;
          const maxPos = state.doc.content.size;
          const from = Math.max(1, Math.min(maxPos, trigger.pmFrom));
          const to = Math.max(from, Math.min(maxPos, trigger.pmTo));
          // Swallow one existing trailing space to prevent double spaces.
          const hasTrailingSpace =
            to < maxPos && state.doc.textBetween(to, to + 1, "\0", "\0") === " ";
          const replaceTo = hasTrailingSpace ? to + 1 : to;
          const chipNode = nodeType.create(chip.attrs);
          const spaceNode = state.schema.text(" ");
          const tr = state.tr.replaceWith(from, replaceTo, [chipNode, spaceNode]);
          const nextCursor = Math.min(tr.doc.content.size, from + chipNode.nodeSize + 1);
          tr.setSelection(TextSelection.create(tr.doc, nextCursor));
          editor.view.dispatch(tr);
          callbacksRef.current.onTriggerEvent?.({ type: "reset", trigger: null });
          editor.view.focus();
        },
        replaceTriggerWithText: (
          trigger: EditorTriggerMatch,
          text: string,
          options?: { readonly appendSpace?: boolean; readonly keepTriggerOpen?: boolean },
        ) => {
          if (!editor || editor.isDestroyed) return;
          const { state } = editor;
          const maxPos = state.doc.content.size;
          const from = Math.max(1, Math.min(maxPos, trigger.pmFrom));
          const to = Math.max(from, Math.min(maxPos, trigger.pmTo));
          const appendSpace = options?.appendSpace ?? true;
          const hasTrailingSpace =
            appendSpace && to < maxPos && state.doc.textBetween(to, to + 1, "\0", "\0") === " ";
          const replaceTo = hasTrailingSpace ? to + 1 : to;
          const insertion = appendSpace ? `${text} ` : text;
          const tr = state.tr.insertText(insertion, from, replaceTo);
          const nextCursor = Math.min(tr.doc.content.size, from + insertion.length);
          tr.setSelection(TextSelection.create(tr.doc, nextCursor));
          editor.view.dispatch(tr);
          if (options?.keepTriggerOpen) {
            callbacksRef.current.onTriggerEvent?.({
              type: "edit",
              trigger: detectTriggerInEditorState(editor.state),
            });
          } else {
            callbacksRef.current.onTriggerEvent?.({ type: "reset", trigger: null });
          }
          editor.view.focus();
        },
        clearTrigger: (trigger: EditorTriggerMatch) => {
          if (!editor || editor.isDestroyed) return;
          const { state } = editor;
          const maxPos = state.doc.content.size;
          const from = Math.max(1, Math.min(maxPos, trigger.pmFrom));
          const to = Math.max(from, Math.min(maxPos, trigger.pmTo));
          const hasTrailingSpace =
            to < maxPos && state.doc.textBetween(to, to + 1, "\0", "\0") === " ";
          const replaceTo = hasTrailingSpace ? to + 1 : to;
          const tr = state.tr.delete(from, replaceTo);
          editor.view.dispatch(tr);
          callbacksRef.current.onTriggerEvent?.({ type: "reset", trigger: null });
        },
      }),
      [editor],
    );

    const showPlaceholder = value.length === 0;
    const shownSuggestion = showPlaceholder && !disabled ? suggestion : null;

    return (
      <div
        data-composer-editor-container="true"
        className="relative w-full"
        style={{ fontFamily: "var(--font-sans)" }}
      >
        {(largePastes.length > 0 || value.length >= COMPOSER_DRAFT_NEAR_LIMIT_CHARS) && onRemoveLargePaste ? (
          <LargePasteStrip
            pastes={largePastes}
            uploadItems={pasteUploadItems}
            uploadsAvailable={props.pasteUploadsAvailable === true}
            draftChars={value.length}
            disabled={disabled}
            onRemove={onRemoveLargePaste}
            {...(onExpandLargePaste ? { onExpandInline: onExpandLargePaste } : {})}
            {...(onRetryPasteUpload ? { onRetryUpload: onRetryPasteUpload } : {})}
            {...(props.onReplaceLargePaste ? { onReplace: props.onReplaceLargePaste } : {})}
          />
        ) : null}
        <div className="relative w-full">
          {shownSuggestion ? (
            <ComposerSuggestionGhost
              suggestion={shownSuggestion}
              onAccept={() => {
                if (editor && !editor.isDestroyed) acceptSuggestion(editor.view, shownSuggestion);
              }}
            />
          ) : showPlaceholder ? (
            <span
              aria-hidden="true"
              data-composer-placeholder="true"
              className="pointer-events-none absolute top-0 left-0 select-none truncate right-0 text-[14px] leading-[22px] text-muted-foreground"
            >
              {placeholder}
            </span>
          ) : null}
          <EditorContent editor={editor} />
        </div>
      </div>
    );
  },
);
