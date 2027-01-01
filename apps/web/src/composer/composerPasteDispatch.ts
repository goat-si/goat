// Extracted ProseMirror paste handler for ComposerPromptEditor (keeps ComposerPromptEditor.tsx under line budgets).
// Text with a key waits in the secret shield until the person decides, so a key never reaches the editor, a saved draft
// or a collapsed paste without an explicit choice.
// The @goat2/secret-redaction/text detector chunk is loaded lazily on first secret-candidate paste so
// threads first-frame JS stays lean while event.preventDefault() still runs synchronously on every candidate.
import { isOnlyMacOsEphemeralTempPaths, type ComposerPasteClassification } from "@goat2/client";
import type { Slice } from "@tiptap/pm/model";
import { TextSelection } from "@tiptap/pm/state";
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
import type { SecretChipAttrs } from "./composerSecretRef.ts";
import { loadedSecretFinder, loadSecretFinder, mightContainSecret, type SecretFinder } from "./composerSecretDetector.ts";
import { beginShieldCheck, raiseSecretShield, type ShieldDecision } from "./composerSecretShield.ts";
import { replaceInMessage } from "./composerSendCheck.ts";

export interface ComposerPasteCallbacks {
  readonly disabled: boolean;
  readonly hasChipExtensions: boolean;
  readonly hostClient: HostClient | null;
  readonly secretScopeKey: string;
  readonly onLargePaste?: ((pastedText: string) => void) | undefined;
  readonly onPasteFiles?: ((files: ReadonlyArray<File>) => void) | undefined;
  readonly onPasteFolders?: ((folders: ReadonlyArray<File>) => void) | undefined;
}

interface PlainTextPaste {
  readonly view: EditorView;
  readonly cb: ComposerPasteCallbacks;
  readonly text: string;
  readonly classification: ComposerPasteClassification;
  readonly pasteAsPlainText: boolean;
  /** The browser's own paste was stopped, so the text has to be inserted here. */
  readonly forceDispatch: boolean;
  readonly chips?: ReadonlyArray<SecretChipAttrs>;
}

function finalizePlainTextPaste({ view, cb, text, classification, pasteAsPlainText, forceDispatch, chips = [] }: PlainTextPaste): boolean {
  if (classification.disposition === "attachment" && cb.onLargePaste) {
    cb.onLargePaste(text);
    return true;
  }
  // Thread links ("Copy thread", an agent's goat-thread:// link) become thread chips; several stack in one
  // row. Cmd/Ctrl+Shift+V keeps them as text.
  if (
    !pasteAsPlainText &&
    chips.length === 0 &&
    cb.hasChipExtensions &&
    tryDispatchPastedThreadLinks(view, text, cb.hostClient?.getSnapshot().state.cards ?? {})
  ) {
    return true;
  }
  if (forceDispatch || pasteAsPlainText || classification.strippedHiddenChars > 0) {
    dispatchPlainTextPaste(view, text, cb.hasChipExtensions ? chips : []);
    return true;
  }
  return false;
}

/** Puts text that waited in the secret shield at the cursor, or changes it where it stands. False while the composer takes no text. */
export function insertDecidedText(view: EditorView, cb: ComposerPasteCallbacks, decision: ShieldDecision): boolean {
  if (view.isDestroyed || cb.disabled) return false;
  const { text, chips, asPlainText: pasteAsPlainText } = decision;
  if (text === "") {
    view.focus();
    return true;
  }
  if (decision.inMessage) return replaceInMessage(view, decision, cb.hasChipExtensions ? chips : []);
  finalizePlainTextPaste({ view, cb, text, classification: classifyPaste(view, cb, text, pasteAsPlainText), pasteAsPlainText, forceDispatch: true, chips });
  view.focus();
  return true;
}

/** The text that formatted content puts into the message. A chip counts with the reference that it carries. */
function textOfSlice(slice: Slice): string {
  return slice.content.textBetween(0, slice.content.size, "\n", (leaf) => String(leaf.attrs.source ?? "\n"));
}

const withoutHiddenChars = (text: string) => evaluateLargePaste({ text, canAttach: false }).sanitizedText;

function classifyPaste(view: EditorView, cb: ComposerPasteCallbacks, text: string, pasteAsPlainText: boolean): ComposerPasteClassification {
  return evaluateLargePaste({
    text,
    canAttach: Boolean(cb.onLargePaste),
    bypass: pasteAsPlainText,
    inCodeBlock: isSelectionInCodeBlock(view.state),
    currentDraftChars: view.state.doc.textContent.length,
    selectionChars: Math.max(0, view.state.selection.to - view.state.selection.from),
  });
}

