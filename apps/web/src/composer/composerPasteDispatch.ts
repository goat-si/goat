// Extracted ProseMirror paste handler for ComposerPromptEditor (keeps ComposerPromptEditor.tsx under line budgets).
// Enforces secret isolation BEFORE large-paste collapse or editor insertion so raw secrets never reach
// TipTap text, localStorage drafts, or IndexedDB large-paste blobs.
// The @goat2/secret-redaction/text detector chunk is loaded lazily on first secret-candidate paste so
// threads first-frame JS stays lean while event.preventDefault() still runs synchronously on every candidate.
import { isOnlyMacOsEphemeralTempPaths, type ComposerPasteClassification } from "@goat2/client";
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
import type { SecretIsolationResult } from "./composerSecretIsolation.ts";
import { mayContainPastedSecret } from "@goat2/client-runtime/secret-paste";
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

type SecretExtractor = (input: {
  readonly text: string;
  readonly existingNames?: ReadonlySet<string> | undefined;
  readonly existingDraftText?: string | undefined;
}) => SecretIsolationResult;

// Literal prefixes for every rule in COMPOSER_SECRET_RULE_IDS (zero regexes, O(n) scan). mayContainPastedSecret adds
// the paste scanner's own prefixes and `.env` lines.
const SECRET_LITERAL_PREFIXES: ReadonlyArray<string> = [
  "-----BEGIN ",
  "sk-",
  "ghp_",
  "gho_",
  "ghu_",
  "ghs_",
  "ghr_",
  "github_pat_",
  "glpat-",
  "gldt-",
  "glrt-",
  "glcbt-",
  "gloas-",
  "glptt-",
  "xai-",
  "AIza",
  "ya29.",
  "xox",
  "xapp-",
  "goat_mcp_",
  "g2s1.",
  "AKIA",
  "ASIA",
  "sk_live_",
  "rk_live_",
  "hf_",
  "npm_",
  "pypi-",
  "gsk_",
  "pplx-",
  "lin_api_",
  "eyJ",
];

function mightContainHighConfidenceSecret(text: string): boolean {
  for (const prefix of SECRET_LITERAL_PREFIXES) {
    if (text.includes(prefix)) return true;
  }
  if (mayContainPastedSecret(text)) return true;
  const lower = text.toLowerCase();
  return lower.includes("bearer ") || lower.includes("bearer\t");
}

let cachedExtractor: SecretExtractor | null = null;
let extractorPromise: Promise<SecretExtractor> | null = null;

function loadSecretExtractor(): Promise<SecretExtractor> {
  if (cachedExtractor) return Promise.resolve(cachedExtractor);
  if (!extractorPromise) {
    extractorPromise = import("./composerSecretIsolation.ts").then(
      (mod) => {
        cachedExtractor = mod.extractIsolatedSecrets;
        return mod.extractIsolatedSecrets;
      },
      (error: unknown) => {
        extractorPromise = null;
        throw error;
      },
    );
  }
  return extractorPromise;
}

/** One pass over the text, however many placeholders change. */
function replacePlaceholders(text: string, changes: ReadonlyMap<string, string>): string {
  if (changes.size === 0) return text;
  const parts: string[] = [];
  let cursor = 0;
  for (let start = text.indexOf("[secret:"); start !== -1; start = text.indexOf("[secret:", cursor)) {
    const end = text.indexOf("]", start) + 1;
    if (end === 0) break;
    const placeholder = text.slice(start, end);
    parts.push(text.slice(cursor, start), changes.get(placeholder) ?? placeholder);
    cursor = end;
  }
  parts.push(text.slice(cursor));
  return parts.join("");
}

function finalizePlainTextPaste(input: {
  readonly view: EditorView;
  readonly cb: ComposerPasteCallbacks;
  readonly sanitizedPlain: string;
  readonly initialClassification: ComposerPasteClassification;
  readonly isolation: SecretIsolationResult;
  readonly pasteAsPlainText: boolean;
  readonly inCodeBlock: boolean;
  readonly currentDraftChars: number;
  readonly selectionChars: number;
  readonly forceDispatch: boolean;
}): boolean {
  const {
    view,
    cb,
    sanitizedPlain,
    initialClassification,
    isolation,
    pasteAsPlainText,
    inCodeBlock,
    currentDraftChars,
    selectionChars,
    forceDispatch,
  } = input;

  let effectiveText = isolation.extracted.length > 0 ? isolation.redactedText : sanitizedPlain;
  const chips = isolateSecretsInScope(cb.secretScopeKey, isolation.extracted);
  // A key that is already held keeps its first placeholder, so both places in the message name the same key.
  const renamed = new Map<string, string>();
  isolation.extracted.forEach((item, index) => {
    const placeholder = chips[index]?.placeholder;
    if (placeholder && placeholder !== item.placeholder) renamed.set(item.placeholder, placeholder);
  });
  effectiveText = replacePlaceholders(effectiveText, renamed);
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
    return true;
  }

  // Always intercept inline paste when secrets were isolated so ProseMirror never falls through to raw HTML paste.
  if (
    forceDispatch ||
    isolation.extracted.length > 0 ||
    pasteAsPlainText ||
    initialClassification.strippedHiddenChars > 0
  ) {
    dispatchPlainTextPaste(view, effectiveText);
    return true;
  }

  return false;
}

