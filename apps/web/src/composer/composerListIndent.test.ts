// @vitest-environment jsdom
import { Editor, type Content } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import { TextSelection } from "@tiptap/pm/state";
import { afterEach, describe, expect, it } from "vitest";
import { COMPOSER_CHIP_EXTENSIONS } from "./composerChipNodes.tsx";
import { handleMarkdownListTabKey } from "./composerListIndent.ts";
import { parseMarkdownToTiptapContent, serializeComposerDoc } from "./composerMarkdown.ts";

const editors: Editor[] = [];

function createEditor(content: Content, richText = false): Editor {
  const element = document.createElement("div");
  document.body.appendChild(element);
  const editor = new Editor({
    element,
    extensions: [
      StarterKit.configure({
        heading: false,
        blockquote: false,
        horizontalRule: false,
        bulletList: richText ? {} : false,
        orderedList: richText ? {} : false,
        listItem: richText ? {} : false,
        codeBlock: richText ? {} : false,
      }),
      ...COMPOSER_CHIP_EXTENSIONS,
    ],
    content,
  });
  editors.push(editor);
  return editor;
}

function makeTabEvent(opts: {
  shiftKey?: boolean;
  metaKey?: boolean;
  ctrlKey?: boolean;
  altKey?: boolean;
  isComposing?: boolean;
  keyCode?: number;
} = {}): KeyboardEvent {
  const event = new KeyboardEvent("keydown", {
    key: "Tab",
    shiftKey: opts.shiftKey ?? false,
    metaKey: opts.metaKey ?? false,
    ctrlKey: opts.ctrlKey ?? false,
    altKey: opts.altKey ?? false,
    bubbles: true,
    cancelable: true,
  });
  if (opts.isComposing) {
    Object.defineProperty(event, "isComposing", { value: true });
  }
  if (opts.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: opts.keyCode });
  }
  return event;
}

afterEach(() => {
  while (editors.length > 0) {
    const editor = editors.pop();
    const el = editor?.options.element;
    editor?.destroy();
    if (el instanceof HTMLElement && el.parentNode) {
      el.parentNode.removeChild(el);
    }
  }
});

