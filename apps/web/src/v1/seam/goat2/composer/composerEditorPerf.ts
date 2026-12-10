// Composer editor performance helpers (extracted from ComposerPromptEditor.tsx to stay under line budgets
// and keep React Compiler compilation clean):
// 1. Single-pass WeakMap cache for ProseMirror doc serialization + chip/context extraction.
// 2. Code-block selection check for smart paste bypass.
// 3. ProseMirror decoration plugin applying `font-kerning: none` to >256-char unbreakable runs to avoid
//    Chromium HarfBuzz quadratic kerning reshape stalls on long tokens (base64/JWT/minified code).
import { Extension } from "@tiptap/core";
import { Fragment, Slice, type Node as ProseMirrorNode } from "@tiptap/pm/model";
import { Plugin, PluginKey, type EditorState } from "@tiptap/pm/state";
import { Decoration, DecorationSet, type EditorView } from "@tiptap/pm/view";
import type { ComposerContextRecord } from "@goat2/contracts-rs";
import { splitPastedThreadLinks } from "@goat2/client/thread-link-paste";
import type { ThreadCard } from "../../../../host/wire.ts";
import { extractContextRecordsFromTipTapDoc } from "./composerContextRecords.ts";
import { extractDraftChips, type ComposerDraftChips } from "./composerDraftChips.ts";
import { serializeComposerDoc } from "./composerMarkdown.ts";
import { pastedThreadChipAttrs } from "./pastedThreadChips.ts";
import { videoMimeType } from "./videoMime.ts";

export const UNKERNED_RUN_MIN_CHARS = 256;

export interface ExtractedComposerDoc {
  readonly serialized: string;
  readonly draftChips: ComposerDraftChips;
  readonly contextRecords: ComposerContextRecord[];
}

const docExtractionCache = new WeakMap<
  ProseMirrorNode,
  { rich?: ExtractedComposerDoc; plain?: ExtractedComposerDoc }
>();

/**
 * Extracts serialized markdown, draft chips, and structured context records for a ProseMirror document
 * and memoizes the result per immutable ProseMirrorNode instance + richText flag.
 */
export function extractComposerDocCached(
  doc: ProseMirrorNode,
  richText: boolean,
): ExtractedComposerDoc {
  let bucket = docExtractionCache.get(doc);
  const existing = richText ? bucket?.rich : bucket?.plain;
  if (existing !== undefined) return existing;

  const extracted: ExtractedComposerDoc = {
    serialized: serializeComposerDoc(doc, richText),
    draftChips: extractDraftChips(doc),
    contextRecords: extractContextRecordsFromTipTapDoc(doc),
  };
  if (!bucket) {
    bucket = {};
    docExtractionCache.set(doc, bucket);
  }
  if (richText) bucket.rich = extracted;
  else bucket.plain = extracted;
  return extracted;
}

/** Returns true when the editor selection sits inside a fenced `codeBlock` node (smart paste bypass). */
export function isSelectionInCodeBlock(state: EditorState): boolean {
  const { $from } = state.selection;
  for (let depth = $from.depth; depth > 0; depth -= 1) {
    if ($from.node(depth).type.name === "codeBlock") return true;
  }
  return false;
}

const UNKERNED_RUNS_KEY = new PluginKey<DecorationSet>("goat2-unkerned-long-runs");

function buildUnkernedDecorations(doc: ProseMirrorNode): DecorationSet {
  const decorations: Decoration[] = [];
  doc.descendants((node, pos) => {
    if (!node.isText || !node.text || node.text.length <= UNKERNED_RUN_MIN_CHARS) return;
    const text = node.text;
    let runStart = -1;
    for (let i = 0; i <= text.length; i += 1) {
      const ch = i < text.length ? text.charCodeAt(i) : 32;
      const isWhitespace =
        ch === 32 || ch === 9 || ch === 10 || ch === 13 || ch === 12 || ch === 0x00a0;
      if (!isWhitespace) {
        if (runStart < 0) runStart = i;
      } else if (runStart >= 0) {
        if (i - runStart > UNKERNED_RUN_MIN_CHARS) {
          decorations.push(
            Decoration.inline(pos + runStart, pos + i, {
              style: "font-kerning: none",
              "data-unkerned-run": "true",
            }),
          );
        }
        runStart = -1;
      }
    }
  });
  return decorations.length > 0 ? DecorationSet.create(doc, decorations) : DecorationSet.empty;
}

/**
 * TipTap extension that disables kerning on contiguous non-whitespace runs longer than 256 characters.
 */
