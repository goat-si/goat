import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import { TextSelection } from "@tiptap/pm/state";
import type { EditorView } from "@tiptap/pm/view";
import { DOT_LINE_TERMINATORS, parseFenceOpenerLine } from "@goat2/client/fence-opener";

const INDENT_SPACES = "  ";
const SKIP_BLOCK_NODE_NAMES: ReadonlySet<string> = new Set([
  "bulletList",
  "orderedList",
  "listItem",
  "codeBlock",
]);
const MARKDOWN_LIST_LINE_RE = /^[ \t]*(?:[-*+]|\d+[.)])\s/;

interface LogicalLine {
  readonly start: number;
  readonly end: number;
  readonly text: string;
  readonly inFence: boolean;
}

function isSelectionTouchingRichBlock(doc: ProseMirrorNode, from: number, to: number): boolean {
  const $from = doc.resolve(from);
  for (let depth = $from.depth; depth >= 1; depth -= 1) {
    if (SKIP_BLOCK_NODE_NAMES.has($from.node(depth).type.name)) return true;
  }
  if (to !== from) {
    const $to = doc.resolve(to);
    for (let depth = $to.depth; depth >= 1; depth -= 1) {
      if (SKIP_BLOCK_NODE_NAMES.has($to.node(depth).type.name)) return true;
    }
    let found = false;
    doc.nodesBetween(from, to, (node) => {
      if (found) return false;
      if (SKIP_BLOCK_NODE_NAMES.has(node.type.name)) {
        found = true;
        return false;
      }
      return true;
    });
    if (found) return true;
  }
  return false;
}

function collectLogicalLines(doc: ProseMirrorNode): LogicalLine[] {
  const rawLines: Array<{ start: number; end: number; text: string }> = [];
  doc.forEach((node, offset) => {
    if (node.type.name !== "paragraph") return;
    const contentStart = offset + 1;
    let lineStart = contentStart;
    let lineParts: string[] = [];
    node.forEach((child, childOffset) => {
      const childPos = contentStart + childOffset;
      if (child.type.name === "hardBreak") {
        rawLines.push({ start: lineStart, end: childPos, text: lineParts.join("") });
        lineStart = childPos + child.nodeSize;
        lineParts = [];
        return;
      }
      if (child.isText) {
        lineParts.push(child.text ?? "");
        return;
      }
      // Inline atom chips (mentions, skills, slash tokens) occupy non-whitespace content
      // so `"  " + <chip> + "- item"` never masquerades as a Markdown list line.
      lineParts.push("\uFFFC");
    });
    rawLines.push({
      start: lineStart,
      end: contentStart + node.content.size,
      text: lineParts.join(""),
    });
  });

  let openFence: { readonly char: "`" | "~"; readonly len: number } | null = null;
  const lines: LogicalLine[] = [];
  for (const line of rawLines) {
    if (openFence === null) {
      const openMatch = parseFenceOpenerLine(line.text, { forbiddenInInfo: DOT_LINE_TERMINATORS });
      if (openMatch) {
        const marker = openMatch.fence;
        const info = openMatch.info;
        const char = marker[0] === "~" ? "~" : "`";
        // CommonMark: backtick fence info strings cannot contain backticks.
        if (char === "~" || !info.includes("`")) {
          openFence = { char, len: marker.length };
          lines.push({ ...line, inFence: true });
          continue;
        }
      }
      lines.push({ ...line, inFence: false });
      continue;
    }

    lines.push({ ...line, inFence: true });
    const trimmed = line.text.replace(/^ {0,3}/, "").replace(/[ \t]+$/, "");
    if (
      trimmed.length >= openFence.len &&
      trimmed.split("").every((ch) => ch === openFence?.char)
    ) {
      openFence = null;
    }
  }
  return lines;
}

function lineMatchesSelection(line: LogicalLine, from: number, to: number): boolean {
  if (from === to) return line.start <= from && from <= line.end;
  return line.end > from && line.start < to;
}

function outdentRemovalLength(text: string): number {
  if (text.startsWith("\t")) return 1;
  if (text.startsWith(INDENT_SPACES)) return INDENT_SPACES.length;
  if (text.startsWith(" ")) return 1;
  return 0;
}

/**
 * Handles Tab / Shift+Tab indentation for Markdown list lines inside the plain-text composer.
 * Traverses ProseMirror paragraph + hardBreak boundaries directly so inline chips and Shift+Enter
 * line breaks never drift out of sync, and yields to TipTap's built-in handlers inside rich lists
 * or fenced/rich code blocks.
 */
export function handleMarkdownListTabKey(
  view: EditorView,
  event: KeyboardEvent,
  disabled: boolean,
): boolean {
  if (disabled || event.key !== "Tab") return false;
  if (event.metaKey || event.ctrlKey || event.altKey) return false;
  if (event.isComposing || event.keyCode === 229 || view.composing) return false;

  const { state } = view;
  const { from, to, anchor, head } = state.selection;
  if (isSelectionTouchingRichBlock(state.doc, from, to)) return false;

  const targetLines = collectLogicalLines(state.doc).filter(
    (line) =>
      lineMatchesSelection(line, from, to) &&
      !line.inFence &&
      MARKDOWN_LIST_LINE_RE.test(line.text),
  );
  if (targetLines.length === 0) return false;

  event.preventDefault();

  const tr = state.tr;
  for (let i = targetLines.length - 1; i >= 0; i -= 1) {
    const line = targetLines[i];
    if (!line) continue;
    if (!event.shiftKey) {
      tr.insert(line.start, state.schema.text(INDENT_SPACES));
    } else {
      const removeLen = outdentRemovalLength(line.text);
      if (removeLen > 0) {
        tr.delete(line.start, line.start + removeLen);
      }
    }
  }

  if (tr.docChanged) {
    const nextAnchor = tr.mapping.map(anchor, 1);
    const nextHead = tr.mapping.map(head, 1);
    tr.setSelection(TextSelection.create(tr.doc, nextAnchor, nextHead));
    view.dispatch(tr);
  }
  return true;
}
