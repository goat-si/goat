// @vitest-environment jsdom
import { Editor, Extension, type AnyExtension } from "@tiptap/core";
import StarterKit from "@tiptap/starter-kit";
import { afterEach, describe, expect, it } from "vitest";
import { composerStarterKit } from "./composerStarterKit.ts";

// What the composer passed to the kit before composerStarterKit.ts.
const kit = (richText: boolean): AnyExtension =>
  StarterKit.configure({
    link: false, underline: false, dropcursor: false, gapcursor: false, trailingNode: false,
    ...(richText ? {} : { bold: false, italic: false, strike: false, code: false, codeBlock: false, blockquote: false, bulletList: false, orderedList: false, listItem: false, heading: false, horizontalRule: false }),
  });

const editors: Editor[] = [];
function mount(extensions: AnyExtension[], content: string): Editor {
  const editor = new Editor({ element: document.createElement("div"), extensions, content });
  editors.push(editor);
  return editor;
}
afterEach(() => { for (const editor of editors.splice(0)) editor.destroy(); });

const names = (editor: Editor) => editor.extensionManager.extensions.map((extension) => extension.name).filter((name) => name !== "starterKit");
const schemaOf = (editor: Editor) => ({
  nodes: Object.entries(editor.schema.nodes).map(([name, type]) => [name, type.spec.content, type.spec.group, type.spec.marks, Object.keys(type.spec.attrs ?? {})]),
  marks: Object.entries(editor.schema.marks).map(([name, type]) => [name, type.spec.excludes, type.spec.inclusive, Object.keys(type.spec.attrs ?? {})]),
});
const press = (editor: Editor, key: string, init: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  const handled = editor.view.someProp("handleKeyDown", (handle) => handle(editor.view, event)) === true;
  return { handled, json: editor.getJSON() };
};

describe.each([true, false])("composerStarterKit (rich text %s)", (richText) => {
  it("builds the kit's extensions, order, schema and plugins", () => {
    const ours = mount(composerStarterKit(richText), "<p>a</p>");
    const theirs = mount([kit(richText)], "<p>a</p>");
    expect(names(ours)).toEqual(names(theirs));
    expect(schemaOf(ours)).toEqual(schemaOf(theirs));
    // TipTap gives every extension a keymap plugin, so the kit's own empty wrapper accounts for one more.
    const wrapped = mount([Extension.create({ name: "wrapper" }), ...composerStarterKit(richText)], "<p>a</p>");
    expect(wrapped.state.plugins.length).toBe(ours.state.plugins.length + 1);
    expect(theirs.state.plugins.length).toBe(wrapped.state.plugins.length);
    expect(Object.keys(ours.commands).sort()).toEqual(Object.keys(theirs.commands).sort());
  });

  it("handles keys as the kit does", () => {
    const content = richText ? "<ul><li><p>one</p></li><li><p></p></li></ul><pre><code>x</code></pre>" : "<p>one</p><p></p>";
    const cases: ReadonlyArray<readonly [string, KeyboardEventInit?]> = [
      ["Enter"], ["Enter", { shiftKey: true }], ["Backspace"], ["Delete"], ["Tab"], ["Tab", { shiftKey: true }],
      ["b", { ctrlKey: true }], ["i", { ctrlKey: true }], ["z", { ctrlKey: true }],
    ];
    for (const [key, init] of cases) {
      for (const position of ["start", "end", 4, 8] as const) {
        const run = (extensions: AnyExtension[]) => {
          const editor = mount(extensions, content);
          editor.commands.setTextSelection(position === "start" ? 1 : position === "end" ? editor.state.doc.content.size - 1 : position);
          return press(editor, key, init);
        };
        expect(run(composerStarterKit(richText)), key + " at " + String(position)).toEqual(run([kit(richText)]));
      }
    }
  });
});
