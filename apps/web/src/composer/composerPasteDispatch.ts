// Extracted ProseMirror paste handler for ComposerPromptEditor (keeps ComposerPromptEditor.tsx under line budgets).
// Enforces secret isolation BEFORE large-paste collapse or editor insertion so raw secrets never reach
// TipTap text, localStorage drafts, or IndexedDB large-paste blobs.
import { isOnlyMacOsEphemeralTempPaths } from "@goat2/client";
import type { EditorView } from "@tiptap/pm/view";
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";
import { toastManager } from "../components/ui/toast";
import { splitTransferredFiles } from "../components/chat/workspaceFileDrop.ts";
import {
  clipboardHtmlImageContent,
  dispatchPlainTextPaste,
  isDngOrSvgFile,
  isOnlyFileNames,
  isPastedImageFile,
  isPastedMediaFile,
  isSelectionInCodeBlock,
  tryDispatchPastedThreadLinks,
} from "./composerEditorPerf.ts";
import { evaluateLargePaste } from "./largePaste.ts";
import { extractIsolatedSecrets } from "./composerSecretIsolation.ts";
import { getIsolatedSecretNames, isolateSecretsInScope } from "./composerSecretStore.ts";

export interface ComposerPasteCallbacks {
  readonly disabled: boolean;
  readonly hasChipExtensions: boolean;
  readonly hostClient: HostClient | null;
  readonly secretScopeKey: string;
  readonly onLargePaste?: ((pastedText: string) => void) | undefined;
  readonly onPasteFiles?: ((files: ReadonlyArray<File>) => void) | undefined;
  readonly onPasteFolders?: ((folders: ReadonlyArray<File>) => void) | undefined;
}

export function handleComposerEditorPaste(
  view: EditorView,
  event: ClipboardEvent,
  cb: ComposerPasteCallbacks,
  pasteAsPlainText: boolean,
): boolean {
  if (cb.disabled) return true;
  const clipboardData = event.clipboardData;
  if (!clipboardData) return false;

  const plainText = clipboardData.getData("text/plain");
  const html = clipboardData.getData("text/html");
  const split = splitTransferredFiles(clipboardData);
  const folders = split.folders;
  const files = split.files.length > 0 || folders.length > 0 ? split.files : Array.from(clipboardData.files ?? []);

  if (folders.length > 0 && cb.onPasteFolders) {
    event.preventDefault();
    event.stopPropagation();
    cb.onPasteFolders(folders);
    if (files.length > 0) cb.onPasteFiles?.(files);
    return true;
  }

  // Match v1 shouldHandleComposerAttachmentPaste & imagesToAttachBesidePastedText:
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
    const inCodeBlock = isSelectionInCodeBlock(view.state);
    const currentDraftChars = view.state.doc.textContent.length;
    const selectionChars = Math.max(0, view.state.selection.to - view.state.selection.from);

    // Step 1: Sanitize hidden Unicode characters first so zero-width chars cannot evade secret detection.
    const initialClassification = evaluateLargePaste({
      text: plainText,
      canAttach: Boolean(cb.onLargePaste),
      bypass: pasteAsPlainText,
      inCodeBlock,
      currentDraftChars,
      selectionChars,
    });
    if (initialClassification.strippedHiddenChars > 0) {
      toastManager.add({
        type: "info",
        title: webT(
          initialClassification.strippedHiddenChars === 1
            ? "composer.pastedTextHiddenCharsOne"
            : "composer.pastedTextHiddenCharsOther",
          { count: initialClassification.strippedHiddenChars },
        ),
      });
    }

    // Step 2: Intercept high-confidence API keys / tokens into RAM-only isolated chips before any
    // text reaches TipTap, localStorage drafts, or IndexedDB large-paste blobs.
    const sanitizedPlain = initialClassification.sanitizedText;
    const isolation = extractIsolatedSecrets({
      text: sanitizedPlain,
      existingNames: getIsolatedSecretNames(cb.secretScopeKey),
      existingDraftText: view.state.doc.textContent,
    });
    if (isolation.extracted.length > 0) {
      isolateSecretsInScope(cb.secretScopeKey, isolation.extracted);
    }

    const effectiveText = isolation.extracted.length > 0 ? isolation.redactedText : sanitizedPlain;
    const finalClassification =
      isolation.extracted.length > 0
        ? evaluateLargePaste({
            text: effectiveText,
            canAttach: Boolean(cb.onLargePaste),
            bypass: pasteAsPlainText,
            inCodeBlock,
            currentDraftChars,
            selectionChars,
          })
        : initialClassification;

    if (finalClassification.disposition === "attachment" && cb.onLargePaste) {
      event.preventDefault();
      cb.onLargePaste(effectiveText);
      return true;
    }

    // Thread links ("Copy thread", an agent's goat-thread:// link) become thread chips; several stack in one
    // row. Cmd/Ctrl+Shift+V keeps them as text.
    if (
      !pasteAsPlainText &&
      isolation.extracted.length === 0 &&
      cb.hasChipExtensions &&
      tryDispatchPastedThreadLinks(
        view,
        effectiveText,
        cb.hostClient?.getSnapshot().state.cards ?? {},
      )
    ) {
      event.preventDefault();
      return true;
    }

    // Always intercept inline paste when secrets were isolated so ProseMirror never falls through to raw HTML paste.
    if (
      isolation.extracted.length > 0 ||
      pasteAsPlainText ||
      initialClassification.strippedHiddenChars > 0
    ) {
      event.preventDefault();
      dispatchPlainTextPaste(view, effectiveText);
      return true;
    }
  }

  return false;
}