export function handleComposerEditorPaste(
  view: EditorView,
  event: ClipboardEvent,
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

  return insertExternalText(view, event, plainText, getCallbacks, pasteAsPlainText);
}

/**
 * Text dragged in from another window or app. Without this the editor would insert a dropped key as it is. Moves inside
 * the editor, files and thread references keep their own handling.
 */
export function handleComposerEditorDrop(
  view: EditorView,
  event: DragEvent,
  droppedText: string,
  moved: boolean,
  getCallbacks: () => ComposerPasteCallbacks,
): boolean {
  const transfer = event.dataTransfer;
  if (moved || !transfer || transfer.files.length > 0 || getCallbacks().disabled) return false;
  const text = transfer.getData("text/plain") || droppedText;
  if (!mightContainHighConfidenceSecret(evaluateLargePaste({ text, canAttach: false }).sanitizedText)) return false;
  const position = view.posAtCoords({ left: event.clientX, top: event.clientY });
  if (position) {
    view.dispatch(view.state.tr.setSelection(TextSelection.near(view.state.doc.resolve(position.pos))));
  }
  event.preventDefault();
  if (!insertExternalText(view, event, text, getCallbacks, false)) dispatchPlainTextPaste(view, text);
  return true;
}

function insertExternalText(
  view: EditorView,
  event: Event,
  plainText: string,
  getCallbacks: () => ComposerPasteCallbacks,
  pasteAsPlainText: boolean,
): boolean {
  const cb = getCallbacks();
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

    const sanitizedPlain = initialClassification.sanitizedText;
    const candidate = mightContainHighConfidenceSecret(sanitizedPlain);

    // Step 2: When a candidate secret prefix is present and the detector chunk isn't loaded yet,
    // preventDefault() synchronously so raw secret bytes NEVER hit TipTap/HTML paste, then load
    // @goat2/secret-redaction/text on demand and dispatch the isolated/redacted result.
    if (candidate && cachedExtractor === null) {
      event.preventDefault();
      const capturedScopeKey = cb.secretScopeKey;
      void loadSecretExtractor().then(
        (extract) => {
          const latestCb = getCallbacks();
          if (view.isDestroyed || latestCb.disabled || latestCb.secretScopeKey !== capturedScopeKey) {
            return;
          }
          const isolation = extract({
            text: sanitizedPlain,
            existingNames: getIsolatedSecretNames(latestCb.secretScopeKey),
            existingDraftText: view.state.doc.textContent,
          });
          finalizePlainTextPaste({
            view,
            cb: latestCb,
            sanitizedPlain,
            initialClassification,
            isolation,
            pasteAsPlainText,
            inCodeBlock,
            currentDraftChars: view.state.doc.textContent.length,
            selectionChars: Math.max(0, view.state.selection.to - view.state.selection.from),
            forceDispatch: true,
          });
        },
        () => {
          // Fail safe: text that could hold a key is not pasted unchecked, and the person is told why nothing appeared.
          toastManager.add({ type: "error", title: webT("composer.secretCheckFailed") });
        },
      );
      return true;
    }

    const isolation: SecretIsolationResult =
      candidate && cachedExtractor !== null
        ? cachedExtractor({
            text: sanitizedPlain,
            existingNames: getIsolatedSecretNames(cb.secretScopeKey),
            existingDraftText: view.state.doc.textContent,
          })
        : { redactedText: sanitizedPlain, extracted: [] };

    const handled = finalizePlainTextPaste({
      view,
      cb,
      sanitizedPlain,
      initialClassification,
      isolation,
      pasteAsPlainText,
      inCodeBlock,
      currentDraftChars,
      selectionChars,
      forceDispatch: false,
    });
    if (handled) {
      event.preventDefault();
      return true;
    }
  }

  return false;
}
