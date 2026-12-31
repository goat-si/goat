// The chip that stands for a key in the editor. The value is never in the document.
import { Node } from "@tiptap/core";
import { webT } from "../i18n/index.ts";
import { isSecretChipAttrs, type SecretChipAttrs } from "./composerSecretRef.ts";

export const ComposerSecretExtension = Node.create({
  name: "composer-secret",
  group: "inline",
  inline: true,
  atom: true,
  selectable: true,
  addAttributes() {
    return { source: { default: "" }, label: { default: "" }, expiresAt: { default: null } };
  },
  parseHTML() {
    const read = (element: HTMLElement) => ({ source: element.getAttribute("source"), label: element.getAttribute("label"), expiresAt: element.getAttribute("expiresat") });
    return [{ tag: "span[data-composer-secret]", getAttrs: (element) => (isSecretChipAttrs(read(element)) ? null : false) }];
  },
  renderHTML({ node, HTMLAttributes }) {
    const chip = node.attrs as SecretChipAttrs;
    const detail = webT(chip.expiresAt === null ? "composer.secretChipSaved" : "composer.secretChipHeld");
    return [
      "span",
      {
        ...HTMLAttributes,
        "data-composer-secret": "",
        "data-composer-chip": "secret",
        class: "mx-0.5 inline-flex max-w-[min(24rem,100%)] items-baseline gap-1 rounded-sm bg-(--surface-code-well) px-1 align-baseline text-foreground select-none",
      },
      ["span", { class: "min-w-0 truncate font-medium" }, chip.label],
      ["span", { class: "shrink-0 text-xs text-muted-foreground" }, detail],
    ];
  },
  renderText({ node }) {
    return String(node.attrs.source ?? "");
  },
});
