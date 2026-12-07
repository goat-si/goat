// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Editor } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import {
  createMarkdownSourceMap,
  markdownToEditorHtml,
  serializeEditorMarkdown,
  tiptapDocToMarkdown,
} from "./memoryMarkdownCodec.ts";
import { MemoryEditor } from "./MemoryEditor.tsx";
import { setWebLocaleForTest } from "../../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const HOST_PAGE = "---\nid: 01JE9MCPV20000000000000001\nkind: people\ntitle: 병준\n---\n\n# 병준\n\n## Current\n<!-- fact:people.jun observed:2026-12-01 src:user -->\n- 병준은 서울 타임존에서 작업한다.\n<!-- fact:people.editor observed:2026-11-30 src:thread -->\n- Prefers __bold__ notes and ![diagram](https://example.com/d.png) links.\n\n## History\n<!-- fact:people.jun observed:2026-11-15 superseded:2026-12-01 src:user -->\n- [2026-11-15] Previously worked from Busan.\n";

function loadEditor(markdown: string): Editor {
  return new Editor({ extensions: [StarterKit], content: markdownToEditorHtml(markdown) });
}

/** Puts `insert` right after the first occurrence of `anchor` in the editor's text. */
function typeAfter(editor: Editor, anchor: string, insert: string): void {
  let target = -1;
  editor.state.doc.descendants((node, pos) => {
    if (target >= 0 || !node.isText) return target < 0;
    const at = node.text?.indexOf(anchor) ?? -1;
    if (at >= 0) target = pos + at + anchor.length;
    return false;
  });
  expect(target).toBeGreaterThan(0);
  editor.chain().setTextSelection(target).insertContent(insert).run();
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("memoryMarkdownCodec", () => {
  it("converts markdown blocks and inline formatting to safe TipTap HTML and keeps images as inert text", () => {
    const md = [
      "# User Preferences",
      "",
      "## Coding Style",
      "",
      "- Prefer **strict** *TypeScript* with `pnpm`",
      "- Avoid ~~legacy~~ patterns",
      "",
      "> Keep edits surgical.",
      "",
      "```ts",
      "const x = 1 < 2;",
      "```",
      "",
      "![pixel](https://evil.example/p.png)",
    ].join("\n");

    const html = markdownToEditorHtml(md);
    expect(html).toContain("<h1>User Preferences</h1>");
    expect(html).toContain("<h2>Coding Style</h2>");
    expect(html).toContain("<strong>strict</strong>");
    expect(html).toContain("<em>TypeScript</em>");
    expect(html).toContain("<code>pnpm</code>");
    expect(html).toContain("<s>legacy</s>");
    expect(html).toContain("<blockquote><p>Keep edits surgical.</p></blockquote>");
    expect(html).toContain('<pre><code class="language-ts">const x = 1 &lt; 2;</code></pre>');
    expect(html).not.toContain("<img");
    expect(html).toContain("<p>![pixel](https://evil.example/p.png)</p>");
  });

  it("shows host frontmatter as an editable block and fact comments as text", () => {
    const html = markdownToEditorHtml(HOST_PAGE);
    expect(html.startsWith('<pre><code class="language-frontmatter">id: 01JE9MCPV20000000000000001\nkind: people\ntitle: 병준</code></pre>')).toBe(true);
    expect(html).toContain("<p>&lt;!-- fact:people.jun observed:2026-12-01 src:user --&gt;</p>");
  });

  it("returns a host page byte for byte when nothing was edited", () => {
    const editor = loadEditor(HOST_PAGE);
    const map = createMarkdownSourceMap(HOST_PAGE, editor.getJSON());
    expect(map.blocks).not.toBeNull();
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(HOST_PAGE);
    // Canonical output alone also keeps frontmatter intact and each comment on the line above its bullet.
    const canonical = tiptapDocToMarkdown(editor.getJSON());
    expect(canonical.startsWith("---\nid: 01JE9MCPV20000000000000001\nkind: people\ntitle: 병준\n---\n\n")).toBe(true);
    expect(canonical).toContain("## Current\n<!-- fact:people.jun observed:2026-12-01 src:user -->\n- 병준은 서울");
    editor.destroy();
  });

  it("rewrites only the edited block and keeps comments, frontmatter, images and spacing elsewhere", () => {
    const editor = loadEditor(HOST_PAGE);
    const map = createMarkdownSourceMap(HOST_PAGE, editor.getJSON());
    typeAfter(editor, "Previously worked from Busan", " and Daegu");
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(
      HOST_PAGE.replace("Previously worked from Busan.", "Previously worked from Busan and Daegu."),
    );
    editor.destroy();
  });

  it("rewrites only the edited item of a list and keeps its neighbours' markers, numbers and nesting", () => {
    const source = [
      "## Steps",
      "5. First step",
      "6. Second step",
      "   * nested raw",
      "",
      "* star bullet one",
      "* star bullet two",
      "",
    ].join("\n");
    const editor = loadEditor(source);
    const map = createMarkdownSourceMap(source, editor.getJSON());
    typeAfter(editor, "First step", "!");
    typeAfter(editor, "star bullet two", "!");
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(
      source.replace("5. First step", "5. First step!").replace("* star bullet two", "* star bullet two!"),
    );
    editor.destroy();
  });

  it("keeps nested lists (their numbers and markers) when a parent or a nested item is edited", () => {
    const source = ["- Parent", "  5. Fifth", "  6. Sixth", "    * deep one", "- Sibling", ""].join("\n");
    const editor = loadEditor(source);
    const map = createMarkdownSourceMap(source, editor.getJSON());
    typeAfter(editor, "Parent", " edited");
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(source.replace("- Parent", "- Parent edited"));
    typeAfter(editor, "Sixth", "!");
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(
      source.replace("- Parent", "- Parent edited").replace("6. Sixth", "6. Sixth!"),
    );
    typeAfter(editor, "deep one", "!");
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(
      source.replace("- Parent", "- Parent edited").replace("6. Sixth", "6. Sixth!").replace("deep one", "deep one!"),
    );
    editor.destroy();
  });

  it("keeps the source of untouched blocks when a block is added or removed (CRLF, deletions)", () => {
    const crlf = HOST_PAGE.replaceAll("\n", "\r\n");
    const editor = loadEditor(crlf);
    const map = createMarkdownSourceMap(crlf, editor.getJSON());
    editor.commands.insertContentAt(editor.state.doc.content.size, "<p>New closing note.</p>");
    expect(serializeEditorMarkdown(editor.getJSON(), map)).toBe(`${crlf}\r\nNew closing note.\r\n`);

    const second = loadEditor(HOST_PAGE);
    const secondMap = createMarkdownSourceMap(HOST_PAGE, second.getJSON());
    const firstHeading = second.state.doc.child(0).nodeSize;
    second.commands.deleteRange({ from: firstHeading, to: firstHeading + second.state.doc.child(1).nodeSize });
    expect(serializeEditorMarkdown(second.getJSON(), secondMap)).toBe(HOST_PAGE.replace("# 병준\n\n", ""));
    editor.destroy();
    second.destroy();
  });

  it("serializes TipTap JSON back to canonical Markdown losslessly", () => {
    const md = tiptapDocToMarkdown({
      type: "doc",
      content: [
        { type: "heading", attrs: { level: 2 }, content: [{ type: "text", text: "Notes" }] },
        {
          type: "bulletList",
          content: [
            {
              type: "listItem",
              content: [
                {
                  type: "paragraph",
                  content: [
                    { type: "text", text: "Run " },
                    { type: "text", text: "pnpm test", marks: [{ type: "code" }] },
                    { type: "text", text: " " },
                    { type: "text", text: "fresh", marks: [{ type: "bold" }] },
                  ],
                },
              ],
            },
          ],
        },
        {
          type: "blockquote",
          content: [{ type: "paragraph", content: [{ type: "text", text: "Zero stubs." }] }],
        },
      ],
    });
    expect(md).toBe("## Notes\n\n- Run `pnpm test` **fresh**\n\n> Zero stubs.\n");
  });
});

describe("MemoryEditor Live WYSIWYG (TipTap 3)", () => {
  it("mounts TipTap Live WYSIWYG canvas with zero raw <textarea>, zero dev toolbar, and clean Done pill + Cmd+S", () => {
    setWebLocaleForTest("en");
    const onSave = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };

    const initial = "# User Preferences\n\n- Keep diffs small.\n";
    act(() => {
      root.render(
        <MemoryEditor
          path="USER.md"
          initialContent={initial}
          saving={false}
          error={null}
          conflict={null}
          requireShrinkConfirm={false}
          onCancel={() => {}}
          onSave={onSave}
          onLoadTheirs={() => {}}
          onKeepMine={() => {}}
          onDismissShrinkPrompt={() => {}}
        />,
      );
    });

    // Zero raw <textarea>, TipTap Live WYSIWYG mounted instead
    expect(container.querySelector("textarea")).toBeNull();
    expect(container.querySelector('[data-memory-editor-engine="tiptap-wysiwyg"]')).not.toBeNull();
    const canvas = container.querySelector<HTMLElement>("[data-memory-editor-canvas]");
    expect(canvas).not.toBeNull();
    expect(canvas?.querySelector("h1")?.textContent).toBe("User Preferences");
    expect(canvas?.querySelector("li")?.textContent).toBe("Keep diffs small.");

    // Zero dev toolbar or mode toggle
    expect(container.querySelector('[role="toolbar"]')).toBeNull();
    expect(container.textContent).not.toContain("WYSIWYG");

    // Clean Done pill + Cmd/Ctrl+S invokes onSave with current markdown
    const doneBtn = container.querySelector<HTMLButtonElement>("[data-memory-editor-done] button");
    expect(doneBtn?.textContent).toBe("Done");
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", metaKey: true, bubbles: true, cancelable: true }));
    });
    expect(onSave).toHaveBeenCalledWith(initial);
  });

  it("saves a one-line edit of a host page without touching its frontmatter or fact comments", () => {
    setWebLocaleForTest("en");
    const onSave = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
    };
    act(() => {
      root.render(
        <MemoryEditor
          path="people/jun.md"
          kind="people"
          initialContent={HOST_PAGE}
          saving={false}
          error={null}
          conflict={null}
          requireShrinkConfirm={false}
          onCancel={() => {}}
          onSave={onSave}
          onLoadTheirs={() => {}}
          onKeepMine={() => {}}
          onDismissShrinkPrompt={() => {}}
        />,
      );
    });
    const canvas = container.querySelector("[data-memory-editor-canvas]");
    const editor: unknown = canvas ? Reflect.get(canvas, "editor") : undefined;
    expect(editor).toBeInstanceOf(Editor);
    if (!(editor instanceof Editor)) return;

    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", metaKey: true, bubbles: true, cancelable: true }));
    });
    expect(onSave).toHaveBeenLastCalledWith(HOST_PAGE);

    act(() => typeAfter(editor, "Previously worked from Busan", " and Daegu"));
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", metaKey: true, bubbles: true, cancelable: true }));
    });
    expect(onSave).toHaveBeenLastCalledWith(
      HOST_PAGE.replace("Previously worked from Busan.", "Previously worked from Busan and Daegu."),
    );
  });

  it("keeps the first mapping when TipTap's delayed create event fires after an edit", () => {
    vi.useFakeTimers();
    setWebLocaleForTest("en");
    const onSave = vi.fn();
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    cleanup = () => {
      act(() => root.unmount());
      container.remove();
      vi.useRealTimers();
    };
    act(() => {
      root.render(
        <MemoryEditor
          path="people/jun.md"
          kind="people"
          initialContent={HOST_PAGE}
          saving={false}
          error={null}
          conflict={null}
          requireShrinkConfirm={false}
          onCancel={() => {}}
          onSave={onSave}
          onLoadTheirs={() => {}}
          onKeepMine={() => {}}
          onDismissShrinkPrompt={() => {}}
        />,
      );
    });
    const canvas = container.querySelector("[data-memory-editor-canvas]");
    const editor: unknown = canvas ? Reflect.get(canvas, "editor") : undefined;
    if (!(editor instanceof Editor)) throw new Error("TipTap editor not mounted");

    // Edit A lands before the create timer, edit B after it.
    act(() => typeAfter(editor, "Previously worked from Busan", " and Daegu"));
    act(() => vi.runAllTimers());
    act(() => typeAfter(editor, "서울 타임존에서 작업한다", " (KST)"));
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "s", metaKey: true, bubbles: true, cancelable: true }));
    });
    expect(onSave).toHaveBeenLastCalledWith(
      HOST_PAGE.replace("Previously worked from Busan.", "Previously worked from Busan and Daegu.").replace(
        "서울 타임존에서 작업한다.",
        "서울 타임존에서 작업한다 (KST).",
      ),
    );
  });
});