export function handleComposerEditorPaste(
  view: EditorView,
  event: ClipboardEvent,
  slice: Slice,
  getCallbacks: () => ComposerPasteCallbacks,
  pasteAsPlainText: boolean,
): boolean {
  const cb = getCallbacks();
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
    const onlyFileNames = isOnlyFileNames(plainText, files);
    const attachOnly =
      hasSpecialAttachFile ||
      plainText.length === 0 ||
      isOnlyMacOsEphemeralTempPaths(plainText, files.map((file) => file.name)) ||
      (imageFiles.length > 0 && (htmlImageContent === "only-image" || onlyFileNames)) ||
      (mediaFiles.length > 0 && onlyFileNames) ||
      (htmlImageContent === "none" && onlyFileNames);
    if (attachOnly) {
      event.preventDefault();
      cb.onPasteFiles(files);
      return true;
    }
    if (!pasteAsPlainText && plainText.length > 0 && htmlImageContent === "image-and-text" && imageFiles.length > 0) {
      cb.onPasteFiles(imageFiles);
    }
  }

  return insertExternalText(view, event, plainText, plainText !== "" && (html === "" || pasteAsPlainText) ? "" : textOfSlice(slice), getCallbacks, pasteAsPlainText);
}

/**
 * Text dragged in from another window or app. Without this the editor would insert a dropped key as it is. Moves inside
 * the editor, files and thread references keep their own handling.
 */
export function handleComposerEditorDrop(
  view: EditorView,
  event: DragEvent,
  slice: Slice,
  moved: boolean,
  getCallbacks: () => ComposerPasteCallbacks,
): boolean {
  const transfer = event.dataTransfer;
  if (moved || !transfer || transfer.files.length > 0 || getCallbacks().disabled) return false;
  const droppedText = textOfSlice(slice);
  const text = transfer.getData("text/plain") || droppedText;
  if (![text, droppedText].some((candidate) => mightContainSecret(withoutHiddenChars(candidate)))) return false;
  const position = view.posAtCoords({ left: event.clientX, top: event.clientY });
  if (position) {
    view.dispatch(view.state.tr.setSelection(TextSelection.near(view.state.doc.resolve(position.pos))));
  }
  event.preventDefault();
  if (!insertExternalText(view, event, text, droppedText, getCallbacks, false)) dispatchPlainTextPaste(view, text);
  return true;
}

function insertExternalText(
  view: EditorView,
  event: Event,
  plainText: string,
  /** What the editor would insert, which can differ from the plain text. */
  formattedText: string,
  getCallbacks: () => ComposerPasteCallbacks,
  pasteAsPlainText: boolean,
): boolean {
  const cb = getCallbacks();
  if (plainText.length === 0 && formattedText.length === 0) return false;
  // Hidden characters go first, so that they cannot hide a key.
  const classification = classifyPaste(view, cb, plainText, pasteAsPlainText);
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
  const text = classification.sanitizedText;
  const finder = loadedSecretFinder();
  const suspects = [text, withoutHiddenChars(formattedText)].filter(mightContainSecret);
  // Once the detector is here, text without a key keeps the editor's own paste and its formatting.
  if (suspects.some((suspect) => finder?.(suspect).length !== 0)) {
    // The paste stops here, also while the detector's chunk still loads.
    event.preventDefault();
    const { secretScopeKey } = cb;
    const stillOpen = beginShieldCheck(secretScopeKey);
    const couldNotPaste = () => toastManager.add({ type: "error", title: webT("composer.secretCheckFailed") });
    const decide = (find: SecretFinder) => {
      // The person may have moved to another thread meanwhile, and the text belongs to this one.
      if (!stillOpen() || getCallbacks().secretScopeKey !== secretScopeKey) return;
      const found = suspects.map((suspect) => ({ text: suspect, matches: find(suspect) })).find((suspect) => suspect.matches.length > 0);
      if (found) raiseSecretShield(secretScopeKey, "paste", { ...found, asPlainText: pasteAsPlainText });
      else if (!insertDecidedText(view, getCallbacks(), { text: text || formattedText, chips: [], asPlainText: pasteAsPlainText })) couldNotPaste();
    };
    if (finder) decide(finder);
    // Text that could hold a key is not pasted unchecked, and the person is told why nothing appeared.
    else void loadSecretFinder().then(decide, () => { if (stillOpen()) couldNotPaste(); });
    return true;
  }
  if (plainText.length === 0) return false;
  const handled = finalizePlainTextPaste({ view, cb, text, classification, pasteAsPlainText, forceDispatch: false });
  if (handled) event.preventDefault();
  return handled;
}
