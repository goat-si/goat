// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { markdownToEditorHtml, tiptapDocToMarkdown } from "./memoryMarkdownCodec.ts";
import { MemoryEditor } from "./MemoryEditor.tsx";
import { setWebLocaleForTest } from "../../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

describe("memoryMarkdownCodec", () => {
  it("converts markdown blocks and inline formatting to safe TipTap HTML and neutralizes images", () => {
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
    expect(html).toContain("[Image: pixel]");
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
});