export const UnkernedLongRunsExtension = Extension.create({
  name: "goat2-unkerned-long-runs",
  addProseMirrorPlugins() {
    return [
      new Plugin<DecorationSet>({
        key: UNKERNED_RUNS_KEY,
        state: {
          init(_, state) {
            return buildUnkernedDecorations(state.doc);
          },
          apply(tr, prev, _, nextState) {
            if (!tr.docChanged) return prev;
            if (tr.getMeta("composition")) return prev.map(tr.mapping, tr.doc);
            return buildUnkernedDecorations(nextState.doc);
          },
        },
        props: {
          decorations(state) {
            return UNKERNED_RUNS_KEY.getState(state) ?? DecorationSet.empty;
          },
        },
      }),
    ];
  },
});

export function isOnlyFileNames(text: string, files: ReadonlyArray<File>): boolean {
  const names = new Set(files.map((file) => file.name));
  const lines = text.split(/\r?\n/).filter((line) => line.length > 0);
  return lines.length > 0 && lines.every((line) => names.has(line));
}

export function clipboardHtmlImageContent(html: string): "only-image" | "image-and-text" | "none" {
  if (!html) return "none";
  if (typeof DOMParser === "undefined") return "none";
  const body = new DOMParser().parseFromString(html, "text/html").body;
  if (!body.querySelector("img")) return "none";
  return (body.textContent ?? "").trim().length === 0 ? "only-image" : "image-and-text";
}

export function isDngOrSvgFile(file: Pick<File, "name" | "type">): boolean {
  const mime = file.type.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  const lower = file.name.toLowerCase();
  return (
    mime === "image/svg+xml" ||
    lower.endsWith(".svg") ||
    lower.endsWith(".dng") ||
    mime === "image/dng" ||
    mime === "image/x-dng" ||
    mime === "image/x-adobe-dng"
  );
}

export function isPastedImageFile(file: Pick<File, "name" | "type">): boolean {
  if (isDngOrSvgFile(file)) return false;
  const mime = file.type.toLowerCase();
  return mime.startsWith("image/") || /\.(?:png|jpe?g|gif|webp|heic|heif)$/i.test(file.name);
}

export function isPastedVideoFile(file: Pick<File, "name" | "type">): boolean {
  return videoMimeType({ name: file.name, mimeType: file.type }) !== null;
}

export function tryDispatchPastedThreadLinks(
  view: EditorView,
  plainText: string,
  cards: Readonly<Record<string, ThreadCard>>,
): boolean {
  const threadNode = view.state.schema.nodes["composer-thread"];
  const paragraphNode = view.state.schema.nodes.paragraph;
  if (!threadNode || !paragraphNode) return false;
  const segments = splitPastedThreadLinks(plainText);
  if (!segments.some((segment) => segment.kind === "thread")) return false;
  const lines: ProseMirrorNode[][] = [[]];
  for (const segment of segments) {
    if (segment.kind === "thread") {
      const attrs = pastedThreadChipAttrs(segment.link, cards);
      if (attrs) {
        lines[lines.length - 1]?.push(threadNode.create(attrs));
        continue;
      }
    }
    const text =
      segment.kind === "thread"
        ? plainText.slice(segment.link.start, segment.link.end)
        : segment.text;
    text
      .replace(/\r\n?/g, "\n")
      .split("\n")
      .forEach((line, index) => {
        if (index > 0) lines.push([]);
        if (line.length > 0) lines[lines.length - 1]?.push(view.state.schema.text(line));
      });
  }
  const slice =
    lines.length === 1
      ? new Slice(Fragment.fromArray(lines[0] ?? []), 0, 0)
      : new Slice(Fragment.fromArray(lines.map((line) => paragraphNode.create(null, line))), 1, 1);
  view.dispatch(view.state.tr.replaceSelection(slice).scrollIntoView());
  return true;
}

export function dispatchPlainTextPaste(view: EditorView, normalizedText: string): void {
  const lines = normalizedText.split("\n");
  const paragraphType = view.state.schema.nodes.paragraph;
  if (lines.length > 1 && paragraphType) {
    const nodes = lines.map((line) =>
      line.length > 0
        ? paragraphType.create(null, view.state.schema.text(line))
        : paragraphType.create(),
    );
    view.dispatch(view.state.tr.replaceSelection(new Slice(Fragment.fromArray(nodes), 1, 1)));
    return;
  }
  const { from, to } = view.state.selection;
  view.dispatch(view.state.tr.insertText(normalizedText, from, to));
}
