// Zero-dependency TipTap 3 extensions for lossless Markdown WYSIWYG editing:
// - TaskList / TaskItem (interactive checkboxes for `- [ ]` / `- [x]`)
// - RawMarkdownBlock (lossless block atom for GFM tables, Mermaid, GitHub Alerts, Math, raw HTML)
// - RawInlineMarkdown (lossless inline atom for images, inline math, footnotes, inline HTML)
import { Node, mergeAttributes, wrappingInputRule } from "@tiptap/core";
import { decodeRawAttr, type RawMarkdownBlockKind } from "./markdownWysiwygCodec";

declare module "@tiptap/core" {
  interface Commands<ReturnType> {
    taskList: {
      toggleTaskList: () => ReturnType;
    };
  }
}

export const TaskListExtension = Node.create({
  name: "taskList",
  group: "block list",
  content: "taskItem+",
  parseHTML() {
    return [{ tag: 'ul[data-type="taskList"]', priority: 51 }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["ul", mergeAttributes(HTMLAttributes, { "data-type": "taskList", class: "goat2-md-task-list" }), 0];
  },
  addCommands() {
    return {
      toggleTaskList:
        () =>
        ({ commands }) => {
          return commands.toggleList(this.name, "taskItem");
        },
    };
  },
});

const TASK_INPUT_RE = /^\s*(\[([ xX])\])\s$/;

export const TaskItemExtension = Node.create({
  name: "taskItem",
  content: "paragraph block*",
  defining: true,
  addAttributes() {
    return {
      checked: {
        default: false,
        keepOnSplit: false,
        parseHTML: (element) => element.getAttribute("data-checked") === "true",
        renderHTML: (attributes) => ({
          "data-checked": attributes.checked ? "true" : "false",
        }),
      },
    };
  },
  parseHTML() {
    return [{ tag: 'li[data-type="taskItem"]', priority: 51 }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["li", mergeAttributes(HTMLAttributes, { "data-type": "taskItem", class: "goat2-md-task-item" }), 0];
  },
  addKeyboardShortcuts() {
    return {
      Enter: () => this.editor.commands.splitListItem(this.name),
      Tab: () => this.editor.commands.sinkListItem(this.name),
      "Shift-Tab": () => this.editor.commands.liftListItem(this.name),
    };
  },
  addInputRules() {
    return [
      wrappingInputRule({
        find: TASK_INPUT_RE,
        type: this.type,
        getAttributes: (match) => ({
          checked: (match[2] ?? "").toLowerCase() === "x",
        }),
      }),
    ];
  },
  addNodeView() {
    return ({ node, editor, getPos }) => {
      let currentNode = node;
      const li = document.createElement("li");
      li.setAttribute("data-type", "taskItem");
      li.setAttribute("data-checked", currentNode.attrs.checked ? "true" : "false");
      li.className = "goat2-md-task-item";

      const checkboxWrap = document.createElement("label");
      checkboxWrap.className = "goat2-md-task-checkbox-wrap";
      checkboxWrap.contentEditable = "false";

      const checkbox = document.createElement("input");
      checkbox.type = "checkbox";
      checkbox.checked = Boolean(currentNode.attrs.checked);
      checkbox.className = "goat2-md-task-checkbox";
      checkbox.addEventListener("mousedown", (event) => {
        event.preventDefault();
      });
      checkbox.addEventListener("change", () => {
        if (!editor.isEditable) {
          checkbox.checked = Boolean(currentNode.attrs.checked);
          return;
        }
        const pos = typeof getPos === "function" ? getPos() : undefined;
        if (typeof pos !== "number") return;
        const nextChecked = checkbox.checked;
        editor.view.dispatch(
          editor.state.tr.setNodeMarkup(pos, undefined, {
            ...currentNode.attrs,
            checked: nextChecked,
          }),
        );
      });

      checkboxWrap.appendChild(checkbox);
      const contentDom = document.createElement("div");
      contentDom.className = "goat2-md-task-content";

      li.appendChild(checkboxWrap);
      li.appendChild(contentDom);

      return {
        dom: li,
        contentDOM: contentDom,
        update(updatedNode) {
          if (updatedNode.type.name !== "taskItem") return false;
          currentNode = updatedNode;
          const nextChecked = Boolean(updatedNode.attrs.checked);
          li.setAttribute("data-checked", nextChecked ? "true" : "false");
          if (checkbox.checked !== nextChecked) checkbox.checked = nextChecked;
          return true;
        },
      };
    };
  },
});

export const RawMarkdownBlockExtension = Node.create({
  name: "rawMarkdownBlock",
  group: "block",
  atom: true,
  selectable: true,
  draggable: false,
  addAttributes() {
    return {
      raw: {
        default: "",
        parseHTML: (element) => decodeRawAttr(element.getAttribute("data-raw-content") ?? ""),
        renderHTML: (attributes) => ({
          "data-raw-content": encodeURIComponent(String(attributes.raw ?? "")),
        }),
      },
      kind: {
        default: "raw" satisfies RawMarkdownBlockKind,
        parseHTML: (element) => (element.getAttribute("data-raw-kind") as RawMarkdownBlockKind) || "raw",
        renderHTML: (attributes) => ({
          "data-raw-kind": String(attributes.kind ?? "raw"),
        }),
      },
    };
  },
  parseHTML() {
    return [{ tag: "div[data-raw-markdown-block]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes, { "data-raw-markdown-block": "" })];
  },
});

export const RawInlineMarkdownExtension = Node.create({
  name: "rawInlineMarkdown",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return {
      raw: {
        default: "",
        parseHTML: (element) => decodeRawAttr(element.getAttribute("data-raw-content") ?? ""),
        renderHTML: (attributes) => ({
          "data-raw-content": encodeURIComponent(String(attributes.raw ?? "")),
        }),
      },
    };
  },
  parseHTML() {
    return [{ tag: "span[data-raw-inline-markdown]" }];
  },
  renderHTML({ HTMLAttributes }) {
    const raw = typeof HTMLAttributes["data-raw-content"] === "string"
      ? decodeRawAttr(HTMLAttributes["data-raw-content"])
      : "";
    return [
      "span",
      mergeAttributes(HTMLAttributes, {
        "data-raw-inline-markdown": "",
        class: "goat2-md-raw-inline",
      }),
      raw,
    ];
  },
});