describe("handleMarkdownListTabKey", () => {
  it("indents and outdents single-line bullet, task, and numbered list items while preserving caret position", () => {
    const editor = createEditor(parseMarkdownToTiptapContent("- first item", false));
    // Place caret at end of "- first item" (pos 1 + 12 = 13).
    editor.view.dispatch(editor.state.tr.setSelection(TextSelection.create(editor.state.doc, 13)));

    const tabEvent = makeTabEvent();
    expect(handleMarkdownListTabKey(editor.view, tabEvent, false)).toBe(true);
    expect(tabEvent.defaultPrevented).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toBe("  - first item");
    // Caret stays at end of line (13 + 2 = 15).
    expect(editor.state.selection.from).toBe(15);

    const shiftTabEvent = makeTabEvent({ shiftKey: true });
    expect(handleMarkdownListTabKey(editor.view, shiftTabEvent, false)).toBe(true);
    expect(shiftTabEvent.defaultPrevented).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toBe("- first item");
    expect(editor.state.selection.from).toBe(13);

    // Outdenting an unindented list line consumes Shift+Tab as a no-op so focus stays in the composer.
    const noopEvent = makeTabEvent({ shiftKey: true });
    expect(handleMarkdownListTabKey(editor.view, noopEvent, false)).toBe(true);
    expect(noopEvent.defaultPrevented).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toBe("- first item");
  });

  it("handles Shift+Enter hardBreak-split lines inside one paragraph in a single undoable transaction", () => {
    const editor = createEditor({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "- alpha" },
            { type: "hardBreak" },
            { type: "text", text: "- beta" },
            { type: "hardBreak" },
            { type: "text", text: "1. gamma" },
          ],
        },
      ],
    });
    // Select across all three hardBreak-separated lines.
    editor.view.dispatch(
      editor.state.tr.setSelection(
        TextSelection.create(editor.state.doc, 2, editor.state.doc.content.size - 1),
      ),
    );

    expect(handleMarkdownListTabKey(editor.view, makeTabEvent(), false)).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toBe(
      "  - alpha\n  - beta\n  1. gamma",
    );

    // A single undo reverts all three lines together.
    expect(editor.commands.undo()).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toBe("- alpha\n- beta\n1. gamma");
  });

  it("excludes the next line when selection ends at column 0 (Shift+ArrowDown boundary)", () => {
    const editor = createEditor(parseMarkdownToTiptapContent("- one\n- two", false));
    // Paragraph 1: "- one" -> positions 1..6; Paragraph 2: "- two" -> positions 8..13.
    editor.view.dispatch(editor.state.tr.setSelection(TextSelection.create(editor.state.doc, 1, 8)));

    expect(handleMarkdownListTabKey(editor.view, makeTabEvent(), false)).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toBe("  - one\n- two");
  });

  it("outdents a leading tab or single space cleanly", () => {
    const editor = createEditor(parseMarkdownToTiptapContent("\t* tabbed\n + one-space", false));
    editor.view.dispatch(
      editor.state.tr.setSelection(
        TextSelection.create(editor.state.doc, 1, editor.state.doc.content.size - 1),
      ),
    );

    expect(handleMarkdownListTabKey(editor.view, makeTabEvent({ shiftKey: true }), false)).toBe(
      true,
    );
    expect(serializeComposerDoc(editor.state.doc, false)).toBe("* tabbed\n+ one-space");
  });

  it("does not treat inline atom chips followed by '- ' as a Markdown list line, and preserves chips after '- '", () => {
    const editor = createEditor({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "  " },
            {
              type: "composer-mention",
              attrs: { path: "src/app.ts", label: "app.ts", kind: "file" },
            },
            { type: "text", text: "- item" },
          ],
        },
      ],
    });
    expect(editor.state.doc.firstChild?.childCount).toBe(3);
    editor.view.dispatch(editor.state.tr.setSelection(TextSelection.create(editor.state.doc, 1)));

    const event = makeTabEvent();
    expect(handleMarkdownListTabKey(editor.view, event, false)).toBe(false);
    expect(event.defaultPrevented).toBe(false);

    // A real list line containing a chip after "- " indents cleanly and keeps the chip intact.
    const withChipAfter = createEditor({
      type: "doc",
      content: [
        {
          type: "paragraph",
          content: [
            { type: "text", text: "- " },
            {
              type: "composer-mention",
              attrs: { path: "src/app.ts", label: "app.ts", kind: "file" },
            },
            { type: "text", text: " check" },
          ],
        },
      ],
    });
    expect(withChipAfter.state.doc.firstChild?.childCount).toBe(3);
    withChipAfter.view.dispatch(
      withChipAfter.state.tr.setSelection(TextSelection.create(withChipAfter.state.doc, 2)),
    );
    expect(handleMarkdownListTabKey(withChipAfter.view, makeTabEvent(), false)).toBe(true);
    expect(withChipAfter.state.doc.firstChild?.childCount).toBe(3);
    expect(withChipAfter.state.doc.firstChild?.firstChild?.text).toBe("  - ");
  });

  it("skips list lines inside CommonMark fenced code blocks (including mismatched inner fences) and resumes after closing fence", () => {
    const md = [
      "```markdown",
      "- inside fence",
      "~~~",
      "```ts",
      "- still inside fence",
      "```",
      "- outside fence",
    ].join("\n");
    const editor = createEditor(parseMarkdownToTiptapContent(md, false));

    // Locate positions of "- inside fence", "- still inside fence", and "- outside fence".
    const paragraphStarts: number[] = [];
    editor.state.doc.forEach((_node, offset) => paragraphStarts.push(offset + 1));

    // Line 1: "- inside fence" -> skipped.
    editor.view.dispatch(
      editor.state.tr.setSelection(TextSelection.create(editor.state.doc, paragraphStarts[1]! + 2)),
    );
    expect(handleMarkdownListTabKey(editor.view, makeTabEvent(), false)).toBe(false);

    // Line 4: "- still inside fence" (after ~~~ and ```ts which must NOT close ```) -> skipped.
    editor.view.dispatch(
      editor.state.tr.setSelection(TextSelection.create(editor.state.doc, paragraphStarts[4]! + 2)),
    );
    expect(handleMarkdownListTabKey(editor.view, makeTabEvent(), false)).toBe(false);

    // Line 6: "- outside fence" -> indented!
    editor.view.dispatch(
      editor.state.tr.setSelection(TextSelection.create(editor.state.doc, paragraphStarts[6]! + 2)),
    );
    expect(handleMarkdownListTabKey(editor.view, makeTabEvent(), false)).toBe(true);
    expect(serializeComposerDoc(editor.state.doc, false)).toContain("```\n  - outside fence");
  });

  it("yields to TipTap inside rich-text listItem or codeBlock (including selections spanning from a paragraph into a rich block)", () => {
    const editor = createEditor(
      {
        type: "doc",
        content: [
          { type: "paragraph", content: [{ type: "text", text: "- plain line" }] },
          {
            type: "bulletList",
            content: [
              {
                type: "listItem",
                content: [{ type: "paragraph", content: [{ type: "text", text: "rich item" }] }],
              },
            ],
          },
        ],
      },
      true,
    );

    // Selection starting in paragraph and ending inside bulletList/listItem -> must yield.
    editor.view.dispatch(
      editor.state.tr.setSelection(
        TextSelection.create(editor.state.doc, 2, editor.state.doc.content.size - 4),
      ),
    );
    expect(handleMarkdownListTabKey(editor.view, makeTabEvent(), false)).toBe(false);
  });

  it("returns false for plain non-list text, IME composition, modifier chords, and disabled editor", () => {
    const plain = createEditor(parseMarkdownToTiptapContent("hello world", false));
    plain.view.dispatch(plain.state.tr.setSelection(TextSelection.create(plain.state.doc, 3)));
    expect(handleMarkdownListTabKey(plain.view, makeTabEvent(), false)).toBe(false);

    const list = createEditor(parseMarkdownToTiptapContent("- item", false));
    list.view.dispatch(list.state.tr.setSelection(TextSelection.create(list.state.doc, 3)));
    expect(handleMarkdownListTabKey(list.view, makeTabEvent({ isComposing: true }), false)).toBe(
      false,
    );
    expect(handleMarkdownListTabKey(list.view, makeTabEvent({ keyCode: 229 }), false)).toBe(false);
    expect(handleMarkdownListTabKey(list.view, makeTabEvent({ ctrlKey: true }), false)).toBe(false);
    expect(handleMarkdownListTabKey(list.view, makeTabEvent({ metaKey: true }), false)).toBe(false);
    expect(handleMarkdownListTabKey(list.view, makeTabEvent({ altKey: true }), false)).toBe(false);
    expect(handleMarkdownListTabKey(list.view, makeTabEvent(), true)).toBe(false);
    expect(serializeComposerDoc(list.state.doc, false)).toBe("- item");
  });
});
